use super::state::VisitorState;
use super::supported_syntax::tilde_const_bound;
use crate::parser::code::Front;
use crate::parser::nodes::{DerivedBy, ImplTraitTypeId, NamedTypeId};
use crate::parser::type_nodes::{
    ArrayType, AssocValue, Bound, FunctionType, GenericArg, GenericArgs, ImplTraitType,
    InferredType, MacroBrackets, MacroType, NamedType, NeverType, ParamNames, ParenType, Polarity,
    Qualifier, RawPointerType, ReferenceType, SegmentArgs, SliceType, TraitObjectType, TraitRef,
    TupleType,
};
use crate::parser::type_slots::{OrdinaryTypeUseId, TraitTypeUseId};
use quote::ToTokens;
use syn::punctuated::Punctuated;
use syn::visit::{self, Visit};
use syn::{
    BoundLifetimes, GenericArgument, GenericParam, Lifetime, Macro, MacroDelimiter, Path,
    PathArguments, PathSegment, ReturnType, Token, TraitBound, TraitBoundModifier, Type,
    TypeParamBound, TypePath,
};

/// Tokens with a space between them. The IDs of types with constants depend on it, so a test holds such a text, in case
/// `proc-macro2` changes how it prints.
pub(crate) fn as_written(tokens: &impl ToTokens) -> String {
    tokens.to_token_stream().to_string()
}

/// What stands in front of the names gets a word first, as in an import.
fn names_and_args<'a>(
    state: &mut VisitorState,
    front: Front,
    segments: impl Iterator<Item = &'a PathSegment>,
) -> (Vec<String>, Vec<SegmentArgs>) {
    let mut names = front.words();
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

fn front_of(state: &VisitorState, path: &Path) -> Front {
    let colons = path.leading_colon;
    state.front(colons.map(|colons| colons.spans[0].byte_range().start))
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
            let value = AssocValue::Bounds(impl_trait(state, &of.bounds));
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

/// The trait that `path` names, in a bound or in the header of an `impl`.
pub(crate) fn get_or_create_trait_ref(state: &mut VisitorState, path: &Path) -> TraitTypeUseId {
    let find = |names: &mut NamesInType| names.visit_path(path);
    with_type_owner(state, find, |state| {
        let front = front_of(state, path);
        let (path, args) = names_and_args(state, front, path.segments.iter());
        state.intern(TraitRef { path, args })
    })
}

/// What a type in the impl of a derive names.
struct NamesInType<'a> {
    params: &'a [String],
    has_param: bool,
    has_self: bool,
}

impl NamesInType<'_> {
    fn add(&mut self, name: String) {
        self.has_self |= name == "Self";
        self.has_param |= self.params.contains(&name);
    }
}

impl<'ast> Visit<'ast> for NamesInType<'_> {
    fn visit_path(&mut self, path: &'ast Path) {
        if path.leading_colon.is_none() {
            self.add(path.segments[0].ident.to_string());
        }
        visit::visit_path(self, path);
    }

    fn visit_lifetime(&mut self, lifetime: &'ast Lifetime) {
        self.add(lifetime.to_string());
    }

    /// The text in its brackets may name a parameter.
    fn visit_macro(&mut self, _: &'ast Macro) {
        self.has_param = true;
    }
}

/// Reads a type. In the impl of a derive it belongs to the widest scope in which it means the same, so that the impls
/// share it. Everywhere else it belongs to the scope around it.
fn with_type_owner<T>(
    state: &mut VisitorState,
    find: impl FnOnce(&mut NamesInType),
    read: impl FnOnce(&mut VisitorState) -> T,
) -> T {
    // What a package wrote can name its own things in a block around the impl, so there a type means what it means there.
    let derived = state.source.derived();
    let Some(derived) = derived.filter(|derived| derived.by != DerivedBy::Recorded) else {
        return read(state);
    };
    let mut names = NamesInType {
        params: &derived.params,
        has_param: false,
        has_self: false,
    };
    find(&mut names);
    let owner = match names {
        NamesInType {
            has_param: true, ..
        } => None,
        NamesInType { has_self: true, .. } => Some(derived.item),
        _ => Some(derived.place),
    };
    let outer = std::mem::replace(&mut state.type_owner, owner);
    let made = read(state);
    state.type_owner = outer;
    made
}

fn trait_bound(state: &mut VisitorState, bound: &TraitBound, is_tilde_const: bool) -> Bound {
    Bound {
        is_tilde_const,
        polarity: match bound.modifier {
            TraitBoundModifier::None => Polarity::Positive,
            TraitBoundModifier::Maybe(_) => Polarity::Maybe,
        },
        for_lifetimes: for_lifetimes(&bound.lifetimes),
        trait_ref: get_or_create_trait_ref(state, &bound.path),
    }
}

/// The names in `for<'a, 'b>`.
pub(crate) fn for_lifetimes(names: &Option<BoundLifetimes>) -> Vec<String> {
    let names = names.iter().flat_map(|names| &names.lifetimes);
    let names = names.map(|name| match name {
        GenericParam::Lifetime(name) => name.lifetime.ident.to_string(),
        _ => unreachable!("`syn` parses only lifetimes in `for<..>`"),
    });
    names.collect()
}

/// What is written after `:`, `dyn` or `impl`.
#[derive(Default)]
pub(crate) struct Bounds {
    pub(crate) traits: Vec<Bound>,
    pub(crate) lifetimes: Vec<String>,
    captures: Option<Vec<String>>,
}

pub(crate) fn split_bounds(
    state: &mut VisitorState,
    bounds: &Punctuated<TypeParamBound, Token![+]>,
) -> Bounds {
    let mut all = Bounds::default();
    for bound in bounds {
        match bound {
            TypeParamBound::Trait(bound) => all.traits.push(trait_bound(state, bound, false)),
            TypeParamBound::Verbatim(tokens) => {
                let bound = tilde_const_bound(tokens).expect("`supported_syntax` checks it");
                all.traits.push(trait_bound(state, &bound, true));
            }
            TypeParamBound::Lifetime(name) => all.lifetimes.push(name.ident.to_string()),
            TypeParamBound::PreciseCapture(names) => {
                all.captures = Some(names.params.iter().map(as_written).collect());
            }
            _ => unreachable!("`supported_syntax` rejects other bounds before the visitor runs"),
        }
    }
    all
}

fn impl_trait(
    state: &mut VisitorState,
    bounds: &Punctuated<TypeParamBound, Token![+]>,
) -> ImplTraitTypeId {
    let Bounds {
        traits,
        lifetimes,
        captures,
    } = split_bounds(state, bounds);
    state.intern(ImplTraitType {
        bounds: traits,
        lifetimes,
        captures,
    })
}

fn named_type(state: &mut VisitorState, TypePath { path, qself }: &TypePath) -> NamedTypeId {
    let front = front_of(state, path);
    let mut segments = path.segments.iter();
    let Some(qself) = qself else {
        let (path, args) = names_and_args(state, front, segments);
        let qualifier = None;
        return state.intern(NamedType {
            path,
            args,
            qualifier,
        });
    };
    // In `<S as a::Trait>::X`, `syn` counts the names of the trait and has them in the same path.
    let self_type = get_or_create_type(state, &qself.ty);
    let of_trait = (qself.position > 0).then(|| {
        let names = segments.by_ref().take(qself.position);
        let (path, args) = names_and_args(state, front, names);
        state.intern(TraitRef { path, args })
    });
    let (path, args) = names_and_args(state, Front::Nothing, segments);
    let qualifier = Some(Qualifier {
        self_type,
        of_trait,
    });
    state.intern(NamedType {
        path,
        args,
        qualifier,
    })
}

/// The ID of a type as written, which is added to the graph with every type inside of it.
pub(crate) fn get_or_create_type(state: &mut VisitorState, ty: &Type) -> OrdinaryTypeUseId {
    let find = |names: &mut NamesInType| names.visit_type(ty);
    with_type_owner(state, find, |state| read_type(state, ty))
}

fn read_type(state: &mut VisitorState, ty: &Type) -> OrdinaryTypeUseId {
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
            let name_of =
                |name: &Option<(syn::Ident, _)>| name.as_ref().map(|(name, _)| name.to_string());
            let mut names: Vec<_> = parameters
                .clone()
                .map(|input| name_of(&input.name))
                .collect();
            if names.iter().all(Option::is_none) {
                names.clear();
            }
            let shape = FunctionType {
                names: ParamNames {
                    parameters: names,
                    variadic: ty.variadic.as_ref().and_then(|last| name_of(&last.name)),
                },
                for_lifetimes: for_lifetimes(&ty.lifetimes),
                is_variadic: ty.variadic.is_some(),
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
            let bounds = split_bounds(state, &ty.bounds);
            let shape = TraitObjectType {
                dyn_token: ty.dyn_token.is_some(),
                bounds: bounds.traits,
                lifetimes: bounds.lifetimes,
            };
            state.intern(shape).into()
        }
        Type::ImplTrait(ty) => impl_trait(state, &ty.bounds).into(),
        Type::Paren(ty) => {
            let inner = get_or_create_type(state, &ty.elem);
            state.intern(ParenType { inner }).into()
        }
        Type::Macro(ty) => {
            if let Some(made) = state.type_of_call(ty) {
                return made;
            }
            let shape = MacroType {
                name: ty.mac.path.to_token_stream().to_string(),
                tokens: ty.mac.tokens.to_string(),
                brackets: match ty.mac.delimiter {
                    MacroDelimiter::Paren(_) => MacroBrackets::Paren,
                    MacroDelimiter::Brace(_) => MacroBrackets::Brace,
                    MacroDelimiter::Bracket(_) => MacroBrackets::Bracket,
                },
            };
            state.intern(shape).into()
        }
        Type::Group(ty) => get_or_create_type(state, &ty.elem),
        _ => unreachable!("`supported_syntax` rejects other types before the visitor runs"),
    }
}

#[cfg(test)]
pub(super) mod typed_tests {
    use super::*;
    use crate::discovery::{Dependencies, Features};
    use crate::parser::nodes::AnyTypeId;
    use crate::parser::nodes::{GeneratesAnyNodeId as _, ModuleNodeId};
    use crate::parser::type_nodes::{TypeNode, types_in};
    use crate::parser::visitor::ActiveCfg;
    use ploke_core::{ItemKind, PackagePath};
    use std::path::PathBuf;
    use std::sync::Arc;
    use uuid::Uuid;

    pub(in crate::parser::visitor) fn test_state() -> VisitorState {
        let namespace = Uuid::new_v4();
        let root = PathBuf::from("/tmp/typed-type-graph-test");
        let cfg = ActiveCfg::of_package(&Features::default(), &Dependencies::default());
        let lib = PackagePath::new(&root, &root.join("src/lib.rs")).expect("a path in the package");
        let mut state = VisitorState::new(
            namespace,
            lib,
            Arc::new(cfg.expect("known target")),
            "".into(),
            false,
        );
        let module_any = state.generate_synthetic_node_id("crate", ItemKind::Module, None);
        let module_id: ModuleNodeId = module_any.try_into().expect("module id");
        state
            .current_primary_defn_scope
            .push(crate::parser::nodes::PrimaryNodeId::from(module_id).into());
        state
    }

    #[test]
    fn constants_are_printed_as_before() {
        let printed = |text: &str| as_written(&syn::parse_str::<syn::Expr>(text).expect(text));
        assert_eq!(printed("{N+1}"), "{ N + 1 }");
        assert_eq!(printed("-  1"), "- 1");
        assert_eq!(printed("f::<3>(a,b)"), "f :: < 3 > (a , b)");
    }

    #[test]
    fn arguments_of_a_trait_are_not_those_of_its_item() {
        let mut state = test_state();
        let ty: Type = syn::parse_str("<S as T<A>>::X").expect("type syntax");
        get_or_create_type(&mut state, &ty);
        let nodes = &state.code_graph.type_graph;
        let args_of = |wanted: &str| {
            let args = nodes.iter().find_map(|node| match node {
                TypeNode::Named(node) if node.path == [wanted] => Some(&node.args),
                TypeNode::TraitRef(node) if node.path == [wanted] => Some(&node.args),
                _ => None,
            });
            types_in(args.expect(wanted)).count()
        };
        assert_eq!((args_of("X"), args_of("T")), (0, 1));
    }

    /// Most of these pairs once had one ID, so the type that came second was stored as the first. Those with `::X` and
    /// `::a` were told apart before too.
    #[test]
    fn different_types_have_different_ids() {
        let pairs = [
            ("fn(u8, u16)", "fn(u8) -> u16"),
            ("A<3>", "A<4>"),
            ("A<'a>", "A<'b>"),
            ("dyn Fn(u8, u16)", "dyn Fn(u8) -> u16"),
            ("dyn I<X: B>", "dyn I<X = impl B>"),
            ("<S as T<A>>::X", "<S as T>::X"),
            ("<S as T>::X", "<S>::T::X"),
            ("::a::B", "a::B"),
            ("dyn B", "dyn ?B"),
            ("dyn B", "dyn B + 'a"),
            ("dyn B<'a>", "dyn for<'a> B<'a>"),
            ("impl B", "impl B + use<>"),
            ("fn(u8)", "fn(u8, ...)"),
            ("fn(&'a u8)", "for<'a> fn(&'a u8)"),
            ("fn(u8)", "fn(a: u8)"),
            ("fn(a: u8, u8)", "fn(u8, a: u8)"),
            ("fn(u8, ...)", "fn(u8, a: ...)"),
            ("I<B<T: Tr>>", "I<B<T: ~const Tr>>"),
            ("m!(a)", "m![a]"),
            ("m!(a)", "m!{a}"),
            ("m![a]", "m!{a}"),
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
        assert_eq!(trait_object.bounds.len(), 2);

        // Find the `Iterator<Item = Vec<Foo>>` bound so we can inspect the
        // nested associated type value. This checks the distinction between
        // the trait-position bound itself and the ordinary type syntax inside
        // its generic/associated arguments.
        let iterator_bound = trait_object
            .bounds
            .iter()
            .find_map(|bound| {
                let mut nodes = state.code_graph.type_graph.iter();
                nodes.find_map(|node| match node {
                    TypeNode::TraitRef(node)
                        if node.id() == bound.trait_ref && node.path == ["Iterator"] =>
                    {
                        Some(node)
                    }
                    _ => None,
                })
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
        // its two stored `TraitRefId` bounds project to
        // `AnyTypeId::TraitRef(_)` children.
        let widened_children = root.child_type_ids();
        assert!(
            widened_children
                .iter()
                .all(|child| matches!(child, AnyTypeId::TraitRef(_)))
        );
    }
}
