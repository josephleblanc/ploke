use super::state::VisitorState;
use crate::parser::nodes::{NamedTypeId, TraitTypeSourceId};
use crate::parser::type_nodes::{
    ArrayType, AssocValue, FunctionType, GenericArg, GenericArgs, ImplTraitType, InferredType,
    MacroType, NamedType, NeverType, ParenType, RawPointerType, ReferenceType, SegmentArgs,
    SliceType, TraitBoundType, TraitObjectType, TupleType,
};
use crate::parser::type_slots::{OrdinaryTypeUseId, TraitTypeUseId};
use quote::ToTokens;
use syn::punctuated::Punctuated;
use syn::{
    GenericArgument, PathArguments, PathSegment, ReturnType, Token, TraitBound, Type,
    TypeParamBound, TypePath,
};

/// Tokens with a space between them. A test holds the ID of such a text, in case `proc-macro2` changes how it prints.
fn as_written(tokens: &impl ToTokens) -> String {
    tokens.to_token_stream().to_string()
}

/// A path that starts with `::` gets an empty name first, as an import does.
fn names_and_args<'a>(
    state: &mut VisitorState,
    is_global: bool,
    segments: impl Iterator<Item = &'a PathSegment>,
) -> (Vec<String>, Vec<SegmentArgs>) {
    let mut names: Vec<_> = is_global.then(String::new).into_iter().collect();
    let mut all = Vec::new();
    for PathSegment { ident, arguments } in segments {
        let segment = names.len();
        names.push(ident.to_string());
        let args = match arguments {
            PathArguments::None => continue,
            PathArguments::AngleBracketed(args) => {
                let args = args.args.iter();
                GenericArgs::Angle(args.map(|arg| generic_arg(state, arg)).collect())
            }
            PathArguments::Parenthesized(args) => {
                let inputs = args.inputs.iter();
                GenericArgs::Fn {
                    inputs: inputs.map(|ty| get_or_create_type(state, ty)).collect(),
                    output: return_type(state, &args.output),
                }
            }
        };
        all.push(SegmentArgs { segment, args });
    }
    (names, all)
}

fn return_type(state: &mut VisitorState, output: &ReturnType) -> Option<OrdinaryTypeUseId> {
    match output {
        ReturnType::Type(_, ty) => Some(get_or_create_type(state, ty)),
        ReturnType::Default => None,
    }
}

fn generic_arg(state: &mut VisitorState, arg: &GenericArgument) -> GenericArg {
    let (name, own_args, value) = match arg {
        GenericArgument::Lifetime(name) => return GenericArg::Lifetime(name.ident.to_string()),
        GenericArgument::Type(ty) => return GenericArg::Type(get_or_create_type(state, ty)),
        GenericArgument::Const(value) => return GenericArg::Const(as_written(value)),
        GenericArgument::AssocType(of) => {
            let value = AssocValue::Type(get_or_create_type(state, &of.ty));
            (&of.ident, &of.generics, value)
        }
        GenericArgument::AssocConst(of) => {
            let value = AssocValue::Const(as_written(&of.value));
            (&of.ident, &of.generics, value)
        }
        GenericArgument::Constraint(of) => {
            let bounds = trait_bounds(state, &of.bounds);
            let value = AssocValue::Bounds(state.intern(ImplTraitType { bounds }));
            (&of.ident, &of.generics, value)
        }
        _ => unreachable!("`supported_syntax` rejects other arguments before the visitor runs"),
    };
    GenericArg::Assoc {
        name: name.to_string(),
        own_args: own_args.as_ref().map(as_written),
        value,
    }
}

pub(crate) fn get_or_create_trait_type(state: &mut VisitorState, ty: &Type) -> TraitTypeUseId {
    match get_or_create_type(state, ty) {
        OrdinaryTypeUseId::Named(id) => id.into(),
        id => panic!("type id {id} is not admissible in trait position"),
    }
}

pub(crate) fn get_or_create_trait_bound_type(
    state: &mut VisitorState,
    bound: &TraitBound,
) -> TraitTypeUseId {
    let (path, args) = names_and_args(state, false, bound.path.segments.iter());
    let id = state.intern(TraitBoundType {
        path,
        is_fully_qualified: bound.path.leading_colon.is_some(),
        args,
    });
    TraitTypeSourceId::from(id)
}

/// Lifetimes in `bounds` have no type of their own.
fn trait_bounds(
    state: &mut VisitorState,
    bounds: &Punctuated<TypeParamBound, Token![+]>,
) -> Vec<TraitTypeUseId> {
    bounds
        .iter()
        .filter_map(|bound| match bound {
            TypeParamBound::Trait(bound) => Some(get_or_create_trait_bound_type(state, bound)),
            _ => None,
        })
        .collect()
}

fn named_type(state: &mut VisitorState, TypePath { path, qself }: &TypePath) -> NamedTypeId {
    let is_global = qself.is_none() && path.leading_colon.is_some();
    let (names, args) = names_and_args(state, is_global, path.segments.iter());
    let qualified_self = qself.as_ref().map(|of| get_or_create_type(state, &of.ty));
    let of_trait = qself.as_ref().filter(|of| of.position > 0);
    let qualified_trait = of_trait.map(|of| {
        let (path_of_trait, args) =
            names_and_args(state, false, path.segments.iter().take(of.position));
        let named = NamedType {
            path: path_of_trait,
            is_fully_qualified: path.leading_colon.is_some(),
            qualified_self: None,
            qualified_trait: None,
            args,
        };
        state.intern(named).into()
    });
    state.intern(NamedType {
        path: names,
        is_fully_qualified: qself.is_some(),
        qualified_self,
        qualified_trait,
        args,
    })
}

/// The ID of a type as written, which is added to the graph with every type inside of it.
pub(crate) fn get_or_create_type(state: &mut VisitorState, ty: &Type) -> OrdinaryTypeUseId {
    match ty {
        Type::Path(ty) => named_type(state, ty).into(),
        Type::Reference(ty) => {
            let shape = ReferenceType {
                lifetime: ty.lifetime.as_ref().map(|name| name.ident.to_string()),
                is_mutable: ty.mutability.is_some(),
                referenced: get_or_create_type(state, &ty.elem),
            };
            state.intern(shape).into()
        }
        Type::Slice(ty) => {
            let element = get_or_create_type(state, &ty.elem);
            state.intern(SliceType { element }).into()
        }
        Type::Array(ty) => {
            let shape = ArrayType {
                element: get_or_create_type(state, &ty.elem),
                length: as_written(&ty.len),
            };
            state.intern(shape).into()
        }
        Type::Tuple(ty) => {
            let elements = ty.elems.iter();
            let elements = elements.map(|ty| get_or_create_type(state, ty)).collect();
            state.intern(TupleType { elements }).into()
        }
        Type::BareFn(ty) => {
            let parameters = ty.inputs.iter();
            let shape = FunctionType {
                parameters: parameters
                    .map(|input| get_or_create_type(state, &input.ty))
                    .collect(),
                return_type: return_type(state, &ty.output),
                is_unsafe: ty.unsafety.is_some(),
                is_extern: ty.abi.is_some(),
                abi: ty
                    .abi
                    .as_ref()
                    .and_then(|abi| abi.name.as_ref())
                    .map(|name| name.value()),
            };
            state.intern(shape).into()
        }
        Type::Never(_) => state.intern(NeverType {}).into(),
        Type::Infer(_) => state.intern(InferredType {}).into(),
        Type::Ptr(ty) => {
            let shape = RawPointerType {
                is_mutable: ty.mutability.is_some(),
                pointee: get_or_create_type(state, &ty.elem),
            };
            state.intern(shape).into()
        }
        Type::TraitObject(ty) => {
            let shape = TraitObjectType {
                dyn_token: ty.dyn_token.is_some(),
                bounds: trait_bounds(state, &ty.bounds),
            };
            state.intern(shape).into()
        }
        Type::ImplTrait(ty) => {
            let bounds = trait_bounds(state, &ty.bounds);
            state.intern(ImplTraitType { bounds }).into()
        }
        Type::Paren(ty) => {
            let inner = get_or_create_type(state, &ty.elem);
            state.intern(ParenType { inner }).into()
        }
        Type::Macro(ty) => {
            let shape = MacroType {
                name: ty.mac.path.to_token_stream().to_string(),
                tokens: ty.mac.tokens.to_string(),
            };
            state.intern(shape).into()
        }
        Type::Group(ty) => get_or_create_type(state, &ty.elem),
        _ => unreachable!("`supported_syntax` rejects other types before the visitor runs"),
    }
}

#[cfg(test)]
mod typed_tests {
    use super::*;
    use crate::discovery::{CrateContext, Dependencies, DevDependencies, Features};
    use crate::parser::nodes::AnyTypeId;
    use crate::parser::nodes::{GeneratesAnyNodeId as _, ModuleNodeId};
    use crate::parser::type_nodes::{TypeNode, types_in};
    use crate::parser::visitor::ActiveCfg;
    use ploke_core::{CrateId, ItemKind, PackagePath};
    use std::path::PathBuf;
    use uuid::Uuid;

    fn test_state() -> VisitorState {
        let namespace = Uuid::new_v4();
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
        state.current_primary_defn_scope.push(module_id.into());
        state
    }

    /// Each pair once had one ID, so the type that came second was stored as the first.
    #[test]
    fn different_types_have_different_ids() {
        let pairs = [
            ("fn(u8, u16)", "fn(u8) -> u16"),
            ("A<3>", "A<4>"),
            ("A<'a>", "A<'b>"),
            ("dyn Fn(u8, u16)", "dyn Fn(u8) -> u16"),
            ("dyn I<X: B>", "dyn I<X = impl B>"),
        ];
        for (one, other) in pairs {
            let mut state = test_state();
            let [one, other] = [one, other].map(|written| {
                let ty: Type = syn::parse_str(written).expect(written);
                (written, get_or_create_type(&mut state, &ty))
            });
            assert_ne!(one.1, other.1, "`{}` and `{}`", one.0, other.0);
        }
    }

    #[test]
    fn constructs_typed_named_type_with_typed_argument() {
        let mut state = test_state();
        let ty: Type = syn::parse_str("Vec<Result<String, Error>>").expect("type syntax");

        let root_id = get_or_create_type(&mut state, &ty);
        let root = state
            .code_graph
            .type_graph
            .iter()
            .find(|node| node.id() == root_id.into())
            .expect("root type node");

        let TypeNode::Named(named) = root else {
            panic!("expected named root type");
        };
        assert_eq!(named.path, vec!["Vec"]);
        assert_eq!(types_in(&named.args).count(), 1);
        assert_eq!(state.code_graph.type_graph.len(), 4);
    }

    #[test]
    fn constructs_reference_node_with_typed_child_id() {
        let mut state = test_state();
        let ty: Type = syn::parse_str("&'a mut Foo").expect("type syntax");

        let root_id = get_or_create_type(&mut state, &ty);
        let root = state
            .code_graph
            .type_graph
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
            .code_graph
            .type_graph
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
        let iterator_bound =
            trait_object
                .bounds
                .iter()
                .copied()
                .find_map(|bound| match bound {
                    TraitTypeSourceId::TraitBound(id) => state
                        .code_graph
                        .type_graph
                        .iter()
                        .find_map(|node| match node {
                            TypeNode::TraitBound(node)
                                if node.id() == id && node.path == ["Iterator"] =>
                            {
                                Some(node)
                            }
                            _ => None,
                        }),
                    _ => None,
                })
                .expect("Iterator trait bound node");

        let GenericArgs::Angle(args) = &iterator_bound.args[0].args else {
            panic!("expected `<..>`");
        };
        let [GenericArg::Assoc { name, value, .. }] = args.as_slice() else {
            panic!("expected one named argument, found {args:?}");
        };
        assert_eq!(name, "Item");

        // `Vec<Foo>` is stored as `OrdinaryTypeUseId::Named(_)`, not as a trait
        // use. The fact that it appears inside `Iterator<...>` does not make
        // it a trait-position bound; the syntactic position of the argument
        // controls the family.
        assert!(matches!(
            value,
            AssocValue::Type(OrdinaryTypeUseId::Named(_))
        ));

        // Traversal is the first point where these narrow child families are
        // widened into `AnyTypeId`. For the root trait-object node, that means
        // its two stored `TraitTypeSourceId` bounds project to
        // `AnyTypeId::TraitBound(_)` children.
        let widened_children = root.child_type_ids();
        assert!(
            widened_children
                .iter()
                .all(|child| matches!(child, AnyTypeId::TraitBound(_)))
        );
    }
}
