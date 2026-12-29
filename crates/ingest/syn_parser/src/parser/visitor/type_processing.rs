use std::collections::HashMap;
use std::collections::hash_map::Entry;

use super::state::VisitorState;
use crate::parser::nodes::TraitTypeSourceId;
use crate::parser::type_nodes::{
    ArrayType, FunctionType, ImplTraitType, InferredType, MacroType, NamedType, NeverType,
    ParenType, RawPointerType, ReferenceType, SliceType, SyntaxNode, TraitBoundType,
    TraitObjectType, TupleType, TypeConflict, TypeNode, TypeSyntax,
};
use crate::parser::type_slots::{OrdinaryTypeUseId, TraitTypeUseId};
use ploke_core::IdTrait as _;
use quote::ToTokens;
use syn::{
    AngleBracketedGenericArguments, GenericArgument, Path, PathArguments, ReturnType, TraitBound,
    Type, TypeImplTrait, TypeParamBound, TypePath, TypeReference,
};
use uuid::Uuid;

/// The type nodes of one file, each once and in the order in which they were first met.
#[derive(Default)]
pub(crate) struct TypeNodes {
    nodes: Vec<TypeNode>,
    /// The place of each ID in `nodes`. By UUID and not by typed ID, since the database keeps only that.
    places: HashMap<Uuid, usize>,
    /// The first one found. The visitors cannot return errors, so [`Self::finish`] does.
    conflict: Option<Box<TypeConflict>>,
}

impl TypeNodes {
    pub(super) fn insert(&mut self, node: TypeNode) {
        match self.places.entry(node.id().uuid()) {
            Entry::Vacant(place) => {
                place.insert(self.nodes.len());
                self.nodes.push(node);
            }
            Entry::Occupied(place) => {
                let first = &self.nodes[*place.get()];
                if *first != node {
                    self.conflict.get_or_insert_with(|| {
                        let first = first.clone();
                        Box::new(TypeConflict {
                            first,
                            second: node,
                        })
                    });
                }
            }
        }
    }

    pub(super) fn finish(self) -> Result<Vec<TypeNode>, Box<TypeConflict>> {
        self.conflict.map_or(Ok(self.nodes), Err)
    }
}

impl VisitorState {
    /// The ID of the node that says `syntax` in the present scope. Adds the node if the file has none yet.
    fn type_node<S: TypeSyntax>(&mut self, syntax: S) -> S::Id
    where
        TypeNode: From<SyntaxNode<S>>,
    {
        let scope = self.type_scopes.last();
        let scope = scope.expect("the root module is a scope before any type is visited");
        let node = SyntaxNode::new(*scope, syntax);
        let id = node.id();
        self.type_nodes.insert(node.into());
        id
    }
}

/// The ID of the type `ty` in the present scope. Adds its node and those of the types inside it.
pub(crate) fn get_or_create_type(state: &mut VisitorState, ty: &Type) -> OrdinaryTypeUseId {
    process_typed_type(state, ty)
}

fn collect_path_segments_and_type_arguments(
    state: &mut VisitorState,
    path: &Path,
    arguments: &mut Vec<OrdinaryTypeUseId>,
) -> Vec<String> {
    collect_path_segments_and_type_arguments_until(state, path, path.segments.len(), arguments)
}

fn collect_path_segments_and_type_arguments_until(
    state: &mut VisitorState,
    path: &Path,
    end: usize,
    arguments: &mut Vec<OrdinaryTypeUseId>,
) -> Vec<String> {
    path.segments
        .iter()
        .take(end)
        .map(|seg| {
            match &seg.arguments {
                PathArguments::AngleBracketed(AngleBracketedGenericArguments { args, .. }) => {
                    for arg in args {
                        match arg {
                            GenericArgument::Type(arg_type) => {
                                arguments.push(get_or_create_type(state, arg_type));
                            }
                            GenericArgument::AssocType(assoc_type) => {
                                arguments.push(get_or_create_type(state, &assoc_type.ty));
                            }
                            // `Item: Bound` means that `Item` is some type with that bound, which is what `impl Bound` says.
                            GenericArgument::Constraint(constraint) => {
                                let some_type = Type::ImplTrait(TypeImplTrait {
                                    impl_token: Default::default(),
                                    bounds: constraint.bounds.clone(),
                                });
                                arguments.push(get_or_create_type(state, &some_type));
                            }
                            // Lifetimes and const values have no type of their own.
                            _ => {}
                        }
                    }
                }
                PathArguments::Parenthesized(parenthesized) => {
                    for input in &parenthesized.inputs {
                        arguments.push(get_or_create_type(state, input));
                    }
                    if let ReturnType::Type(_, return_ty) = &parenthesized.output {
                        arguments.push(get_or_create_type(state, return_ty));
                    }
                }
                PathArguments::None => {}
            }

            seg.ident.to_string()
        })
        .collect()
}

fn trait_source_from_ordinary(type_id: OrdinaryTypeUseId) -> TraitTypeUseId {
    match type_id {
        OrdinaryTypeUseId::Named(id) => TraitTypeSourceId::from(id),
        _ => panic!("type id {type_id} is not admissible in trait position"),
    }
}

pub(crate) fn get_or_create_trait_type(state: &mut VisitorState, ty: &Type) -> TraitTypeUseId {
    trait_source_from_ordinary(get_or_create_type(state, ty))
}

pub(crate) fn get_or_create_trait_bound_type(
    state: &mut VisitorState,
    bound: &TraitBound,
) -> TraitTypeUseId {
    let mut arguments = Vec::new();
    let path = collect_path_segments_and_type_arguments(state, &bound.path, &mut arguments);
    let id = state.type_node(TraitBoundType {
        path,
        is_fully_qualified: bound.path.leading_colon.is_some(),
        arguments,
    });
    id.into()
}

/// The bounds of a `dyn` or `impl` type that are traits.
fn trait_bounds<'a>(
    state: &mut VisitorState,
    bounds: impl IntoIterator<Item = &'a TypeParamBound>,
) -> Vec<TraitTypeUseId> {
    bounds
        .into_iter()
        .filter_map(|bound| match bound {
            TypeParamBound::Trait(trait_bound) => {
                Some(get_or_create_trait_bound_type(state, trait_bound))
            }
            TypeParamBound::Lifetime(_) => None,
            _ => None,
        })
        .collect()
}

fn process_typed_type(state: &mut VisitorState, ty: &Type) -> OrdinaryTypeUseId {
    match ty {
        Type::Path(TypePath { path, qself }) => {
            let mut arguments = Vec::new();
            let mut segments =
                collect_path_segments_and_type_arguments(state, path, &mut arguments);
            if qself.is_none() && path.leading_colon.is_some() {
                // `::name::Type`, kept as an import keeps it.
                segments.insert(0, String::new());
            }
            let qualified_self = qself
                .as_ref()
                .map(|qualified_self| get_or_create_type(state, &qualified_self.ty));
            let qualified_trait = qself.as_ref().and_then(|qualified_self| {
                if qualified_self.position == 0 {
                    return None;
                }

                let mut trait_arguments = Vec::new();
                let trait_path = collect_path_segments_and_type_arguments_until(
                    state,
                    path,
                    qualified_self.position,
                    &mut trait_arguments,
                );
                if trait_path.is_empty() {
                    return None;
                }

                let trait_id = state.type_node(NamedType {
                    path: trait_path,
                    is_fully_qualified: path.leading_colon.is_some(),
                    qualified_self: None,
                    qualified_trait: None,
                    arguments: trait_arguments,
                });
                Some(TraitTypeSourceId::from(trait_id))
            });
            let id = state.type_node(NamedType {
                path: segments,
                is_fully_qualified: qself.is_some(),
                qualified_self,
                qualified_trait,
                arguments,
            });
            id.into()
        }
        Type::Reference(TypeReference {
            elem,
            lifetime,
            mutability,
            ..
        }) => {
            let referenced = get_or_create_type(state, elem);
            let id = state.type_node(ReferenceType {
                lifetime: lifetime.as_ref().map(|lt| lt.ident.to_string()),
                is_mutable: mutability.is_some(),
                referenced,
            });
            id.into()
        }
        Type::Slice(type_slice) => {
            let element = get_or_create_type(state, &type_slice.elem);
            state.type_node(SliceType { element }).into()
        }
        Type::Array(type_array) => {
            let element = get_or_create_type(state, &type_array.elem);
            let size = Some(type_array.len.to_token_stream().to_string());
            state.type_node(ArrayType { element, size }).into()
        }
        Type::Tuple(type_tuple) => {
            let elements = type_tuple
                .elems
                .iter()
                .map(|elem| get_or_create_type(state, elem))
                .collect();
            state.type_node(TupleType { elements }).into()
        }
        Type::BareFn(type_bare_fn) => {
            let parameters = type_bare_fn
                .inputs
                .iter()
                .map(|input| get_or_create_type(state, &input.ty))
                .collect();
            let return_type = match &type_bare_fn.output {
                ReturnType::Type(_, return_ty) => Some(get_or_create_type(state, return_ty)),
                ReturnType::Default => None,
            };
            let id = state.type_node(FunctionType {
                parameters,
                return_type,
                is_unsafe: type_bare_fn.unsafety.is_some(),
                is_extern: type_bare_fn.abi.is_some(),
                abi: type_bare_fn
                    .abi
                    .as_ref()
                    .and_then(|abi| abi.name.as_ref().map(|name| name.value())),
            });
            id.into()
        }
        Type::Never(_) => state.type_node(NeverType).into(),
        Type::Infer(_) => state.type_node(InferredType).into(),
        Type::Ptr(type_ptr) => {
            let pointee = get_or_create_type(state, &type_ptr.elem);
            let id = state.type_node(RawPointerType {
                is_mutable: type_ptr.mutability.is_some(),
                pointee,
            });
            id.into()
        }
        Type::TraitObject(type_trait_object) => {
            let bounds = trait_bounds(state, &type_trait_object.bounds);
            let id = state.type_node(TraitObjectType {
                dyn_token: type_trait_object.dyn_token.is_some(),
                bounds,
            });
            id.into()
        }
        Type::ImplTrait(type_impl_trait) => {
            let bounds = trait_bounds(state, &type_impl_trait.bounds);
            state.type_node(ImplTraitType { bounds }).into()
        }
        Type::Paren(type_paren) => {
            let inner = get_or_create_type(state, &type_paren.elem);
            state.type_node(ParenType { inner }).into()
        }
        Type::Macro(type_macro) => {
            let id = state.type_node(MacroType {
                name: type_macro.mac.path.to_token_stream().to_string(),
                tokens: type_macro.mac.tokens.to_string(),
            });
            id.into()
        }
        Type::Group(type_group) => process_typed_type(state, &type_group.elem),
        _ => unreachable!("`supported_syntax` rejects other types before the visitor runs"),
    }
}

#[cfg(test)]
pub(super) mod typed_tests {
    use super::*;
    use crate::discovery::{CrateContext, Dependencies, DevDependencies, Features};
    use crate::parser::nodes::{AnyTypeId, GeneratesAnyNodeId as _, ModuleNodeId};
    use crate::parser::visitor::ActiveCfg;
    use ploke_core::{CrateId, ItemKind, PackagePath};
    use std::path::PathBuf;

    /// At the start of the root module of a crate. Gives the same IDs each time.
    pub(in crate::parser::visitor) fn test_state() -> VisitorState {
        let namespace = Uuid::nil();
        let root = PathBuf::from("/tmp/typed-type-graph-test");
        let context = CrateContext {
            id: CrateId::from_root_path(&root),
            name: "typed_type_graph_test".into(),
            version: "0.0.0".into(),
            namespace,
            root_path: root.clone(),
            files: vec![root.join("src/lib.rs")],
            targets: Vec::new(),
            features: Features::default(),
            dependencies: Dependencies::default(),
            dev_dependencies: DevDependencies::default(),
            workspace_path: None,
            build_script: false,
            inputs_hash: None,
        };
        let active_cfg = ActiveCfg::from_crate_context(&context).expect("known target");
        let lib = PackagePath::new(&root, &root.join("src/lib.rs")).expect("a path in the package");
        let mut state = VisitorState::new(namespace, lib, active_cfg);
        let module_any = state.generate_synthetic_node_id("crate", ItemKind::Module, None);
        let module_id: ModuleNodeId = module_any.try_into().expect("module id");
        state.enter_primary(module_id);
        state
    }

    #[test]
    fn constructs_typed_named_type_with_typed_argument() {
        let mut state = test_state();
        let ty: Type = syn::parse_str("Vec<Result<String, Error>>").expect("type syntax");

        let root_id = get_or_create_type(&mut state, &ty);
        let root = state
            .type_nodes
            .nodes
            .iter()
            .find(|node| node.id() == root_id.into())
            .expect("root type node");

        let TypeNode::Named(named) = root else {
            panic!("expected named root type");
        };
        assert_eq!(named.path, vec!["Vec"]);
        assert_eq!(named.arguments.len(), 1);
        assert_eq!(state.type_nodes.nodes.len(), 4);
    }

    #[test]
    fn constructs_reference_node_with_typed_child_id() {
        let mut state = test_state();
        let ty: Type = syn::parse_str("&'a mut Foo").expect("type syntax");

        let root_id = get_or_create_type(&mut state, &ty);
        let root = state
            .type_nodes
            .nodes
            .iter()
            .find(|node| node.id() == root_id.into())
            .expect("root type node");

        let TypeNode::Reference(reference) = root else {
            panic!("expected reference root type");
        };
        assert_eq!(reference.lifetime.as_deref(), Some("a"));
        assert!(reference.is_mutable);
        assert!(matches!(reference.referenced, OrdinaryTypeUseId::Named(_)));
    }

    #[test]
    fn trait_object_stores_narrow_children_and_widens_for_traversal() {
        let mut state = test_state();
        let ty: Type = syn::parse_str("dyn Iterator<Item = Vec<Foo>> + Send").expect("type syntax");

        // This example has three different syntactic positions:
        //
        // - `dyn Iterator<Item = Vec<Foo>> + Send` is the whole type expression.
        //   Syn parses it as `Type::TraitObject`, so it is an ordinary type use
        //   at the parser-node slot boundary.
        //
        // - `Iterator<Item = Vec<Foo>>` and `Send` are bounds inside that trait
        //   object. Syn parses them as `TypeParamBound::Trait`, so they inhabit
        //   the trait-position family.
        //
        // - `Vec<Foo>` is the associated type value for `Iterator::Item`. Syn
        //   parses that value as ordinary `Type::Path` syntax, so it inhabits
        //   the ordinary type-use family even though it is nested under a trait
        //   bound.
        let root_id = get_or_create_type(&mut state, &ty);
        let root = state
            .type_nodes
            .nodes
            .iter()
            .find(|node| node.id() == root_id.into())
            .expect("root type node");

        let TypeNode::TraitObject(trait_object) = root else {
            panic!("expected trait object root type");
        };
        assert_eq!(trait_object.bounds.len(), 2);

        // The trait object stores the two bounds in the narrow trait-position
        // family. These are not ordinary type-use roots, even though the
        // containing `dyn ...` expression is an ordinary type use.
        assert!(
            trait_object
                .bounds
                .iter()
                .all(|bound| matches!(bound, TraitTypeSourceId::TraitBound(_)))
        );

        // Find the `Iterator<Item = Vec<Foo>>` bound so we can inspect the
        // nested associated type value. This checks the distinction between
        // the trait-position bound itself and the ordinary type syntax inside
        // its generic/associated arguments.
        let iterator_bound = trait_object
            .bounds
            .iter()
            .copied()
            .find_map(|bound| match bound {
                TraitTypeSourceId::TraitBound(id) => {
                    state.type_nodes.nodes.iter().find_map(|node| match node {
                        TypeNode::TraitBound(node)
                            if node.id() == id && node.path == ["Iterator"] =>
                        {
                            Some(node)
                        }
                        _ => None,
                    })
                }
                _ => None,
            })
            .expect("Iterator trait bound node");

        assert_eq!(iterator_bound.arguments.len(), 1);

        // `Vec<Foo>` is stored as `OrdinaryTypeUseId::Named(_)`, not as a trait
        // use. The fact that it appears inside `Iterator<...>` does not make
        // it a trait-position bound; the syntactic position of the argument
        // controls the family.
        assert!(matches!(
            iterator_bound.arguments[0],
            OrdinaryTypeUseId::Named(_)
        ));

        // Traversal is the first point where these narrow child families are
        // widened into `AnyTypeId`. For the root trait-object node, that means
        // its two stored `TraitTypeSourceId` bounds project to
        // `AnyTypeId::TraitBound(_)` children.
        let widened_children: Vec<_> = root.child_type_ids().collect();
        assert!(
            widened_children
                .iter()
                .all(|child| matches!(child, AnyTypeId::TraitBound(_)))
        );
    }
}
