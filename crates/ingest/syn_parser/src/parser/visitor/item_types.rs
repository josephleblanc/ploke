//! The types of the aliases and unions in `fixture_nodes`: each item is printed from its node and compared
//! with text written by hand.
//!
//! The facts are those of the tests in `uuid_phase2_partial_graphs/nodes/{type_alias,unions}.rs`, which are left
//! out with `typed_type_graph` and read types in the old form. `ploke-test-tables` has all other values.

use std::sync::LazyLock;

use ploke_common::fixtures_crates_dir;
use ploke_core::IdTrait as _;
use proc_macro2::{Ident, Span, TokenStream};
use quote::{ToTokens as _, quote};

use super::type_round_trip::{Printer, binder_of, life};
use crate::discovery::run_discovery_phase;
use crate::parser::graph::{GraphAccess as _, ParsedCodeGraph};
use crate::parser::nodes::{TypeAliasNode, TypeDefNode, UnionNode};
use crate::parser::types::{GenericParamKind, GenericParamNode, VisibilityKind, WherePredicate};

static FILES: LazyLock<Vec<ParsedCodeGraph>> = LazyLock::new(|| {
    let package = fixtures_crates_dir().join("fixture_nodes");
    let found = run_discovery_phase(None, &[package]).expect("discovery");
    let files = crate::parser::analyze_files_parallel(&found, 0).into_iter();
    files.map(|file| file.expect("a parsed file")).collect()
});

fn ident(name: &str) -> Ident {
    Ident::new(name, Span::call_site())
}

impl Printer {
    fn params(&self, params: &[GenericParamNode]) -> Option<TokenStream> {
        let printed = params.iter().map(|param| match &param.kind {
            GenericParamKind::Type {
                name,
                bounds,
                default,
            } => {
                let name = ident(name);
                let bounds = (!bounds.is_empty()).then(|| self.bounds(bounds));
                let bounds = bounds.map(|bounds| quote!(: #bounds));
                let default = default.map(|id| self.ty(id)).map(|ty| quote!(= #ty));
                quote!(#name #bounds #default)
            }
            GenericParamKind::Lifetime { name, bounds } => {
                assert!(bounds.is_empty(), "none in these files");
                life(name)
            }
            GenericParamKind::Const { .. } => panic!("none in these files"),
        });
        (!params.is_empty()).then(|| quote!(<#(#printed),*>))
    }

    fn predicates(&self, predicates: &[WherePredicate]) -> Option<TokenStream> {
        let printed = predicates.iter().map(|predicate| {
            let predicate = predicate.as_type().expect("no lifetimes in these files");
            let binder = binder_of(&predicate.binder);
            let subject = self.ty(predicate.subject);
            let bounds = self.bounds(&predicate.bounds);
            quote!(#binder #subject: #bounds)
        });
        (!predicates.is_empty()).then(|| quote!(where #(#printed),*))
    }

    fn alias(&self, node: &TypeAliasNode) -> TokenStream {
        let name = ident(&node.name);
        let params = self.params(&node.generic_params);
        let predicates = self.predicates(&node.where_predicates);
        let ty = self.ty(node.type_id);
        quote!(type #name #params #predicates = #ty;)
    }

    fn union(&self, node: &UnionNode) -> TokenStream {
        let name = ident(&node.name);
        let params = self.params(&node.generic_params);
        let predicates = self.predicates(&node.where_predicates);
        let fields = node.fields.iter().map(|field| {
            let public = match field.visibility {
                VisibilityKind::Public => Some(quote!(pub)),
                VisibilityKind::Inherited => None,
                _ => panic!("none in these files"),
            };
            let name = ident(field.name.as_deref().expect("a name"));
            let ty = self.ty(field.type_id);
            quote!(#public #name: #ty)
        });
        quote!(union #name #params #predicates { #(#fields),* })
    }
}

/// The aliases and unions of one file, in the order of the source.
fn printed(file: &str) -> Vec<String> {
    let mut files = FILES
        .iter()
        .filter(|parsed| parsed.file_path.ends_with(file));
    let graph = files.next().expect("the file");
    let types = graph.type_graph().iter();
    let printer = Printer(types.map(|node| (node.id().uuid(), node.clone())).collect());
    let items = graph.defined_types().iter().map(|item| match item {
        TypeDefNode::TypeAlias(node) => printer.alias(node),
        TypeDefNode::Union(node) => printer.union(node),
        _ => panic!("none in these files"),
    });
    items.map(|item| spaced(&item.to_string())).collect()
}

/// With the spaces that `syn` puts in.
fn spaced(item: &str) -> String {
    let item: syn::Item = syn::parse_str(item).expect("an item");
    item.to_token_stream().to_string()
}

fn written(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| spaced(item)).collect()
}

#[test]
fn types_of_aliases() {
    let expected = [
        "type SimpleId = u64;",
        "type InternalCounter = i32;",
        "type CrateBuffer = Vec<u8>;",
        "type Point = (i32, i32);",
        "type GenericContainer<T> = Vec<T>;",
        "type DisplayableContainer<T: std::fmt::Display> = Vec<T>;",
        "type Mapping<K, V> = std::collections::HashMap<K, V>;",
        "type MathOperation = fn(i32, i32) -> i32;",
        "type OldId = String;",
        "type IdAlias = SimpleId;",
        "type ComplexGeneric<T> where T: Clone + Send + 'static = Option<T>;",
        "type InnerSecret = bool;",
        "type InnerPublic = f64;",
        "type OuterPoint = super::Point;",
        "type UseInner = inner::InnerPublic;",
        "type UseOuterPoint = inner::OuterPoint;",
        "type StrSlice<'a> = &'a str;",
        "type MutStrSlice<'a> = &'a mut str;",
        "type ConstRawPtr = *const u8;",
        "type MutRawPtr = *mut u8;",
        "type ByteArray = [u8; 256];",
        "type DynDrawable = dyn std::fmt::Debug;",
    ];
    assert_eq!(printed("src/type_alias.rs"), written(&expected));
}

#[test]
fn types_of_unions() {
    let expected = [
        "union IntOrFloat { pub i: i32, pub f: f32 }",
        "union SecretData { key: u64, flag: bool }",
        "union CrateUnion { ptr: *const u8, offset: usize }",
        "union DocumentedUnion { data: [u8; 16], id: u128 }",
        "union GenericUnion<T> { value: std::mem::ManuallyDrop<T>, raw: usize }",
        "union ReprCUnion { integer: i64, pointer: *mut std::ffi::c_void }",
        "union UnionWithFieldAttr { little_endian_data: u32, always_present: u8 }",
        "union InnerSecret { a: i8, b: u8 }",
        "union InnerPublic { x: f32, y: f32 }",
        "type UseInnerUnion = inner::InnerPublic;",
    ];
    assert_eq!(printed("src/unions.rs"), written(&expected));
}
