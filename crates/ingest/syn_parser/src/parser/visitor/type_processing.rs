use std::collections::HashMap;
use std::collections::hash_map::Entry;

use super::state::VisitorState;
use super::supported_syntax::tilde_const_bound;
use crate::parser::nodes::TraitTypeSourceId;
use crate::parser::type_nodes::{
    Abi, ArrayType, Bound, Captured, ConstText, FnPtrParam, FunctionType, GenericArg,
    ImplTraitType, InferredType, LifetimeName, MacroBrackets, MacroType, NamedType, NeverType,
    ParenType, PathSegment, QualifiedSelf, RawPointerType, ReferenceType, SegmentArguments,
    SliceType, SyntaxNode, TraitBoundType, TraitObjectType, TupleType, TypeConflict, TypeNode,
    TypePath, TypeSyntax, Variadic,
};
use crate::parser::type_slots::{OrdinaryTypeUseId, TraitTypeUseId};
use ploke_core::IdTrait as _;
use proc_macro2::{Group, Punct, Spacing, TokenStream, TokenTree};
use quote::ToTokens;
use syn::{
    AngleBracketedGenericArguments, GenericArgument, Path, PathArguments, ReturnType, TraitBound,
    TraitBoundModifier, Type, TypeParamBound, TypeReference,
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

/// The path of `segments`, with nodes for the types in their arguments.
fn type_path<'a>(
    state: &mut VisitorState,
    global: bool,
    segments: impl Iterator<Item = &'a syn::PathSegment>,
) -> TypePath {
    let segments = segments.map(|syn::PathSegment { ident, arguments }| {
        let arguments = match arguments {
            PathArguments::None => SegmentArguments::None,
            PathArguments::AngleBracketed(arguments) => {
                SegmentArguments::Angle(generic_args(state, arguments))
            }
            PathArguments::Parenthesized(arguments) => {
                let inputs = arguments.inputs.iter();
                let inputs = inputs.map(|ty| get_or_create_type(state, ty)).collect();
                let output = return_type(state, &arguments.output);
                SegmentArguments::Paren { inputs, output }
            }
        };
        PathSegment {
            name: ident.to_string(),
            arguments,
        }
    });
    TypePath {
        segments: segments.collect(),
        global,
    }
}

fn generic_args(
    state: &mut VisitorState,
    arguments: &AngleBracketedGenericArguments,
) -> Vec<GenericArg> {
    let arguments = arguments.args.iter();
    arguments.map(|arg| generic_arg(state, arg)).collect()
}

fn generic_arg(state: &mut VisitorState, argument: &GenericArgument) -> GenericArg {
    // The arguments of an associated type: `Item<'a> = T`.
    let own = |state: &mut VisitorState, generics: &Option<AngleBracketedGenericArguments>| {
        let generics = generics.as_ref();
        generics.map_or(Vec::new(), |generics| generic_args(state, generics))
    };
    match argument {
        GenericArgument::Lifetime(lifetime) => GenericArg::Lifetime(lifetime_name(lifetime)),
        GenericArgument::Type(ty) => GenericArg::Type(get_or_create_type(state, ty)),
        GenericArgument::Const(value) => GenericArg::Const(const_text(value)),
        GenericArgument::AssocType(syn::AssocType {
            ident,
            generics,
            eq_token: _,
            ty,
        }) => GenericArg::AssocType {
            name: ident.to_string(),
            arguments: own(state, generics),
            ty: get_or_create_type(state, ty),
        },
        GenericArgument::AssocConst(syn::AssocConst {
            ident,
            generics,
            eq_token: _,
            value,
        }) => GenericArg::AssocConst {
            name: ident.to_string(),
            arguments: own(state, generics),
            value: const_text(value),
        },
        GenericArgument::Constraint(syn::Constraint {
            ident,
            generics,
            colon_token: _,
            bounds,
        }) => GenericArg::AssocBound {
            name: ident.to_string(),
            arguments: own(state, generics),
            bounds: type_bounds(state, bounds),
        },
        _ => unreachable!("`syn` 2.0 has no other argument"),
    }
}

/// All bounds in a list, for types and for items.
pub(crate) fn type_bounds<'a>(
    state: &mut VisitorState,
    bounds: impl IntoIterator<Item = &'a TypeParamBound>,
) -> Vec<Bound> {
    let bounds = bounds.into_iter().map(|bound| match bound {
        TypeParamBound::Trait(bound) => trait_bound(state, bound, false),
        TypeParamBound::Lifetime(lifetime) => Bound::Lifetime(lifetime_name(lifetime)),
        TypeParamBound::PreciseCapture(capture) => {
            let captured = capture.params.iter().map(|param| match param {
                syn::CapturedParam::Lifetime(name) => Captured::Lifetime(lifetime_name(name)),
                syn::CapturedParam::Ident(name) => Captured::Param(name.to_string()),
                _ => unreachable!("`syn` 2.0 has no other parameter here"),
            });
            Bound::Captures(captured.collect())
        }
        TypeParamBound::Verbatim(tokens) => {
            let bound = tilde_const_bound(tokens);
            trait_bound(state, &bound.expect("`supported_syntax` checks it"), true)
        }
        _ => unreachable!("`syn` 2.0 has no other bound"),
    });
    bounds.collect()
}

fn trait_bound(state: &mut VisitorState, bound: &TraitBound, is_tilde_const: bool) -> Bound {
    let TraitBound {
        paren_token,
        modifier,
        lifetimes,
        path: Path {
            leading_colon,
            segments,
        },
    } = bound;
    let node = TraitBoundType {
        is_paren: paren_token.is_some(),
        is_tilde_const,
        is_maybe: matches!(modifier, TraitBoundModifier::Maybe(_)),
        binder: binder_names(lifetimes),
        path: type_path(state, leading_colon.is_some(), segments.iter()),
    };
    Bound::Trait(state.type_node(node).into())
}

fn return_type(state: &mut VisitorState, output: &ReturnType) -> Option<OrdinaryTypeUseId> {
    match output {
        ReturnType::Type(_, ty) => Some(get_or_create_type(state, ty)),
        ReturnType::Default => None,
    }
}

pub(super) fn lifetime_name(lifetime: &syn::Lifetime) -> LifetimeName {
    LifetimeName(lifetime.ident.to_string())
}

pub(super) fn binder_names(binder: &Option<syn::BoundLifetimes>) -> Vec<LifetimeName> {
    let params = binder.iter().flat_map(|binder| &binder.lifetimes);
    let names = params.map(|param| match param {
        syn::GenericParam::Lifetime(param) => lifetime_name(&param.lifetime),
        _ => unreachable!("`syn` 2.0 reads only lifetimes here"),
    });
    names.collect()
}

pub(super) fn abi_of(written: Option<&syn::Abi>) -> Abi {
    match written {
        None => Abi::Rust,
        Some(syn::Abi { name: None, .. }) => Abi::ExternDefault,
        Some(syn::Abi { name: Some(n), .. }) => Abi::Named(n.value()),
    }
}

pub(super) fn const_text(value: &syn::Expr) -> ConstText {
    ConstText(token_text(value.to_token_stream()))
}

/// Two signs that are one token if no space is between them.
const JOINED: [&str; 22] = [
    "&&", "||", "<<", ">>", "+=", "-=", "*=", "/=", "%=", "^=", "&=", "|=", "==", "!=", "<=", ">=",
    "..", ".=", "::", "->", "=>", "<-",
];

/// The text of tokens, which does not depend on the spaces in the source.
///
/// `syn` keeps the tokens of a macro as they are, and `proc_macro2` prints `,-` and `, -` in two ways. A space
/// inside an operator stays, since `= =` is not `==`.
fn token_text(tokens: TokenStream) -> String {
    fn evened(tokens: TokenStream) -> TokenStream {
        let mut tokens = tokens.into_iter().peekable();
        let mut parts = Vec::new();
        while let Some(token) = tokens.next() {
            parts.push(match token {
                TokenTree::Group(group) => {
                    Group::new(group.delimiter(), evened(group.stream())).into()
                }
                TokenTree::Punct(sign) if sign.spacing() == Spacing::Joint => {
                    let is_joined = match tokens.peek() {
                        Some(TokenTree::Punct(next)) => {
                            let pair = [sign.as_char(), next.as_char()];
                            JOINED.contains(&String::from_iter(pair).as_str())
                        }
                        // The `'` of a lifetime.
                        _ => true,
                    };
                    match is_joined {
                        true => sign.into(),
                        false => Punct::new(sign.as_char(), Spacing::Alone).into(),
                    }
                }
                other => other,
            });
        }
        parts.into_iter().collect()
    }
    evened(tokens).to_string()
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

fn process_typed_type(state: &mut VisitorState, ty: &Type) -> OrdinaryTypeUseId {
    match ty {
        Type::Path(syn::TypePath { path, qself }) => {
            let global = path.leading_colon.is_some();
            let mut segments = path.segments.iter();
            let Some(qself) = qself else {
                let path = type_path(state, global, segments);
                let qualified = None;
                return state.type_node(NamedType { path, qualified }).into();
            };
            let self_type = get_or_create_type(state, &qself.ty);
            // In `<T>::Out` the `::` in front of the path belongs to the qualifier.
            let trait_ref = (qself.position > 0).then(|| {
                let path = type_path(state, global, segments.by_ref().take(qself.position));
                let qualified = None;
                state.type_node(NamedType { path, qualified })
            });
            let path = type_path(state, false, segments);
            let id = state.type_node(NamedType {
                path,
                qualified: Some(QualifiedSelf {
                    self_type,
                    trait_ref,
                }),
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
            let length = const_text(&type_array.len);
            state.type_node(ArrayType { element, length }).into()
        }
        Type::Tuple(type_tuple) => {
            let elements = type_tuple
                .elems
                .iter()
                .map(|elem| get_or_create_type(state, elem))
                .collect();
            state.type_node(TupleType { elements }).into()
        }
        Type::BareFn(pointer) => {
            let name = |name: &Option<(syn::Ident, _)>| name.as_ref().map(|(n, _)| n.to_string());
            let parameters = pointer.inputs.iter().map(|input| FnPtrParam {
                name: name(&input.name),
                ty: get_or_create_type(state, &input.ty),
            });
            let parameters = parameters.collect();
            let return_type = return_type(state, &pointer.output);
            let id = state.type_node(FunctionType {
                binder: binder_names(&pointer.lifetimes),
                is_unsafe: pointer.unsafety.is_some(),
                abi: abi_of(pointer.abi.as_ref()),
                parameters,
                variadic: pointer.variadic.as_ref().map(|variadic| Variadic {
                    name: name(&variadic.name),
                }),
                return_type,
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
            let bounds = type_bounds(state, &type_trait_object.bounds);
            let id = state.type_node(TraitObjectType {
                dyn_token: type_trait_object.dyn_token.is_some(),
                bounds,
            });
            id.into()
        }
        Type::ImplTrait(type_impl_trait) => {
            let bounds = type_bounds(state, &type_impl_trait.bounds);
            state.type_node(ImplTraitType { bounds }).into()
        }
        Type::Paren(type_paren) => {
            let inner = get_or_create_type(state, &type_paren.elem);
            state.type_node(ParenType { inner }).into()
        }
        Type::Macro(type_macro) => {
            let id = state.type_node(MacroType {
                name: type_macro.mac.path.to_token_stream().to_string(),
                brackets: match type_macro.mac.delimiter {
                    syn::MacroDelimiter::Paren(_) => MacroBrackets::Paren,
                    syn::MacroDelimiter::Brace(_) => MacroBrackets::Brace,
                    syn::MacroDelimiter::Bracket(_) => MacroBrackets::Bracket,
                },
                tokens: token_text(type_macro.mac.tokens.clone()),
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
        assert_eq!(named.path.names(), ["Vec"]);
        assert_eq!(root.child_type_ids().len(), 1);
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
                .all(|bound| matches!(bound, Bound::Trait(TraitTypeSourceId::TraitBound(_))))
        );

        // Find the `Iterator<Item = Vec<Foo>>` bound so we can inspect the
        // nested associated type value. This checks the distinction between
        // the trait-position bound itself and the ordinary type syntax inside
        // its generic/associated arguments.
        let iterator_bound = trait_object
            .bounds
            .iter()
            .find_map(|bound| match bound.trait_id()? {
                TraitTypeSourceId::TraitBound(id) => {
                    state.type_nodes.nodes.iter().find_map(|node| match node {
                        TypeNode::TraitBound(node)
                            if node.id() == id && node.path.names() == ["Iterator"] =>
                        {
                            Some(node)
                        }
                        _ => None,
                    })
                }
                _ => None,
            })
            .expect("Iterator trait bound node");

        // `Vec<Foo>` is stored as `OrdinaryTypeUseId::Named(_)`, not as a trait
        // use. The fact that it appears inside `Iterator<...>` does not make
        // it a trait-position bound; the syntactic position of the argument
        // controls the family.
        let SegmentArguments::Angle(arguments) = &iterator_bound.path.segments[0].arguments else {
            panic!("expected `<Item = Vec<Foo>>`");
        };
        assert!(matches!(
            &arguments[..],
            [GenericArg::AssocType { name, ty: OrdinaryTypeUseId::Named(_), .. }] if name == "Item"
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
