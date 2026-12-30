//! The impls that the built-in derives make are in the graph. A derive of a package is a gap with its name.

use std::collections::{BTreeMap, BTreeSet};

use syn_parser::parser::graph::{GraphAccess, GraphNode, ParsedCodeGraph};
use syn_parser::parser::nodes::{
    AnyTypeId, AsAnyNodeId, CallGap, CallOutcome, ItemSpan, MacroCall,
};
use syn_parser::parser::types::TypeNode;

use super::dependency_macros::parse as parse_packages;
use super::macro_calls::{names, outcomes, parse};

fn call_of(graph: &ParsedCodeGraph, span: ItemSpan) -> (&MacroCall, &str) {
    let ItemSpan::Made { call, start, end } = span else {
        panic!("{span:?} is not made");
    };
    let mut calls = graph.macro_calls().iter();
    let call = calls.find(|it| it.id == call).expect("the call");
    let text = call.made_text.as_deref().expect("a text");
    (call, &text[start as usize..end as usize])
}

/// Each made impl up to its body: the module, the derive and the text.
fn impls(graph: &ParsedCodeGraph) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for node in graph.impls() {
        let (call, text) = call_of(graph, node.span);
        let on = call.derives_on.expect("a derive").as_any();
        let has_type = |it: &syn_parser::parser::nodes::TypeDefNode| it.any_id() == on;
        let ty = graph.defined_types().iter().find(|it| has_type(it));
        let ty = ty.expect("the type").name();
        let owner = graph
            .relations()
            .iter()
            .find(|it| it.target() == node.id.as_any());
        let owner = owner.expect("an owner").source();
        let module = graph.modules().iter().find(|it| it.id.as_any() == owner);
        let module = module.map_or("a block".to_string(), |it| it.path.join("::"));
        for method in &node.methods {
            assert_eq!(method.body, None, "only the compiler knows the body");
            assert_eq!(call_of(graph, method.span).0.id, call.id);
        }
        let methods: Vec<_> = node.methods.iter().map(|it| it.name.as_str()).collect();
        let text = text.strip_prefix("impl").expect("an impl");
        let head = text.split_once('{').expect("a body").0.trim();
        let (path, methods) = (call.path.join("::"), methods.join(" "));
        found.insert(format!(
            "{module} {ty} {path}: {head} [{methods}] {:?}",
            node.cfgs
        ));
    }
    found
}

#[test]
fn an_impl_stands_where_its_item_stands() {
    let lib = r#"
#[derive(Debug, Clone)]
pub struct Pair<'a, T: Send>(&'a T);
mod inner {
    #[cfg(not(foo))]
    #[derive(PartialEq)]
    pub enum Way { In, Out }
    #[derive(Copy, ::std::clone::Clone)]
    pub union Bits { a: u8 }
}
const _: () = { #[derive(Eq)] struct Hidden; };
macro_rules! make { ($n:ident) => { #[derive(Hash)] struct $n; } }
make! { Made }
macro_rules! pass { ($i:item) => { #[cfg(not(bar))] $i } }
pass! { #[derive(Ord)] struct Passed; }
"#;
    for edition in ["2015", "2018", "2021"] {
        let graph = parse(edition, &[("lib.rs", lib)]).expect("parses");
        let expected = [
            "a block Hidden Eq: ::core::cmp::Eq for Hidden [] []",
            "crate Made Hash: ::core::hash::Hash for Made [hash] []",
            "crate Pair Clone: <'a, T: ::core::clone::Clone + Send> ::core::clone::Clone for Pair<'a, T> [clone] []",
            "crate Pair Debug: <'a, T: ::core::fmt::Debug + Send> ::core::fmt::Debug for Pair<'a, T> [fmt] []",
            "crate Passed Ord: ::core::cmp::Ord for Passed [cmp] [\"not (bar)\"]",
            "crate::inner Bits ::std::clone::Clone: ::core::clone::Clone for Bits [clone] []",
            "crate::inner Bits Copy: ::core::marker::Copy for Bits [] []",
            "crate::inner Way PartialEq: ::core::cmp::PartialEq for Way [eq] [\"not (foo)\"]",
        ];
        assert_eq!(impls(&graph), names(&expected), "{edition}");
        let gaps = outcomes(&graph).into_iter().filter_map(|(_, gap)| gap);
        assert_eq!(gaps.count(), 0, "{edition}");
        for call in graph
            .macro_calls()
            .iter()
            .filter(|it| it.derives_on.is_some())
        {
            let path = call.span.written().map(|range| lib[range].to_string());
            assert!(path.is_none_or(|path| path == call.path.join("::")));
        }
    }
}

#[test]
fn a_derive_is_found_by_what_its_name_means() {
    let derives = "#[proc_macro_derive(Serialize, attributes(serde))]\n\
        pub fn derive_serialize(input: proc_macro::TokenStream) -> proc_macro::TokenStream { input }\n\
        #[proc_macro_derive(Debug)]\n\
        pub fn other(input: proc_macro::TokenStream) -> proc_macro::TokenStream { input }\n\
        #[proc_macro]\n\
        pub fn Called(input: proc_macro::TokenStream) -> proc_macro::TokenStream { input }\n";
    let lib = "use ser::Serialize;\nmacro_rules! Clone { () => {} }\n\
        #[derive(Clone, Serialize, ser::Gone, Nowhere)] struct A;\n\
        mod own { use ser::Debug; #[derive(Debug)] struct B; }\n\
        mod renamed { use std::fmt::Debug as Show; #[derive(Show)] struct C; }\n\
        mod all { use ser::*; #[derive(Debug, Called)] struct D; }\n\
        #[derive(absent::Thing)] struct E;\n";
    let graph = parse_packages(&[
        (
            "app/Cargo.toml",
            "app 2021\n[dependencies]\nser = { path = \"../ser\" }\nabsent = \"1\"\n",
        ),
        ("app/src/lib.rs", lib),
        (
            "ser/Cargo.toml",
            "ser 2021\n[dependencies]\nser_derive = { path = \"../ser_derive\" }\n",
        ),
        (
            "ser/src/lib.rs",
            "pub use ser_derive::*;\npub trait Gone {}\n",
        ),
        (
            "ser_derive/Cargo.toml",
            "ser_derive 2021\n[lib]\nproc-macro = true\n",
        ),
        ("ser_derive/src/lib.rs", derives),
    ]);
    let expected = [
        "crate A Clone: ::core::clone::Clone for A [clone] []",
        "crate::renamed C Show: ::core::fmt::Debug for C [fmt] []",
    ];
    assert_eq!(impls(&graph), names(&expected));
    let procedural = |name: &str| CallGap::Procedural {
        package: "ser_derive 0.1.0".to_string(),
        name: name.to_string(),
    };
    let expected = [
        ("Called", CallGap::NotFound),
        ("Debug", procedural("Debug")),
        ("Debug", procedural("Debug")),
        ("Nowhere", CallGap::NotFound),
        ("Serialize", procedural("Serialize")),
        ("absent::Thing", CallGap::NotOnDisk("absent".to_string())),
        ("ser::Gone", CallGap::NotInPackage("ser 0.1.0".to_string())),
    ];
    let gaps = outcomes(&graph).into_iter();
    let gaps: Vec<_> = gaps.filter_map(|(name, gap)| Some((name, gap?))).collect();
    let expected = expected.map(|(name, gap)| (name.to_string(), gap));
    assert_eq!(gaps, expected);
}

/// In both editions, since they are read by two versions of `syn`.
#[test]
fn a_derive_that_makes_nothing_says_why() {
    let lib = "#[derive(Default)] enum E { A }\n#[derive_const(Clone)] struct S;\n";
    for edition in ["2015", "2021"] {
        let graph = parse(edition, &[("lib.rs", lib)]).expect("parses");
        let gap = |text: &str| Some(CallGap::Derive(text.to_string()));
        let expected = [
            (
                "Default".to_string(),
                gap("no variant is marked with `#[default]`"),
            ),
            ("derive".to_string(), gap("`derive_const` is not supported")),
        ];
        assert_eq!(outcomes(&graph), expected, "{edition}");
        assert_eq!(graph.impls().len(), 0);
        let mut calls = graph.macro_calls().iter();
        assert!(calls.all(|call| matches!(call.outcome, CallOutcome::Gap(_))));
    }
    // Only the first `syn` knows this field.
    let lib = "#[derive(Debug)] struct S { async: u8 }\n";
    let graph = parse("2015", &[("lib.rs", lib)]).expect("parses");
    let [(path, Some(CallGap::Derive(_)))] = &outcomes(&graph)[..] else {
        panic!("{:?}", outcomes(&graph));
    };
    assert_eq!(path, "derive");
}

/// How a type is written, for the few kinds that a derive makes.
fn written(types: &BTreeMap<AnyTypeId, &TypeNode>, id: AnyTypeId) -> String {
    let inner = types[&id].child_type_ids().into_iter();
    let inner: Vec<_> = inner.map(|id| written(types, id)).collect();
    let names = |path: &[String]| match inner.as_slice() {
        [] => path.join("::"),
        inner => format!("{}<{}>", path.join("::"), inner.join(", ")),
    };
    match types[&id] {
        TypeNode::Named(node) => names(&node.path),
        TypeNode::TraitRef(node) => names(&node.path),
        TypeNode::Reference(_) => format!("&{}", inner.concat()),
        node => panic!("{node:?}"),
    }
}

/// An item often has eight derives, and all of them have a `&Self`.
#[test]
fn derived_impls_share_the_types_that_mean_the_same() {
    let lib = "#[derive(Clone, PartialEq)] struct A;\n\
        #[derive(Clone, PartialEq)] struct B<T>(T);\n\
        #[derive(Hash)] struct C;\n#[derive(Hash)] struct D;\n";
    for edition in ["2015", "2021"] {
        let graph = parse(edition, &[("lib.rs", lib)]).expect("parses");
        let types = graph.type_graph().iter();
        let types: BTreeMap<_, _> = types.map(|node| (node.id(), node)).collect();
        let mut uses = BTreeMap::<AnyTypeId, usize>::new();
        for node in graph.impls() {
            let params = node.methods.iter().flat_map(|method| &method.parameters);
            let params = params.map(|param| AnyTypeId::from(param.type_id));
            let header = [
                node.self_type.into(),
                node.trait_type.expect("a trait").into(),
            ];
            for id in params.chain(header) {
                *uses.entry(id).or_default() += 1;
            }
        }
        let uses = uses.into_iter();
        let mut uses: Vec<_> = uses
            .map(|(id, count)| (written(&types, id), count))
            .collect();
        uses.sort();
        let expected = [
            // `T` belongs to one impl, so each has its own `B<T>`.
            ("&Self", 1),
            ("&Self", 1),
            ("&Self", 3),
            ("&Self", 3),
            // `__H` belongs to one method.
            ("&__H", 1),
            ("&__H", 1),
            ("::core::clone::Clone", 2),
            ("::core::cmp::PartialEq", 2),
            ("::core::hash::Hash", 2),
            ("A", 2),
            ("B<T>", 1),
            ("B<T>", 1),
            ("C", 1),
            ("D", 1),
        ];
        let expected = expected.map(|(text, count)| (text.to_string(), count));
        assert_eq!(uses, expected, "{edition}");
    }
}
/// What rustc 1.101 refuses, each asked alone since an early error hides later ones. No impl is made without a word.
/// rustc also refuses `Copy` without `Clone`, `Eq` without `PartialEq`, a union that is `Clone` and not `Copy`, and a
/// derive beside an impl by hand. That takes all impls of the program, so it is not decided here. For a `#[default]`
/// without `Default` it makes the impls of the other derives as well.
#[test]
fn a_derive_that_rustc_refuses_says_why() {
    let (in_field, wrong_item, second) = (
        // `derive` cannot be used on items with type macros
        "no derive can be on an item with type parameters and a macro in the type of a field",
        // E0774: `derive` may only be applied to `struct`s, `enum`s and `union`s
        "only a struct, an enum or a union can have a derive",
        // E0119: conflicting implementations of trait `Clone`
        "the item has this derive a second time",
    );
    let cases = [
        (in_field, 0, "#[derive(Clone)] struct S<T>(T, id!(u8));"),
        (
            in_field,
            0,
            "#[derive(Clone)] enum S<T> { A(T, Vec<id!(u8)>) }",
        ),
        (
            in_field,
            0,
            "#[derive(Clone)] struct S<T>(T, [u8; len!()]);",
        ),
        (
            in_field,
            0,
            "pass! { #[derive(Clone)] struct S<T>(T, id!(u8)); }",
        ),
        (wrong_item, 0, "#[derive(Clone)] fn f() {}"),
        (wrong_item, 0, "#[derive()] fn f() {}"),
        (wrong_item, 0, "#[derive(Clone)] trait T {}"),
        (wrong_item, 0, "#[derive(Clone)] type A = u8;"),
        (wrong_item, 1, "struct S; #[derive(Clone)] impl S {}"),
        (wrong_item, 0, "#[derive(Clone)] mod m {}"),
        (wrong_item, 0, "#[derive(Clone)] const C: u8 = 1;"),
        (wrong_item, 0, "#[derive(Clone)] static C: u8 = 1;"),
        (wrong_item, 0, "#[derive(Clone)] use std::vec;"),
        (wrong_item, 0, "#[derive(Clone)] extern \"C\" { fn e(); }"),
        (wrong_item, 0, "extern \"C\" { #[derive(Clone)] fn e(); }"),
        (wrong_item, 0, "#[derive(Clone)] pass! { struct S; }"),
        (
            wrong_item,
            0,
            "#[derive(Clone)] macro_rules! none { () => {} }",
        ),
        (
            wrong_item,
            1,
            "struct S; impl S { #[derive(Clone)] fn f() {} }",
        ),
        (wrong_item, 0, "trait T { #[derive(Clone)] fn f(); }"),
        (wrong_item, 0, "pass! { #[derive(Clone)] fn f() {} }"),
        (second, 1, "#[derive(Clone, Clone)] struct S;"),
        (
            second,
            1,
            "#[derive(Clone)] #[derive(std::clone::Clone)] struct S;",
        ),
    ];
    let rules = "macro_rules! id { ($t:ty) => { $t } }\n\
        macro_rules! pass { ($($t:tt)*) => { $($t)* } }\nmacro_rules! len { () => { 1 } }\n";
    for edition in ["2015", "2021"] {
        for (reason, impls, item) in cases {
            let graph = parse(edition, &[("lib.rs", &format!("{rules}{item}\n"))]).expect("parses");
            let gaps = outcomes(&graph).into_iter().filter_map(|(_, gap)| gap);
            let gaps: Vec<_> = gaps.collect();
            assert_eq!(
                gaps,
                [CallGap::Derive(reason.to_string())],
                "{edition} {item}"
            );
            assert_eq!(graph.impls().len(), impls, "{edition} {item}");
        }
        // Not refused: what is switched off, and a macro in a field of an item without type parameters.
        for item in [
            "#[cfg(any())] #[derive(Clone)] fn f() {}",
            "#[derive(Clone)] struct S<T>(T, #[cfg(any())] id!(u8));",
            "#[derive(Clone)] struct S<'a, const N: usize>(&'a u8, id!(u8), [u8; N]);",
        ] {
            let graph = parse(edition, &[("lib.rs", &format!("{rules}{item}\n"))]).expect("parses");
            assert!(
                outcomes(&graph).into_iter().all(|(_, gap)| gap.is_none()),
                "{edition} {item}"
            );
        }
    }
}
