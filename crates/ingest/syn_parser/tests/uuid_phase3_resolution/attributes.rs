//! An attribute macro is recorded on its item with what its name means. What belongs to rustc, to a derive or to
//! another macro is not one.

use syn_parser::parser::graph::{GraphAccess, GraphNode, ParsedCodeGraph};
use syn_parser::parser::nodes::{
    AnyNodeId, AsAnyNodeId, CallGap, CallOutcome, CallPlace, MacroCallOwner, TypeDefNode,
};

use super::dependency_macros::parse;

const MACROS: &str = "use proc_macro::TokenStream as T;
#[proc_macro_attribute] pub fn main(_: T, item: T) -> T { item }
#[proc_macro_attribute] pub fn test(_: T, item: T) -> T { item }
#[proc_macro_attribute] pub fn wrap(_: T, item: T) -> T { item }
#[proc_macro] pub fn called(item: T) -> T { item }
#[proc_macro_derive(Read, attributes(serde, r#in))] pub fn read(item: T) -> T { item }
";

/// The app with this file and edition, `run` that gives the macros of `run-macros`, and `absent`, which is not on disk.
fn app(edition: &str, lib: &str) -> ParsedCodeGraph {
    let manifest = format!(
        "app {edition}\n[dependencies]\nrun = {{ path = \"../run\" }}\nabsent = \"1\"\n\
         other_name = {{ path = \"../run\", package = \"run\" }}\n"
    );
    parse(&[
        ("app/Cargo.toml", &manifest),
        ("app/src/lib.rs", lib),
        (
            "run/Cargo.toml",
            "run 2021\n[dependencies]\nrun-macros = { path = \"../macros\" }\n",
        ),
        ("run/src/lib.rs", "pub use run_macros::*;\n"),
        (
            "macros/Cargo.toml",
            "run-macros 2021\n[lib]\nproc-macro = true\n",
        ),
        ("macros/src/lib.rs", MACROS),
    ])
}

fn name_of(graph: &ParsedCodeGraph, id: AnyNodeId) -> String {
    if let Some(node) = graph.impls().iter().find(|node| node.id.as_any() == id) {
        return format!("impl of {}", node.methods.len());
    }
    let methods = graph.impls().iter().flat_map(|node| &node.methods);
    let methods = methods.chain(graph.traits().iter().flat_map(|node| &node.methods));
    let nodes = methods.map(|node| node as &dyn GraphNode);
    let nodes = nodes.chain(graph.functions().iter().map(|node| node as &dyn GraphNode));
    let nodes = nodes.chain(
        graph
            .defined_types()
            .iter()
            .map(|node| node as &dyn GraphNode),
    );
    let nodes = nodes.chain(graph.traits().iter().map(|node| node as &dyn GraphNode));
    let nodes = nodes.chain(graph.modules().iter().map(|node| node as &dyn GraphNode));
    let nodes = nodes.chain(graph.consts().iter().map(|node| node as &dyn GraphNode));
    let mut nodes = nodes.chain(
        graph
            .use_statements()
            .iter()
            .map(|node| node as &dyn GraphNode),
    );
    let node = nodes
        .find(|node| node.any_id() == id)
        .expect("the item is in the graph");
    node.name().to_string()
}

/// Each attribute macro: the item, the text and why its output is not known.
fn attributes(graph: &ParsedCodeGraph, lib: &str) -> Vec<String> {
    let calls = graph.macro_calls().iter().filter_map(|call| {
        let CallPlace::Attribute { on, .. } = call.place else {
            return None;
        };
        let on = on.map_or("nothing".to_string(), |on| name_of(graph, on.into()));
        let text = call.span.written().map_or("made", |range| &lib[range]);
        let CallOutcome::Gap(gap) = &call.outcome else {
            panic!("{call:?}");
        };
        let gap = match gap {
            CallGap::Procedural { package, name } => format!("{package} {name}"),
            CallGap::NotOnDisk(package) => format!("{package} is not on disk"),
            CallGap::NotFound => "not found".to_string(),
            other => panic!("{other:?}"),
        };
        Some(format!("{on}: {text}: {gap}"))
    });
    let mut calls: Vec<_> = calls.collect();
    calls.sort();
    calls
}

#[test]
fn an_attribute_macro_is_recorded_with_its_package() {
    let lib = "use run::wrap;
#[run::main(flavor = \"one\")] pub fn start() {}
#[::other_name::wrap] #[inline] trait Shine { #[wrap] fn on(&self); }
#[wrap] struct Lamp;
#[wrap] impl Lamp { #[wrap] #[must_use] fn glow(&self) {} }
#[wrap] mod inner { pub fn dim() {} }
#[absent::thing] enum Way { In }
#[wrap] pub use inner::dim;
#[wrap] const _: () = {};
#[wrap] extern \"C\" { fn cos(x: f64) -> f64; }
#[cfg_attr(not(foo), wrap(1))] #[cfg_attr(foo, main)] fn added() {}
macro_rules! make { () => { #[wrap] fn made() {} } }
make! {}
";
    for edition in ["2015", "2018", "2021"] {
        let graph = app(edition, lib);
        let expected = [
            "Lamp: wrap: run-macros 0.1.0 wrap",
            "Shine: ::other_name::wrap: run-macros 0.1.0 wrap",
            "Way: absent::thing: absent is not on disk",
            "_: wrap: run-macros 0.1.0 wrap",
            "added: wrap(1): run-macros 0.1.0 wrap",
            "dim: wrap: run-macros 0.1.0 wrap",
            "glow: wrap: run-macros 0.1.0 wrap",
            "impl of 1: wrap: run-macros 0.1.0 wrap",
            "inner: wrap: run-macros 0.1.0 wrap",
            "made: made: run-macros 0.1.0 wrap",
            "nothing: #[wrap] extern \"C\" { fn cos(x: f64) -> f64; }: run-macros 0.1.0 wrap",
            "on: wrap: run-macros 0.1.0 wrap",
            "start: run::main(flavor = \"one\"): run-macros 0.1.0 main",
        ];
        assert_eq!(attributes(&graph, lib), expected, "{edition}");
        let mut calls = graph.macro_calls().iter();
        let glow = calls.find(|call| {
            call.path == ["wrap"]
                && matches!(
                    call.place,
                    CallPlace::Attribute {
                        owner: MacroCallOwner::Impl(_),
                        ..
                    }
                )
        });
        assert!(
            glow.is_some(),
            "an attribute on a method belongs to the impl"
        );
    }
}

#[test]
fn what_belongs_to_rustc_or_to_another_macro_is_no_call() {
    let lib = "#[inline] #[rustfmt::skip] #[allow(dead_code)] #[rustc_dummy] fn plain() {}
#[test] fn normal() {}
#[core::prelude::v1::test] fn long() {}
mod shadowed { use run::test; #[test] fn other() {} }
#[serde(untagged)] #[derive(Clone, run::Read)] #[r#in] struct Both { #[serde(skip)] a: u8 }
#[derive(absent::Thing)] #[thing(a)] struct Unread;
#[run::wrap] #[case(1)] fn cases() {}
struct S;
#[run::wrap] impl S { #[getter] fn get(&self) {} }
#[run::wrap] mod deep { impl super::S { #[new] fn new() {} } }
#[derive(Clone)] #[lost] struct Lost;
#[case(1)] #[run::wrap] fn late() {}
#[called] fn wrong_kind() {}
";
    for edition in ["2018", "2021"] {
        let graph = app(edition, lib);
        let expected = [
            "Lost: lost: not found",
            "cases: run::wrap: run-macros 0.1.0 wrap",
            "deep: run::wrap: run-macros 0.1.0 wrap",
            "impl of 1: run::wrap: run-macros 0.1.0 wrap",
            "late: case(1): not found",
            "late: run::wrap: run-macros 0.1.0 wrap",
            "other: test: run-macros 0.1.0 test",
            "wrong_kind: called: not found",
        ];
        assert_eq!(attributes(&graph, lib), expected, "{edition}");
    }
}

/// Most of them are only in nightly Rust, and `cfg_accessible` can take an item away. So what has no node of its own is
/// a gap, and a definition is not sure. An item is there as written, and nothing tells of them.
#[test]
fn an_attribute_of_rustc_with_an_unclear_effect_is_a_gap_where_no_item_has_it() {
    let lib = "#[coverage(off)] extern \"C\" { fn hidden(); }
#[rustc_dummy] #[inline] extern \"C\" { fn dummy(); }
#[test] extern \"C\" { fn tested(); }
#[inline] #[link(name = \"m\")] extern \"C\" { fn cos(); }
macro_rules! make { ($name:ident) => { fn $name() {} } }
#[optimize(size)] make! { small }
#[cfg_accessible(std::mem)] make! { there }
#[allow(unused)] make! { made }
struct S;
impl S { #[coverage(off)] make! { inner } }
#[allow_internal_unstable(a)] macro_rules! doubtful { () => {} }
doubtful! {}
macro_rules! twice { () => { #[coverage(off)] fn same() {} } }
twice! {}
twice! {}
#[coverage(off)] fn plain() {}
";
    for edition in ["2015", "2021"] {
        let graph = app(edition, lib);
        let calls = graph.macro_calls().iter().map(|call| {
            let outcome = match &call.outcome {
                CallOutcome::Gap(CallGap::BuiltIn(name)) => format!("gap {name}"),
                other => format!("{other:?}"),
            };
            format!("{}: {outcome}", call.path.join("::"))
        });
        let mut calls: Vec<_> = calls.collect();
        calls.sort();
        let expected = [
            "cfg_accessible: gap cfg_accessible",
            "coverage: gap coverage",
            "coverage: gap coverage",
            "coverage: gap coverage",
            "doubtful: ExpandedUnsure",
            "make: Expanded",
            "optimize: gap optimize",
            "rustc_dummy: gap rustc_dummy",
            "test: gap test",
            "twice: Expanded",
            "twice: Expanded",
        ];
        assert_eq!(calls, expected, "{edition}");
        let functions = graph.functions().iter().map(|node| node.name.as_str());
        let mut functions: Vec<_> = functions.collect();
        functions.sort();
        assert_eq!(functions, ["cos", "made", "plain", "same"], "{edition}");
    }
}

/// The nodes and all other calls are the same with and without the macro.
#[test]
fn an_attribute_macro_changes_no_id() {
    let ids = |attribute: &str| {
        let lib = format!(
            "{attribute} fn a() {{}}\nstruct S;\n{attribute} impl S {{ {attribute} fn b() {{}} }}\n\
             {attribute} trait T {{}}\nabsent::m! {{}}\n"
        );
        let graph = app("2021", &lib);
        let functions = graph.functions().iter().map(|node| node.id.as_any());
        let impls = graph.impls().iter();
        let impls = impls.flat_map(|node| [node.id.as_any(), node.methods[0].id.as_any()]);
        let traits = graph.traits().iter().map(|node| node.id.as_any());
        let calls = graph
            .macro_calls()
            .iter()
            .filter(|call| matches!(call.place, CallPlace::Items(_) | CallPlace::Type { .. }));
        let calls = calls.map(|call| AnyNodeId::from(call.id));
        functions
            .chain(impls)
            .chain(traits)
            .chain(calls)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(""), ids("#[run::wrap] #[run::wrap]"));
}

#[test]
fn the_tests_of_a_package_call_its_own_macros() {
    let test = "use run_macros::{Read, wrap};
#[derive(Read)] #[serde] struct Lamp;
#[wrap] #[test] fn first() {}
#[run_macros::main] fn second() {}
";
    let graph = parse(&[
        (
            "app/Cargo.toml",
            "run-macros 2021\n[lib]\nproc-macro = true\n",
        ),
        ("app/src/lib.rs", MACROS),
        ("app/tests/all.rs", test),
    ]);
    let expected = [
        "first: wrap: run-macros 0.1.0 wrap",
        "second: run_macros::main: run-macros 0.1.0 main",
    ];
    assert_eq!(attributes(&graph, test), expected);
    let mut calls = graph.macro_calls().iter();
    let derive = calls.find(|call| call.path == ["Read"]);
    let outcome = &derive.expect("the derive is recorded").outcome;
    let is_found = matches!(outcome, CallOutcome::Gap(CallGap::Procedural { .. }));
    assert!(is_found, "{outcome:?}");
}

/// Such an item is visited later than the others, and its attributes with it.
#[test]
fn an_item_with_a_call_in_its_types_has_its_attributes() {
    for edition in ["2015", "2021"] {
        let lib = "macro_rules! number { () => { u8 }; }\n\
            #[run::wrap] pub fn count() -> number!() { 0 }\n\
            #[test] fn check() -> number!() { 0 }\n";
        let graph = app(edition, lib);
        let found = graph.macro_calls().iter().filter_map(|call| {
            let on = call.place.attribute_on()?;
            let name = name_of(&graph, on.as_any());
            Some((name, call.path.join("::"), call.outcome.clone()))
        });
        let gap = CallGap::Procedural {
            package: "run-macros 2021".to_string(),
            name: "wrap".to_string(),
        };
        let found: Vec<_> = found.collect();
        let [(name, path, CallOutcome::Gap(found))] = &found[..] else {
            panic!("{edition}: {found:?}");
        };
        assert_eq!((&name[..], &path[..]), ("count", "run::wrap"));
        assert_eq!(found.kind_str(), gap.kind_str());
        // The calls in the types are done
        let types = graph.macro_calls().iter();
        let types =
            types.filter(|call| matches!(call.place, CallPlace::Items(_) | CallPlace::Type { .. }));
        assert!(
            types
                .clone()
                .all(|call| call.outcome == CallOutcome::Expanded)
        );
        assert!(types.count() > 0);
    }
}

/// Who has the name decides, also if it is only seen after reading more of a package than its first file.
#[test]
fn a_name_is_not_taken_from_the_first_file_too_early() {
    let library = "run 2021\n[dependencies]\nrun-macros = { path = \"../macros\" }\n\
        other-macros = { path = \"../other\" }\n";
    let macros = |name: &str| format!("{name} 2021\n[lib]\nproc-macro = true\n");
    // The library, the start of the app, and the package that has `wrap` there
    let cases = [
        // In the first file, behind a macro in another one, and next to a trait of this name
        (
            "#[macro_use] mod rules; mod deep; both! { pub use run_macros::wrap; } pub use deep::wrap;",
            "use run::wrap;",
            "run-macros",
        ),
        // Only a module that is not read at first has it
        (
            "mod deep; pub use deep::inner::wrap;",
            "use run::wrap;",
            "other-macros",
        ),
        (
            "mod deep; pub use deep::inner::*;",
            "use run::wrap;",
            "other-macros",
        ),
        // The name of the app comes before that of the glob
        (
            "mod deep; pub use deep::inner::wrap;",
            "use run::wrap; use run_macros::*;",
            "other-macros",
        ),
        // `run_macros` is a module of `run`, and not the package
        (
            "pub mod deep; pub use deep::*;",
            "use run::*; use run_macros::wrap;",
            "other-macros",
        ),
    ];
    for (lib, start, expected) in cases {
        let app = format!("{start}\n#[wrap] fn act() {{}}\n");
        let graph = parse(&[
            (
                "app/Cargo.toml",
                "app 2021\n[dependencies]\nrun = { path = \"../run\" }\nrun-macros = { path = \"../macros\" }\n",
            ),
            ("app/src/lib.rs", &app),
            ("run/Cargo.toml", library),
            ("run/src/lib.rs", lib),
            (
                "run/src/rules.rs",
                "macro_rules! both { ($($all:item)*) => { $($all)* }; }",
            ),
            (
                "run/src/deep.rs",
                "pub trait wrap {} pub mod inner { pub use other_macros::wrap; }\n\
                 pub mod run_macros { pub use other_macros::wrap; }",
            ),
            ("macros/Cargo.toml", &macros("run-macros")),
            ("macros/src/lib.rs", MACROS),
            ("other/Cargo.toml", &macros("other-macros")),
            ("other/src/lib.rs", MACROS),
        ]);
        let [call] = graph.macro_calls() else {
            panic!("{:?}", graph.macro_calls());
        };
        let CallOutcome::Gap(CallGap::Procedural { package, .. }) = &call.outcome else {
            panic!("{lib} {start}: {:?}", call.outcome);
        };
        assert_eq!(package.split(' ').next(), Some(expected), "{lib} {start}");
    }
}

/// What each attribute can do to its item is stored with it, so that nobody has to look for it among all calls.
#[test]
fn an_attribute_says_what_it_can_do_to_its_item() {
    let lib = "#[inline] #[rustfmt::skip] #[allow(dead_code)] fn plain() {}
/// Text
#[cfg(not(absent))] #[test] #[inline] fn normal() {}
#[core::prelude::v1::test] fn long() {}
#[global_allocator] static HEAP: u8 = 1;
#[coverage(off)] #[lang = \"b\"] fn nightly() {}
mod shadowed { use run::test; #[test] fn other() {} }
#[serde(untagged)] #[derive(Clone, run::Read)] #[r#in] struct Both { #[serde(skip)] a: u8, #[odd] b: u8 }
#[derive(absent::Thing)] #[thing(a)] struct Unread { #[thing] c: u8 }
#[derive(Default)] enum Pick { #[default] One, #[serde] Two }
/// Text
#[inline] #[run::wrap] #[case(1)] fn cases() {}
struct S;
#[run::wrap] impl S { #[getter] fn get(&self) {} }
#[case(1)] #[run::wrap] fn late() {}
macro_rules! make { ($(#[$meta:meta])* $name:ident) => { $(#[$meta])* #[run::wrap] fn $name() {} } }
make! { #[test] #[allow(unused)] made }
#[cfg_attr(all(), run::wrap, inline)] #[cfg_attr(any(), run::wrap)] fn by_condition() {}
";
    let expected = [
        "HEAP: global_allocator: Inert",
        "a: serde: Helper",
        "b: odd: Unknown",
        "by_condition: cfg_attr: Inert",
        "by_condition: cfg_attr: Inert",
        "by_condition: inline: Inert",
        "by_condition: run :: wrap: Macro",
        "Both: derive: Inert",
        "Both: r#in: Helper",
        "Both: serde: Helper",
        "One: default: Helper",
        "Pick: derive: Inert",
        "Two: serde: Unknown",
        "Unread: derive: Inert",
        "Unread: thing: Unknown",
        "c: thing: Unknown",
        "cases: case: Unknown",
        "cases: inline: Inert",
        "cases: run :: wrap: Macro",
        "get: getter: Unknown",
        "impl: run :: wrap: Macro",
        "late: case: Macro",
        "late: run :: wrap: Macro",
        "long: core :: prelude :: v1 :: test: Unclear",
        "made: allow: Inert",
        "made: run :: wrap: Macro",
        "made: test: Unclear",
        "nightly: coverage: Unclear",
        "nightly: lang: Unclear",
        "normal: inline: Inert",
        "normal: test: Unclear",
        "other: test: Macro",
        "plain: allow: Inert",
        "plain: inline: Inert",
        "plain: rustfmt :: skip: Tool",
    ];
    let mut expected = expected.map(str::to_string).to_vec();
    expected.sort();
    for edition in ["2015", "2018", "2021"] {
        let mut graph = app(edition, lib);
        let mut names = std::collections::HashMap::new();
        for node in graph.functions() {
            names.insert(node.id.as_any(), node.name.clone());
        }
        names.extend(
            graph
                .statics()
                .iter()
                .map(|node| (node.id.as_any(), node.name.clone())),
        );
        names.extend(
            graph
                .impls()
                .iter()
                .map(|node| (node.id.as_any(), "impl".to_string())),
        );
        for method in graph.impls().iter().flat_map(|node| &node.methods) {
            names.insert(method.id.as_any(), method.name.clone());
        }
        for node in graph.defined_types() {
            names.insert(node.any_id(), node.name().to_string());
            let fields = match node {
                TypeDefNode::Struct(node) => &node.fields[..],
                TypeDefNode::Enum(node) => {
                    let variants = node.variants.iter();
                    names.extend(variants.map(|node| (node.id.into(), node.name.clone())));
                    &[]
                }
                _ => &[],
            };
            names.extend(
                fields
                    .iter()
                    .map(|field| (field.id.into(), field.name.clone().expect("a named field"))),
            );
        }
        let mut found = Vec::new();
        graph.graph.for_each_attributes(|on, _, attributes| {
            for attribute in attributes.iter() {
                let name = names.get(&on).expect("an item with a name");
                found.push(format!(
                    "{name}: {}: {}",
                    attribute.name,
                    attribute.state.as_str()
                ));
            }
        });
        found.sort();
        assert_eq!(found, expected, "{edition}");
    }
}
