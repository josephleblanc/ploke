//! The impls that the built-in derives make are in the graph. A derive of a package is a gap with its name.

use std::collections::{BTreeMap, BTreeSet};

use syn_parser::parser::graph::{GraphAccess, GraphNode, ParsedCodeGraph};
use syn_parser::parser::nodes::{
    AnyTypeId, AsAnyNodeId, CallGap, CallOutcome, DerivedBy, DerivedCode, ItemSpan, MacroCall,
};
use syn_parser::parser::types::TypeNode;
use syn_parser::{KnownPackages, parse_crate_with_packages};

use super::dependency_macros::{parse as parse_packages, write_files};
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
        let on = call.place.derives_on().expect("a derive").as_any();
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
            .filter(|it| it.place.derives_on().is_some())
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

/// A package as if it came from crates.io: name and version, the rest of its manifest, its code, and what it needs.
type Download<'a> = (&'a str, &'a str, &'a str, &'a str);

/// `needs`: how the lock file lists what the app needs. `files`: those that are no downloads.
fn with_downloads(needs: &str, files: &[(&str, &str)], downloads: &[Download]) -> ParsedCodeGraph {
    let dir = tempfile::tempdir().expect("a folder");
    let mut lock = format!(
        "version = 4\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [{needs}]\n"
    );
    for (package, manifest, lib, needs) in downloads {
        let (name, version) = package.split_once('@').expect("a version");
        lock += &format!(
            "[[package]]\nname = \"{name}\"\nversion = \"{version}\"\n\
             source = \"registry+https://github.com/rust-lang/crates.io-index\"\ndependencies = [{needs}]\n"
        );
        let folder = format!("home/registry/src/index.crates.io-1/{name}-{version}");
        let files = [
            ("Cargo.toml", &*format!("{package} 2021\n{manifest}")),
            ("src/lib.rs", lib),
            (".cargo-ok", "{\"v\":1}"),
        ];
        let files = files.map(|(path, text)| (format!("{folder}/{path}"), text));
        write_files(
            dir.path(),
            &files.each_ref().map(|(path, text)| (&**path, *text)),
        );
    }
    write_files(dir.path(), files);
    write_files(dir.path(), &[("app/Cargo.lock", &lock)]);
    let known = KnownPackages::in_home(dir.path().join("home"));
    let output = parse_crate_with_packages(&dir.path().join("app"), &known);
    output
        .expect("parses")
        .extract_merged_graph()
        .expect("a graph")
}

/// The app with this file, and packages named as those of `serde` and `thiserror`. `rival` has a derive with the same name.
fn with_known_packages(lib: &str) -> ParsedCodeGraph {
    let macros = "[lib]\nproc-macro = true\n";
    let derive = |name: &str, helpers: &str| {
        format!(
            "#[proc_macro_derive({name}, attributes({helpers}))] pub fn derive_{name}\
             (_: proc_macro::TokenStream) -> proc_macro::TokenStream {{ panic!(\"it was run\") }}\n"
        )
    };
    let serde = [derive("Serialize", "serde"), derive("Deserialize", "serde")].concat();
    with_downloads(
        "\"rival\", \"serde\", \"thiserror\"",
        &[
            (
                "app/Cargo.toml",
                "app 2021\n[dependencies]\nserde = \"1\"\nrival = { path = \"../rival\" }\n\
                 fault = { version = \"2\", package = \"thiserror\" }\n",
            ),
            ("app/src/lib.rs", lib),
            ("rival/Cargo.toml", &format!("rival@1.0.0 2021\n{macros}")),
            ("rival/src/lib.rs", &derive("Serialize", "serde")),
        ],
        &[
            (
                "serde@1.0.228",
                "[dependencies]\nserde_derive = \"1\"\n",
                "pub use serde_derive::{Deserialize, Serialize};\npub trait Serialize {}\npub trait Deserialize<'de> {}\n",
                "\"serde_derive\"",
            ),
            ("serde_derive@1.0.228", macros, &serde, ""),
            (
                "thiserror@2.0.18",
                "[dependencies]\nthiserror-impl = \"2\"\n",
                "pub use thiserror_impl::*;\n",
                "\"thiserror-impl\"",
            ),
            (
                "thiserror-impl@2.0.18",
                macros,
                &derive("Error", "backtrace, error, from, source"),
                "",
            ),
        ],
    )
}

#[test]
fn the_derives_of_serde_and_thiserror_are_made_by_their_rules() {
    let lib = r#"
use serde::{Deserialize as De, Serialize};
#[derive(Serialize, De, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Lamp<'a, T> {
    /// How it shines.
    #[serde(borrow)] name: Name<'a>,
    #[cfg(foo)] absent: Absent<T>,
    #[cfg_attr(not(foo), serde(skip_serializing))] kind: T,
}
mod faults {
    #[derive(Debug, fault::Error)]
    pub enum Fault { #[error("{0}")] Io(#[from] Broken), #[error("gone")] Gone }
}
mod other { #[derive(rival::Serialize)] #[serde(brand_new)] struct Far; }
#[derive(Serialize)] #[serde(brand_new)] struct New;
"#;
    let graph = with_known_packages(lib);
    let expected = [
        "crate Lamp Clone: <'a, T: ::core::clone::Clone> ::core::clone::Clone for Lamp<'a, T> [clone] []",
        "crate Lamp De: <'de: 'a, 'a, T> ::serde::Deserialize<'de> for Lamp<'a, T> where T: ::serde::Deserialize<'de> [deserialize] []",
        "crate Lamp Serialize: <'a, T> ::serde::Serialize for Lamp<'a, T> [serialize] []",
        "crate::faults Fault Debug: ::core::fmt::Debug for Fault [fmt] []",
        "crate::faults Fault fault::Error: ::core::convert::From<Broken> for Fault [from] []",
        "crate::faults Fault fault::Error: ::core::error::Error for Fault [source] []",
        "crate::faults Fault fault::Error: ::core::fmt::Display for Fault [fmt] []",
    ];
    let made: BTreeSet<_> = impls(&graph)
        .iter()
        .map(|text| without_spaces(text))
        .collect();
    let expected: BTreeSet<_> = expected.iter().map(|text| without_spaces(text)).collect();
    assert_eq!(made, expected);

    for node in graph.impls() {
        let (call, _) = call_of(&graph, node.span);
        let wanted = match call.package {
            Some(_) => DerivedBy::Package,
            // Nothing was built.
            None => DerivedBy::Compiler(DerivedCode::OtherCompiler),
        };
        assert_eq!(node.derived_by, Some(wanted), "{:?}", call.path);
    }

    let models = graph.macro_calls().iter().filter_map(|call| {
        assert!(call.place.attribute_on().is_none(), "{call:?}");
        let package = call.package.as_deref()?;
        if matches!(call.outcome, CallOutcome::Gap(_)) {
            return None;
        }
        assert_eq!(call.outcome, CallOutcome::Expanded);
        Some(format!("{}: {package}", call.path.join("::")))
    });
    let expected = [
        "Serialize: serde_derive 1.0.228",
        "De: serde_derive 1.0.228",
        "fault::Error: thiserror-impl 2.0.18",
    ];
    assert_eq!(models.collect::<BTreeSet<_>>(), names(&expected));

    let gaps: Vec<_> = outcomes(&graph)
        .into_iter()
        .filter_map(|(path, gap)| Some((path, gap?)))
        .collect();
    let unknown = CallGap::Derive("the attribute `brand_new` is not known".to_string());
    let rival = CallGap::Procedural {
        package: "rival 1.0.0".to_string(),
        name: "Serialize".to_string(),
    };
    let expected = [
        ("Serialize".to_string(), unknown),
        ("rival::Serialize".to_string(), rival),
    ];
    assert_eq!(gaps, expected);
}

/// Checked with `rustc -Zunpretty=expanded`: serde sees the call and not the type, so `T` of `Calls` has no bound.
#[test]
fn a_procedural_derive_sees_a_call_in_a_type_as_it_is_written() {
    let lib = r#"
macro_rules! list { ($t:ty) => { Vec<$t> }; }
#[derive(serde::Serialize)] pub struct Calls<T> { all: list!(T) }
#[derive(serde::Serialize)] pub struct Written<T> { all: Vec<T> }
"#;
    let graph = with_known_packages(lib);
    let expected = [
        "crate Calls serde::Serialize: <T> ::serde::Serialize for Calls<T> [serialize] []",
        "crate Written serde::Serialize: <T> ::serde::Serialize for Written<T> where T: ::serde::Serialize [serialize] []",
    ];
    let made = impls(&graph);
    let made: BTreeSet<_> = made.iter().map(|text| without_spaces(text)).collect();
    let expected: BTreeSet<_> = expected.iter().map(|text| without_spaces(text)).collect();
    assert_eq!(made, expected);
    let gaps = outcomes(&graph)
        .into_iter()
        .filter(|(_, gap)| gap.is_some());
    assert_eq!(gaps.count(), 0);
}

fn without_spaces(text: &str) -> String {
    text.split_whitespace().collect()
}

/// What `serde` made before is not known, so its derive is left as a gap that names the version, with no impl.
#[test]
fn a_version_that_was_not_compared_has_no_impls() {
    let lib = (
        "app/src/lib.rs",
        "#[derive(serde_derive::Serialize)] pub struct Lamp;",
    );
    let manifest = "[lib]\nproc-macro = true\n";
    let code = "#[proc_macro_derive(Serialize)] pub fn derive_serialize\
         (_: proc_macro::TokenStream) -> proc_macro::TokenStream { panic!(\"it was run\") }\n";
    for (version, is_published, is_known) in [
        ("1.0.228", true, true),
        ("1.0.150", true, false),
        ("1.0.231", true, false),
        // Somebody can write anything into a folder of this name.
        ("1.0.228", false, false),
    ] {
        let package = format!("serde_derive@{version}");
        let graph = match is_published {
            true => {
                let app = "app 2021\n[dependencies]\nserde_derive = \"1\"\n";
                let download = (&*package, manifest, code, "");
                with_downloads(
                    "\"serde_derive\"",
                    &[("app/Cargo.toml", app), lib],
                    &[download],
                )
            }
            false => parse_packages(&[
                (
                    "app/Cargo.toml",
                    "app 2021\n[dependencies]\nserde_derive = { path = \"../serde_derive\" }\n",
                ),
                lib,
                (
                    "serde_derive/Cargo.toml",
                    &format!("{package} 2021\n{manifest}"),
                ),
                ("serde_derive/src/lib.rs", code),
            ]),
        };
        let gap = (!is_known).then(|| CallGap::Procedural {
            package: format!("serde_derive {version}"),
            name: "Serialize".to_string(),
        });
        let expected = [("serde_derive::Serialize".to_string(), gap)];
        assert_eq!(outcomes(&graph), expected);
        assert_eq!(impls(&graph).len(), is_known as usize, "{version}");
        let [call] = graph.macro_calls() else {
            panic!("one call");
        };
        let package = is_known.then(|| format!("serde_derive {version}"));
        assert_eq!(call.package, package);
    }
}

/// A `use` that leads to a module of our own can bring a macro if something in that module is not read. What is known of `serde`
/// says that its derive makes no `use`.
#[test]
fn a_known_derive_brings_no_name_into_its_module() {
    for (inside, is_hidden) in [
        (
            "#[derive(serde::Serialize)] #[serde(rename_all = \"camelCase\")] struct Lid;",
            false,
        ),
        (
            "use serde::Serialize; #[derive(Debug, Serialize)] struct Lid;",
            false,
        ),
        ("#[derive(rival::Serialize)] struct Lid;", true),
        (
            "use rival::Serialize; #[derive(Serialize)] struct Lid;",
            true,
        ),
        (
            "#[derive(serde::Serialize, rival::Serialize)] struct Lid;",
            true,
        ),
        (
            "#[derive(serde::Serialize)] #[rival::other] struct Lid;",
            true,
        ),
        ("use absent::*; #[other] struct Lid;", true),
    ] {
        let lib =
            format!("mod inner {{ {inside} }}\nuse inner::thread_local;\nthread_local! {{}}\n");
        let found = outcomes(&with_known_packages(&lib));
        let hides = |(path, gap): &(String, Option<CallGap>)| {
            path == "thread_local" && matches!(gap, Some(CallGap::Unreadable { .. }))
        };
        assert_eq!(found.iter().any(hides), is_hidden, "{inside}: {found:?}");
    }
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

/// The types in the headers and parameters of all impls, and how often each is used. Two with the same text are two
/// types.
fn uses_in_impls(graph: &ParsedCodeGraph) -> Vec<(String, usize)> {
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
    uses
}

/// An item often has eight derives, and all of them have a `&Self`.
#[test]
fn derived_impls_share_the_types_that_mean_the_same() {
    let lib = "#[derive(Clone, PartialEq)] struct A;\n\
        #[derive(Clone, PartialEq)] struct B<T>(T);\n\
        #[derive(Hash)] struct C;\n#[derive(Hash)] struct D;\n";
    for edition in ["2015", "2021"] {
        let graph = parse(edition, &[("lib.rs", lib)]).expect("parses");
        let uses = uses_in_impls(&graph);
        let expected = [
            // `$crate` in rustc: `std_path` in `rustc_expand/src/build.rs`.
            ("$crate::core::clone::Clone", 2),
            ("$crate::core::cmp::PartialEq", 2),
            ("$crate::core::hash::Hash", 2),
            // `T` belongs to one impl, so each has its own `B<T>`.
            ("&Self", 1),
            ("&Self", 1),
            ("&Self", 3),
            ("&Self", 3),
            // `__H` belongs to one method.
            ("&__H", 1),
            ("&__H", 1),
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

/// The parameters that serde adds belong to one impl as well. They count also if the item cannot be read for the
/// built-in derives, here because of the call of an unknown macro.
#[test]
fn a_parameter_of_a_modelled_derive_belongs_to_its_impl() {
    let lib = "use serde::{Deserialize, Serialize};\n\
        #[derive(Serialize, Deserialize)] struct A;\n\
        #[derive(Serialize, Deserialize)] struct B;\n\
        #[derive(Serialize, Deserialize)] struct G<T> { all: nowhere!(T), one: T }\n";
    let uses = uses_in_impls(&with_known_packages(lib));
    let expected = [
        ("$crate::serde::Deserialize", 1),
        ("$crate::serde::Deserialize", 1),
        ("$crate::serde::Deserialize", 1),
        ("$crate::serde::Serialize", 3),
        ("&Self", 1),
        ("&Self", 1),
        ("&Self", 1),
        ("A", 2),
        ("B", 2),
        ("G<T>", 1),
        ("G<T>", 1),
        ("__D", 1),
        ("__D", 1),
        ("__D", 1),
        ("__S", 1),
        ("__S", 1),
        ("__S", 1),
    ];
    assert_eq!(
        uses,
        expected.map(|(text, count)| (text.to_string(), count))
    );
}

/// `#[from]` writes the type of the field into the header of an impl. All other calls are done by then, so a call
/// there is not expanded. It is a gap of its own inside of the derive, and the type is the call as it is written.
#[test]
fn a_call_in_the_header_of_a_modelled_impl_is_a_gap() {
    for (call, argument) in [("list!(u8)", "u8"), ("list!(list!(u8))", "list ! (u8)")] {
        let lib = format!(
            "macro_rules! list {{ ($t:ty) => {{ Vec<$t> }}; }}\n\
             #[derive(fault::Error)] #[error(\"no\")] struct Fault(#[from] {call});\n"
        );
        let graph = with_known_packages(&lib);
        let calls = graph.macro_calls();
        let derive = calls.iter().find(|it| it.place.derives_on().is_some());
        let derive = derive.expect("the derive");
        assert_eq!(derive.outcome, CallOutcome::Expanded);
        assert_eq!(graph.impls().len(), 3);
        let inside: Vec<_> = calls
            .iter()
            .filter(|it| it.outer == Some(derive.id))
            .collect();
        // In `From<..>`, and in the parameter of `from`
        assert_eq!(inside.len(), 2, "{inside:?}");
        for call in inside {
            assert_eq!(call.path, ["list"]);
            assert!(matches!(call.outcome, CallOutcome::Gap(_)), "{call:?}");
        }
        let types = graph.type_graph().iter();
        let left = types.filter_map(|node| match node {
            TypeNode::Macro(node) => Some((node.name.as_str(), node.tokens.as_str())),
            _ => None,
        });
        assert_eq!(
            left.collect::<BTreeSet<_>>(),
            BTreeSet::from([("list", argument)])
        );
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
        (
            wrong_item,
            0,
            "#[::core::prelude::v1::derive(Clone)] fn f() {}",
        ),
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

/// A macro before the derive gets the item with the derive, and can take it away. After the derive it is too late:
/// rustc has refused it (E0774). `#[test]` hides it only in a build without tests, and ploke reads the tests too.
#[test]
fn a_macro_before_a_derive_can_take_it_away() {
    let refused = CallGap::Derive("only a struct, an enum or a union can have a derive".into());
    // How many gaps an attribute after the derive has: what has no node is not asked for more.
    let items = [
        ("fn f() {}", 1),
        ("mod m {}", 1),
        ("extern \"C\" { fn e(); }", 0),
        ("pass! { struct S; }", 0),
    ];
    let rules = "macro_rules! pass { ($($t:tt)*) => { $($t)* } }\n";
    for edition in ["2015", "2021"] {
        for (item, after) in items {
            let refusals = |attributes: &str| {
                let text = format!("{rules}{attributes} {item}\n");
                let graph = parse(edition, &[("lib.rs", &text)]).expect("parses");
                let gaps = outcomes(&graph).into_iter().filter_map(|(_, gap)| gap);
                let (refusals, others): (Vec<_>, Vec<_>) = gaps.partition(|gap| *gap == refused);
                (refusals.len(), others.len())
            };
            let before = refusals("#[unknown::entry] #[derive(Clone)]");
            assert_eq!(before, (0, 1), "{edition} {item}");
            let found = refusals("#[derive(Clone)] #[unknown::entry]");
            assert_eq!(found, (1, after), "{edition} {item}");
            let beside = refusals("#[allow(unused)] #[test] #[derive(Clone)]");
            assert_eq!(beside, (1, 0), "{edition} {item}");
        }
    }
}

/// An item that has a node is named by its refused derive, so that a question about the item finds the gap.
#[test]
fn a_refused_derive_names_its_item() {
    let items = [
        ("fn f() {}", Some("Function")),
        ("mod m {}", Some("Module")),
        ("type A = u8;", Some("TypeAlias")),
        ("trait T {}", Some("Trait")),
        ("impl S {}", Some("Impl")),
        ("const C: u8 = 1;", Some("Const")),
        ("static C: u8 = 1;", Some("Static")),
        ("use std::{vec, string};", Some("Import")),
        ("extern crate core;", Some("Import")),
        ("macro_rules! none { () => {} }", Some("Macro")),
        ("use std::{};", None),
        ("extern \"C\" {}", None),
        ("pass! {}", None),
    ];
    let inner = [
        ("impl S { @ fn f() {} }", "Method"),
        ("trait T { @ fn f(); }", "Method"),
        ("trait T { @ const C: u8; }", "AssocConst"),
        ("trait T { @ type A; }", "AssocType"),
        ("extern \"C\" { @ fn e(); }", "Function"),
        ("extern \"C\" { @ static E: u8; }", "Static"),
    ];
    let outer = items.map(|(item, kind)| (format!("@ {item}"), kind));
    let inner = inner.map(|(item, kind)| (item.to_string(), Some(kind)));
    for (item, kind) in outer.iter().chain(&inner) {
        for edition in ["2015", "2021"] {
            let item = item.replace('@', "#[derive(Clone)]");
            let text = format!("struct S; macro_rules! pass {{ () => {{}} }}\n{item}\n");
            let graph = parse(edition, &[("lib.rs", &text)]).expect("parses");
            let calls = graph.macro_calls().iter();
            let mut refused = calls.filter(|it| it.path == ["derive"]);
            let call = refused.next().expect("the derive");
            assert!(refused.next().is_none(), "{edition} {item}");
            assert_eq!(call.place.kind_str(), "Derive", "{edition} {item}");
            let on = call.place.derives_on().map(|on| format!("{on:?}"));
            let on = on.as_deref().and_then(|on| on.split('(').next());
            assert_eq!(on, *kind, "{edition} {item}");
        }
    }
}

/// The same for the derives of packages: rustc finds two impls of one trait (E0119).
/// `libc` writes its derives like this.
#[test]
fn a_derive_can_be_named_by_the_path_of_a_prelude() {
    for edition in ["2015", "2021"] {
        for list in ["::core::prelude::v1::derive", "std::prelude::v1::derive"] {
            let lib = format!("#[{list}(::core::clone::Clone, Copy)] pub struct Lamp;");
            let graph = parse(edition, &[("lib.rs", &lib)]).expect("parses");
            let made = outcomes(&graph);
            let wanted = ["::core::clone::Clone", "Copy"].map(|name| (name.to_string(), None));
            assert_eq!(made, wanted, "{edition} {list}");
            assert_eq!(graph.impls().len(), 2, "{edition} {list}");
        }
    }
}

#[test]
fn a_modelled_derive_is_refused_the_second_time() {
    let second = CallGap::Derive("the item has this derive a second time".into());
    for (derives, impls) in [
        ("#[derive(Serialize, Serialize)]", 1),
        ("#[derive(Serialize)] #[derive(serde::Serialize)]", 1),
        ("#[derive(Serialize, Deserialize)]", 2),
    ] {
        let lib = format!("use serde::{{Deserialize, Serialize}};\n{derives} struct S;\n");
        let graph = with_known_packages(&lib);
        assert_eq!(graph.impls().len(), impls, "{derives}");
        let gaps = outcomes(&graph).into_iter().filter_map(|(_, gap)| gap);
        let gaps: Vec<_> = gaps.collect();
        let expected = vec![second.clone(); 2 - impls];
        assert_eq!(gaps, expected, "{derives}");
    }
}

/// The second item of a name that a macro makes has no node, since an attribute macro gives it another name.
#[test]
fn a_derive_on_an_item_without_a_node_is_refused_only_beside_types() {
    for (item, refused) in [("fn f() {}", 2), ("struct S;", 0)] {
        for edition in ["2015", "2021"] {
            let text = format!(
                "macro_rules! twice {{ () => {{ #[derive(Clone)] #[unknown::entry] {item} \
                 #[derive(Clone)] #[unknown::entry] {item} }} }}\ntwice!();\n"
            );
            let graph = parse(edition, &[("lib.rs", &text)]).expect("parses");
            let calls = graph.macro_calls().iter();
            let refusals = calls.filter(|it| it.path == ["derive"]);
            assert_eq!(refusals.count(), refused, "{edition} {item}");
        }
    }
}
