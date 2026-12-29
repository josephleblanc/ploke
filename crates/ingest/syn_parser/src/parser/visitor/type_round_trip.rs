//! What the node of a type leaves out: each node is printed as source and compared with the type it is from.
//!
//! The comparison ignores invisible groups, the `::` of a turbofish and commas at the end of a list. What
//! differs otherwise has to be named in [`Loss`]: without those parts, source and node must be equal.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use ploke_core::IdTrait as _;
use proc_macro2::{Delimiter, Literal, TokenStream, TokenTree};
use quote::{ToTokens, quote};
use rayon::prelude::*;
use syn::punctuated::Punctuated;
use syn::visit::Visit;
use syn::visit_mut::{self, VisitMut};
use syn::{Token, Type, TypeParamBound};
use uuid::Uuid;

use super::supported_syntax::check_file;
use super::type_processing::{get_or_create_type, typed_tests::test_state};
use super::type_processing_syn1;
use crate::parser::nodes::AnyTypeId;
use crate::parser::type_nodes::{
    Abi, ArrayType, Bound, Captured, ConstText, FnPtrParam, FunctionType, GenericArg,
    ImplTraitType, InferredType, LifetimeName, MacroBrackets, MacroType, NamedType, NeverType,
    ParenType, PathSegment, QualifiedSelf, RawPointerType, ReferenceType, SegmentArguments,
    SliceType, TraitBoundType, TraitObjectType, TupleType, TypeNode, TypePath, Variadic,
};
use crate::parser::type_slots::OrdinaryTypeUseId;

/// A part of a type that its node does not have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Loss {
    LastPlus,
    ParamAttribute,
}

impl Loss {
    const ALL: [Self; 2] = [Self::LastPlus, Self::ParamAttribute];

    fn label(self) -> &'static str {
        match self {
            Self::LastPlus => "`+` at the end of the bounds",
            Self::ParamAttribute => "an attribute in a function pointer",
        }
    }
}

/// Takes these parts away, and always what the comparison ignores.
struct Without<'a>(&'a [Loss]);

impl Without<'_> {
    fn has(&self, loss: Loss) -> bool {
        self.0.contains(&loss)
    }

    fn bounds(&self, bounds: &mut Punctuated<TypeParamBound, Token![+]>) {
        if self.has(Loss::LastPlus) {
            bounds.pop_punct();
        }
    }
}

impl VisitMut for Without<'_> {
    fn visit_type_mut(&mut self, ty: &mut Type) {
        while let Type::Group(group) = ty {
            *ty = (*group.elem).clone();
        }
        visit_mut::visit_type_mut(self, ty);
    }

    fn visit_angle_bracketed_generic_arguments_mut(
        &mut self,
        arguments: &mut syn::AngleBracketedGenericArguments,
    ) {
        arguments.colon2_token = None;
        arguments.args.pop_punct();
        visit_mut::visit_angle_bracketed_generic_arguments_mut(self, arguments);
    }

    fn visit_parenthesized_generic_arguments_mut(
        &mut self,
        arguments: &mut syn::ParenthesizedGenericArguments,
    ) {
        arguments.inputs.pop_punct();
        visit_mut::visit_parenthesized_generic_arguments_mut(self, arguments);
    }

    fn visit_type_tuple_mut(&mut self, tuple: &mut syn::TypeTuple) {
        // `(T,)` is a tuple, and `(T)` is not.
        if tuple.elems.len() > 1 {
            tuple.elems.pop_punct();
        }
        visit_mut::visit_type_tuple_mut(self, tuple);
    }

    fn visit_bound_lifetimes_mut(&mut self, binder: &mut syn::BoundLifetimes) {
        binder.lifetimes.pop_punct();
        visit_mut::visit_bound_lifetimes_mut(self, binder);
    }

    fn visit_precise_capture_mut(&mut self, capture: &mut syn::PreciseCapture) {
        capture.params.pop_punct();
        visit_mut::visit_precise_capture_mut(self, capture);
    }

    fn visit_type_bare_fn_mut(&mut self, pointer: &mut syn::TypeBareFn) {
        if let Some(variadic) = &mut pointer.variadic {
            variadic.comma = None;
        } else {
            pointer.inputs.pop_punct();
        }
        for input in &mut pointer.inputs {
            if self.has(Loss::ParamAttribute) {
                input.attrs.clear();
            }
        }
        visit_mut::visit_type_bare_fn_mut(self, pointer);
    }

    fn visit_type_trait_object_mut(&mut self, object: &mut syn::TypeTraitObject) {
        self.bounds(&mut object.bounds);
        visit_mut::visit_type_trait_object_mut(self, object);
    }

    fn visit_type_impl_trait_mut(&mut self, ty: &mut syn::TypeImplTrait) {
        self.bounds(&mut ty.bounds);
        visit_mut::visit_type_impl_trait_mut(self, ty);
    }

    fn visit_constraint_mut(&mut self, constraint: &mut syn::Constraint) {
        self.bounds(&mut constraint.bounds);
        visit_mut::visit_constraint_mut(self, constraint);
    }
}

/// The tokens of `ty` without these parts, one by one.
fn words(ty: &Type, lost: &[Loss]) -> Vec<String> {
    fn add(tokens: TokenStream, words: &mut Vec<String>) {
        for token in tokens {
            let TokenTree::Group(group) = token else {
                words.push(token.to_string());
                continue;
            };
            let [open, close] = match group.delimiter() {
                Delimiter::Parenthesis => ["(", ")"],
                Delimiter::Brace => ["{", "}"],
                Delimiter::Bracket => ["[", "]"],
                Delimiter::None => ["", ""],
            };
            words.push(open.to_string());
            add(group.stream(), words);
            words.push(close.to_string());
        }
    }
    let mut ty = ty.clone();
    Without(lost).visit_type_mut(&mut ty);
    let mut words = Vec::new();
    add(ty.to_token_stream(), &mut words);
    words.retain(|word| !word.is_empty());
    words
}

/// Prints the types of one file.
pub(super) struct Printer(pub(super) HashMap<Uuid, TypeNode>);

/// The patterns have no `..`, so a new field does not compile until it is printed.
impl Printer {
    pub(super) fn ty(&self, id: impl Into<AnyTypeId>) -> TokenStream {
        match &self.0[&id.into().uuid()] {
            TypeNode::Named(node) => {
                let NamedType { path, qualified } = &**node;
                let path = self.path(path);
                let Some(QualifiedSelf {
                    self_type,
                    trait_ref,
                }) = qualified
                else {
                    return path;
                };
                let (self_type, trait_ref) = (self.ty(*self_type), trait_ref.map(|id| self.ty(id)));
                match trait_ref {
                    Some(trait_ref) => quote!(<#self_type as #trait_ref>::#path),
                    None => quote!(<#self_type>::#path),
                }
            }
            TypeNode::Reference(node) => {
                let ReferenceType {
                    lifetime,
                    is_mutable,
                    referenced,
                } = &**node;
                let lifetime = lifetime.as_ref().map(|name| life(name));
                let (mutable, ty) = (is_mutable.then(|| quote!(mut)), self.ty(*referenced));
                quote!(&#lifetime #mutable #ty)
            }
            TypeNode::Slice(node) => {
                let SliceType { element } = &**node;
                let element = self.ty(*element);
                quote!([#element])
            }
            TypeNode::Array(node) => {
                let ArrayType {
                    element,
                    length: ConstText(length),
                } = &**node;
                let (element, length) = (self.ty(*element), code(length));
                quote!([#element; #length])
            }
            TypeNode::Tuple(node) => {
                let TupleType { elements } = &**node;
                let elements = self.list(elements);
                match &elements[..] {
                    [only] => quote!((#only,)),
                    _ => quote!((#(#elements),*)),
                }
            }
            TypeNode::Function(node) => {
                let FunctionType {
                    binder,
                    is_unsafe,
                    abi,
                    parameters,
                    variadic,
                    return_type,
                } = &**node;
                let (binder, output) = (binder_of(binder), self.output(*return_type));
                let is_unsafe = is_unsafe.then(|| quote!(unsafe));
                let abi = match abi {
                    Abi::Rust => None,
                    Abi::ExternDefault => Some(quote!(extern)),
                    Abi::Named(name) => {
                        let name = Literal::string(name);
                        Some(quote!(extern #name))
                    }
                };
                let named = |name: &Option<String>, ty: TokenStream| {
                    let name = name.as_ref().map(|name| code(name));
                    let colon = name.is_some().then(|| quote!(:));
                    quote!(#name #colon #ty)
                };
                let parameters = parameters.iter();
                let parameters =
                    parameters.map(|FnPtrParam { name, ty }| named(name, self.ty(*ty)));
                let variadic = variadic.iter();
                let variadic = variadic.map(|Variadic { name }| named(name, quote!(...)));
                let parameters = parameters.chain(variadic);
                quote!(#binder #is_unsafe #abi fn(#(#parameters),*) #output)
            }
            TypeNode::Never(node) => {
                let NeverType = &**node;
                quote!(!)
            }
            TypeNode::Inferred(node) => {
                let InferredType = &**node;
                quote!(_)
            }
            TypeNode::RawPointer(node) => {
                let RawPointerType {
                    is_mutable,
                    pointee,
                } = &**node;
                let pointee = self.ty(*pointee);
                match is_mutable {
                    true => quote!(*mut #pointee),
                    false => quote!(*const #pointee),
                }
            }
            TypeNode::TraitObject(node) => {
                let TraitObjectType { dyn_token, bounds } = &**node;
                let dyn_token = dyn_token.then(|| quote!(dyn));
                let bounds = self.bounds(bounds);
                quote!(#dyn_token #bounds)
            }
            TypeNode::ImplTrait(node) => {
                let ImplTraitType { bounds } = &**node;
                let bounds = self.bounds(bounds);
                quote!(impl #bounds)
            }
            TypeNode::TraitBound(node) => {
                let TraitBoundType {
                    is_paren,
                    is_tilde_const,
                    is_maybe,
                    binder,
                    path,
                } = &**node;
                let is_tilde_const = is_tilde_const.then(|| quote!(~const));
                let is_maybe = is_maybe.then(|| quote!(?));
                let (binder, path) = (binder_of(binder), self.path(path));
                let bound = quote!(#is_tilde_const #is_maybe #binder #path);
                match is_paren {
                    true => quote!((#bound)),
                    false => bound,
                }
            }
            TypeNode::Paren(node) => {
                let ParenType { inner } = &**node;
                let inner = self.ty(*inner);
                quote!((#inner))
            }
            TypeNode::Macro(node) => {
                let MacroType {
                    name,
                    brackets,
                    tokens,
                } = &**node;
                let (name, tokens) = (code(name), code(tokens));
                match brackets {
                    MacroBrackets::Paren => quote!(#name!(#tokens)),
                    MacroBrackets::Brace => quote!(#name!{#tokens}),
                    MacroBrackets::Bracket => quote!(#name![#tokens]),
                }
            }
        }
    }

    fn list(&self, ids: &[OrdinaryTypeUseId]) -> Vec<TokenStream> {
        ids.iter().map(|id| self.ty(*id)).collect()
    }

    fn output(&self, id: Option<OrdinaryTypeUseId>) -> Option<TokenStream> {
        let ty = self.ty(id?);
        Some(quote!(-> #ty))
    }

    fn path(&self, path: &TypePath) -> TokenStream {
        let TypePath { global, segments } = path;
        let global = global.then(|| quote!(::));
        let segments = segments.iter().map(|PathSegment { name, arguments }| {
            let name = code(name);
            let arguments = match arguments {
                SegmentArguments::None => None,
                SegmentArguments::Angle(arguments) => Some(self.angle(arguments)),
                SegmentArguments::Paren { inputs, output } => {
                    let (inputs, output) = (self.list(inputs), self.output(*output));
                    Some(quote!((#(#inputs),*) #output))
                }
            };
            quote!(#name #arguments)
        });
        quote!(#global #(#segments)::*)
    }

    fn angle(&self, arguments: &[GenericArg]) -> TokenStream {
        let arguments = arguments.iter().map(|argument| self.argument(argument));
        quote!(<#(#arguments),*>)
    }

    fn argument(&self, argument: &GenericArg) -> TokenStream {
        // `Item` and `Item<>` have one node.
        let named = |name: &str, arguments: &[GenericArg]| {
            let name = code(name);
            let arguments = (!arguments.is_empty()).then(|| self.angle(arguments));
            quote!(#name #arguments)
        };
        match argument {
            GenericArg::Lifetime(LifetimeName(name)) => life(name),
            GenericArg::Type(id) => self.ty(*id),
            GenericArg::Const(ConstText(text)) => code(text),
            GenericArg::AssocType {
                name,
                arguments,
                ty,
            } => {
                let (name, ty) = (named(name, arguments), self.ty(*ty));
                quote!(#name = #ty)
            }
            GenericArg::AssocConst {
                name,
                arguments,
                value: ConstText(text),
            } => {
                let (name, value) = (named(name, arguments), code(text));
                quote!(#name = #value)
            }
            GenericArg::AssocBound {
                name,
                arguments,
                bounds,
            } => {
                let name = named(name, arguments);
                let bounds = self.bounds(bounds);
                quote!(#name: #bounds)
            }
        }
    }

    pub(super) fn bounds(&self, bounds: &[Bound]) -> TokenStream {
        let bounds = bounds.iter().map(|bound| match bound {
            Bound::Trait(id) => self.ty(*id),
            Bound::Lifetime(LifetimeName(name)) => life(name),
            Bound::Captures(captured) => {
                let captured = captured.iter().map(|captured| match captured {
                    Captured::Lifetime(LifetimeName(name)) => life(name),
                    Captured::Param(name) => code(name),
                });
                quote!(use<#(#captured),*>)
            }
        });
        quote!(#(#bounds)+*)
    }
}

pub(super) fn binder_of(names: &[LifetimeName]) -> Option<TokenStream> {
    let lifetimes = names.iter().map(|LifetimeName(name)| life(name));
    (!names.is_empty()).then(|| quote!(for<#(#lifetimes),*>))
}

fn code(text: &str) -> TokenStream {
    text.parse().expect("tokens")
}

pub(super) fn life(name: &str) -> TokenStream {
    code(&format!("'{name}"))
}

/// The parts that the nodes of `types` lack, for each type. `Err` has the source and what is printed if they
/// differ in another way.
fn losses(types: &[Type]) -> Vec<Result<Vec<Loss>, [String; 2]>> {
    let mut state = test_state();
    let ids = types.iter().map(|ty| get_or_create_type(&mut state, ty));
    let ids: Vec<_> = ids.collect();
    let nodes = std::mem::take(&mut state.type_nodes).finish();
    let nodes = nodes.expect("no conflict").into_iter();
    let printer = Printer(nodes.map(|node| (node.id().uuid(), node)).collect());
    let pairs = types.iter().zip(ids);
    let compared = pairs.map(|(ty, id)| {
        let printed = printer.ty(id);
        let differ = || Err([ty.to_token_stream(), printed.clone()].map(|t| t.to_string()));
        let Ok(printed) = syn::parse2::<Type>(printed.clone()) else {
            return differ();
        };
        let (written, printed) = (words(ty, &[]), words(&printed, &[]));
        if written == printed {
            return Ok(Vec::new());
        }
        if words(ty, &Loss::ALL) != printed {
            return differ();
        }
        let lost = Loss::ALL.into_iter();
        Ok(lost.filter(|loss| words(ty, &[*loss]) != written).collect())
    });
    compared.collect()
}

/// The types that a file has outside of function bodies, and the bounds, each as `impl Bound`.
#[derive(Default)]
struct Written(Vec<Type>);

impl<'ast> Visit<'ast> for Written {
    fn visit_type(&mut self, ty: &'ast Type) {
        self.0.push(ty.clone());
    }

    fn visit_trait_bound(&mut self, bound: &'ast syn::TraitBound) {
        self.0.push(Type::ImplTrait(syn::TypeImplTrait {
            impl_token: Default::default(),
            bounds: std::iter::once(TypeParamBound::Trait(bound.clone())).collect(),
        }));
    }

    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        self.visit_generics(&item.generics);
        if let Some((_, path, _)) = &item.trait_ {
            let (qself, path) = (None, path.clone());
            self.0.push(Type::Path(syn::TypePath { qself, path }));
        }
        self.visit_type(&item.self_ty);
        item.items
            .iter()
            .for_each(|item| self.visit_impl_item(item));
    }

    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        self.visit_signature(&item.sig);
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        self.visit_signature(&item.sig);
    }

    fn visit_trait_item_fn(&mut self, item: &'ast syn::TraitItemFn) {
        self.visit_signature(&item.sig);
    }

    /// Only the items in the block of a const or static.
    fn visit_expr(&mut self, value: &'ast syn::Expr) {
        if let syn::Expr::Block(value) = value {
            for statement in &value.block.stmts {
                if let syn::Stmt::Item(item) = statement {
                    self.visit_item(item);
                }
            }
        }
    }
}

#[test]
fn a_node_says_what_the_source_does() {
    use Loss::*;
    let cases: &[(&str, &[Loss])] = &[
        ("u8", &[]),
        ("::a::r#type<>::B::<u8,>::C<'a, _, 3, { 1 + 2 }, -1>", &[]),
        ("<T>::Out", &[]),
        ("<T as ::a::Conv<U>>::Out<'a>::X", &[]),
        ("&'a mut [Self]", &[]),
        ("*const [u8; N + 1usize]", &[]),
        ("(*mut !, (u8,), (u8), ())", &[]),
        ("Box<dyn Fn(u8, u16,) -> u8 + Send>", &[]),
        ("dyn Fn()", &[]),
        ("Old + Send", &[]),
        ("impl Tr<A = u8, B<'a> = u8, C = 3, D: Copy + 'a>", &[]),
        ("unsafe extern \"C\" fn(u8, u16) -> u8", &[]),
        ("extern fn()", &[]),
        ("m!(a, b)", &[]),
        ("impl Tr<A: ?Sized + for<'a> Fn(&'a u8)>", &[]),
        ("Box<dyn Tr + 'a>", &[]),
        ("impl Tr + use<'a, T>", &[]),
        ("impl Tr<A: ~const Other + Copy>", &[]),
        ("for<'a, 'b> fn(&'a u8, &'b u8)", &[]),
        ("fn(a: u8, u8, _: u8, r#type: u8)", &[]),
        ("unsafe extern \"C\" fn(u8, ...)", &[]),
        ("unsafe extern \"C\" fn(...)", &[]),
        ("unsafe extern \"C\" fn(a: u8, rest: ...,)", &[]),
        ("[u8; { N + 1 }]", &[]),
        ("dyn (Fn() -> u8) + Send", &[]),
        ("dyn Send +", &[LastPlus]),
        ("fn(#[a] u8)", &[ParamAttribute]),
        ("m![a, b]", &[]),
    ];
    for (source, expected) in cases {
        let ty: Type = syn::parse_str(source).unwrap_or_else(|e| panic!("{source}: {e}"));
        assert_eq!(losses(&[ty]), [Ok(expected.to_vec())], "{source}");
    }
}

/// The visitor for edition 2015 has its types from `syn` 1.
#[test]
fn both_versions_of_syn_give_one_node() {
    let types = [
        "::a::B::<u8>::C<'a, _, 3>",
        "<T as ::a::Conv<U>>::Out",
        "Box<dyn Fn(u8) -> u8 + Send>",
        "impl Tr<A = u8, D: Copy + 'a>",
        "[u8; { N + 1 }]",
        "for<'a> unsafe extern \"C\" fn(a: &'a u8, ...) -> u8",
        "unsafe extern \"C\" fn(u8, rest: ...)",
    ];
    for source in types {
        let mut state = test_state();
        let new = get_or_create_type(&mut state, &syn::parse_str(source).unwrap());
        let old = syn1::parse_str(source).unwrap();
        let old = type_processing_syn1::get_or_create_type(&mut state, &old);
        assert_eq!(old, new, "{source}");
    }
}

#[derive(Default)]
struct Found {
    files: usize,
    /// Files that `syn` 2 cannot read, or with syntax that the parser refuses.
    unread: usize,
    types: usize,
    /// How many types lack each part, and one of them.
    lost: BTreeMap<Loss, (usize, String)>,
    unexplained: Vec<String>,
}

impl Found {
    fn read(file: &Path) -> Self {
        let mut found = Self {
            files: 1,
            ..Self::default()
        };
        let source = std::fs::read_to_string(file).ok();
        let parsed = source.and_then(|source| syn::parse_file(&source).ok());
        let Some(parsed) = parsed.filter(|parsed| check_file(parsed).is_ok()) else {
            found.unread = 1;
            return found;
        };
        let mut written = Written::default();
        written.visit_file(&parsed);
        found.types = written.0.len();
        for (ty, lost) in written.0.iter().zip(losses(&written.0)) {
            match lost {
                Ok(lost) => {
                    let example = || format!("{}: {}", file.display(), ty.to_token_stream());
                    for loss in lost {
                        found.lost.entry(loss).or_insert_with(|| (0, example())).0 += 1;
                    }
                }
                Err([written, printed]) => {
                    let path = file.display();
                    let text = format!("{path}\n  written {written}\n  printed {printed}");
                    found.unexplained.push(text);
                }
            }
        }
        found
    }

    fn and(mut self, other: Self) -> Self {
        self.files += other.files;
        self.unread += other.unread;
        self.types += other.types;
        for (loss, (count, example)) in other.lost {
            self.lost.entry(loss).or_insert((0, example)).0 += count;
        }
        self.unexplained.extend(other.unexplained);
        self
    }
}

/// Prints how many types lack each part. Fails if one differs from its source in a way that is not listed.
#[test]
#[ignore = "reads all packages that cargo has downloaded; run with `--nocapture`"]
fn types_of_the_downloaded_packages() {
    let cargo = std::env::var_os("CARGO_HOME").map(PathBuf::from);
    let cargo = cargo.or_else(|| Some(std::env::home_dir()?.join(".cargo")));
    let sources = cargo.expect("the folder of cargo").join("registry/src");
    let files = walkdir::WalkDir::new(&sources).into_iter();
    let files = files.map(|entry| entry.expect("a readable folder").into_path());
    let files: Vec<_> = files
        .filter(|path| path.is_file() && path.extension().is_some_and(|end| end == "rs"))
        .collect();
    assert!(!files.is_empty(), "no packages in {}", sources.display());

    let pool = rayon::ThreadPoolBuilder::new().stack_size(1 << 28).build();
    let found = pool.expect("threads").install(|| {
        let found = files.par_iter().map(|file| {
            let found = Found::read(file);
            // Otherwise `proc_macro2` keeps the text of every file.
            proc_macro2::extra::invalidate_current_thread_spans();
            found
        });
        found.reduce(Found::default, Found::and)
    });
    let Found {
        files,
        unread,
        types,
        lost,
        unexplained,
    } = found;
    println!("{types} types in {files} files; {unread} files not read");
    for (loss, (count, example)) in &lost {
        println!("{count:>8} {}\n         {example}", loss.label());
    }
    let first = unexplained.iter().take(20);
    let first: Vec<_> = first.map(String::as_str).collect();
    let count = unexplained.len();
    assert!(
        first.is_empty(),
        "{count} not explained:\n{}",
        first.join("\n")
    );
}
