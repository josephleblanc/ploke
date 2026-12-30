//! What the names in the code of functions, consts and statics lead to.

use std::collections::HashMap;

use syn_parser::parser::bodies::BodyOwnerId;
use syn_parser::parser::nodes::{AnyNodeId, TypeDefNode};
use syn_parser::resolve::type_resolution_v2::bodies::{
    BodyCause, BodyReport, BodyTargetId, resolve_types_and_bodies,
};
use syn_parser::{GraphAccess, ParserOutput, try_run_phases_and_merge};

pub(super) fn parse_in(edition: &str, text: &str) -> ParserOutput {
    let dir = tempfile::tempdir().expect("temporary folder");
    let manifest =
        format!("[package]\nname = \"names\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
    std::fs::create_dir(dir.path().join("src")).expect("folder");
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
    std::fs::write(dir.path().join("src/lib.rs"), text).expect("source file");
    try_run_phases_and_merge(dir.path()).expect("the package parses")
}

fn reports(output: &ParserOutput) -> Vec<BodyReport<'_>> {
    let graph = output.merged_graph.as_ref().expect("a graph");
    let found = resolve_types_and_bodies(graph, &output.module_trees);
    found.expect("bodies").1.bodies
}

/// The byte at which each item starts.
fn starts_of(output: &ParserOutput) -> HashMap<AnyNodeId, usize> {
    let graph = output.merged_graph.as_ref().expect("a graph");
    let mut starts: Vec<(AnyNodeId, usize)> = Vec::new();
    let mut add = |id: AnyNodeId, span: syn_parser::parser::nodes::ItemSpan| {
        starts.extend(span.written().map(|span| (id, span.start)));
    };
    for node in graph.functions() {
        add(node.id.into(), node.span);
    }
    for node in graph.consts() {
        add(node.id.into(), node.span);
    }
    for node in graph.statics() {
        add(node.id.into(), node.span);
    }
    for node in graph.defined_types() {
        match node {
            TypeDefNode::Struct(node) => add(node.id.into(), node.span),
            TypeDefNode::Union(node) => add(node.id.into(), node.span),
            TypeDefNode::Enum(_) | TypeDefNode::TypeAlias(_) => {}
        }
    }
    let methods = graph
        .impls()
        .iter()
        .map(|node| (&node.methods, &node.assoc_consts));
    let of_traits = graph.traits().iter();
    let of_traits = of_traits.map(|node| (&node.methods, &node.assoc_consts));
    for (methods, consts) in methods.chain(of_traits) {
        for node in methods {
            add(node.id.into(), node.span);
        }
        for node in consts {
            add(node.id.into(), node.span);
        }
    }
    starts.into_iter().collect()
}

/// Every use in code, in order: its text, kind, and the kind and line of the target, or the cause why there is none.
fn uses_in(edition: &str, text: &str) -> Vec<String> {
    let output = parse_in(edition, text);
    let starts = starts_of(&output);
    let line = |start: &usize| text[..*start].matches('\n').count() + 1;
    let reports = reports(&output);
    assert!(reports.iter().all(|report| !report.is_unread));
    let mut all = Vec::new();
    for report in reports {
        for link in report.links {
            let id = AnyNodeId::from(link.target);
            let line = starts.get(&id).map(|start| format!("@{}", line(start)));
            let target = format!("{}{}", link.target.kind_str(), line.unwrap_or_default());
            all.push((report.owner, link.place, link.kind, target));
        }
        for gap in report.gaps {
            all.push((
                report.owner,
                gap.place,
                gap.kind,
                gap.cause.label().to_string(),
            ));
        }
    }
    let mut found: Vec<_> = all
        .into_iter()
        .map(|(owner, place, kind, target)| {
            let start = starts[&AnyNodeId::from(owner)];
            let (from, to) = (start + place.start as usize, start + place.end as usize);
            (
                from,
                format!("{} {} {target}", &text[from..to], kind.as_str()),
            )
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, line)| line).collect()
}

fn uses(text: &str) -> Vec<String> {
    uses_in("2021", text)
}

const ITEMS: &str = "\
pub fn helper() -> u8 { 1 }
pub const TOP: u8 = 2;
pub static LEVEL: u8 = 3;
pub struct Lamp { pub on: bool }
pub struct Unit;
pub enum Mode { Off, On(u8) }
impl Lamp {
pub fn new() -> Self { Self { on: true } }
pub const SIZE: u8 = 4;
}
pub trait Shape {
fn area() -> u8;
}
impl Shape for Lamp {
fn area() -> u8 { 5 }
}
pub mod inner {
pub fn deep() {}
}
";

/// What `code`, on line 20 under [`ITEMS`], uses.
fn below_items(code: &str) -> Vec<String> {
    let mut found = uses(&format!("{ITEMS}{code}\n"));
    // `Self { on: true }` of `new`
    assert_eq!(found.remove(0), "Self Literal Struct@4");
    found
}

#[test]
fn names_of_items_lead_to_them() {
    for (code, wanted) in [
        ("helper();", "helper Call Function@1"),
        ("let f = helper;", "helper Value Function@1"),
        ("crate::helper();", "crate::helper Call Function@1"),
        ("inner::deep();", "inner::deep Call Function@18"),
        ("let a = TOP;", "TOP Value Const@2"),
        ("let a = LEVEL;", "LEVEL Value Static@3"),
        ("let a = Lamp { on: true };", "Lamp Literal Struct@4"),
        ("let Lamp { on } = lamp;", "Lamp Pattern Struct@4"),
        ("let a = Unit;", "Unit Value Struct@5"),
        ("let a = Mode::Off;", "Mode::Off Value Variant"),
        ("let a = Mode::On(1);", "Mode::On Call Variant"),
        ("Lamp::new();", "Lamp::new Call Method@8"),
        ("let a = Lamp::SIZE;", "Lamp::SIZE Value AssocConst@9"),
        (
            "<Lamp as Shape>::area();",
            "<Lamp as Shape>::area Call Method@12",
        ),
        ("Shape::area();", "Shape::area Call Method@12"),
    ] {
        let found = below_items(&format!("fn go(lamp: Lamp) {{ {code} }}"));
        assert_eq!(found, [wanted], "{code}");
    }
}

// `area` is an item of a trait, and which one needs the traits of `Lamp`.
#[test]
fn what_needs_types_is_a_gap_with_its_cause() {
    for (code, wanted) in [
        ("lamp.glow();", "glow MethodCall needs types"),
        ("T::area();", "T::area Call needs types"),
        ("Lamp::area();", "Lamp::area Call of a trait"),
        ("missing();", "missing Call not found"),
    ] {
        let found = below_items(&format!("fn go<T: Shape>(lamp: Lamp) {{ {code} }}"));
        assert_eq!(found, [wanted], "{code}");
    }
    let found = below_items("fn go() { println!(\"{}\", helper()); }");
    assert_eq!(found.len(), 1);
    assert!(found[0].ends_with("MacroCall macro call"), "{found:?}");
}

#[test]
fn local_names_hide_items() {
    for code in [
        "let helper = 1; let a = helper;",
        "let f = |helper: u8| helper;",
        "for helper in 0..1 { let a = helper; }",
        "if let Some(helper) = given { let a = helper; }",
        "match given { Some(helper) => helper, None => 0 };",
        "let (helper, b) = given; let a = helper;",
    ] {
        let found = below_items(&format!("fn go(given: u8) {{ {code} }}"));
        let own: Vec<_> = found
            .iter()
            .filter(|line| line.starts_with("helper"))
            .collect();
        assert!(own.is_empty(), "{code}: {own:?}");
    }
    let found = below_items("fn go(helper: fn()) { let a = helper; }");
    assert_eq!(found, Vec::<String>::new());
}

// What such a call runs is not known, and without a record it would look as if there were no call.
#[test]
fn a_call_of_a_value_is_a_gap() {
    for (code, wanted) in [
        ("run();", vec!["run Call a value"]),
        ("let helper = || 1; helper();", vec!["helper Call a value"]),
        ("(desk.run)();", vec!["run Call a value"]),
        ("(desk.0)();", vec!["( Call a value"]),
        (
            "helper()();",
            vec!["helper Call Function@1", "( Call a value"],
        ),
    ] {
        let found = below_items(&format!("fn go(run: fn(), desk: Desk) {{ {code} }}"));
        assert_eq!(found, wanted, "{code}");
    }
}

// `outside_name` has such paths in full, too.
#[test]
fn names_of_other_packages_have_their_full_path() {
    let code = "\
use std::process::{self, Command};
fn go() { Command::new(1); process::exit(1); std::fs::write(1, 2); drop(1); let a = String::from; }
";
    let output = parse_in("2021", code);
    let mut paths = Vec::new();
    for gap in reports(&output).iter().flat_map(|report| &report.gaps) {
        let BodyCause::Outside(all) = &gap.cause else {
            panic!("{gap:?}")
        };
        assert_eq!(all.len(), 1);
        paths.push(format!("{} {}", gap.kind.as_str(), all[0].join("::")));
    }
    let wanted = [
        "Call std::process::Command::new",
        "Call std::process::exit",
        "Call std::fs::write",
        "Call std::prelude::v1::drop",
        "Value std::prelude::v1::String::from",
    ];
    assert_eq!(paths, wanted);
}

#[test]
fn a_local_name_holds_only_from_its_place_to_the_end_of_the_block() {
    let found = below_items("fn go() { helper(); let helper = helper; { let helper = 1; } }");
    let wanted = ["helper Call Function@1", "helper Value Function@1"];
    assert_eq!(found, wanted);
    let found = below_items("fn go() { { let helper = 1; } helper(); }");
    assert_eq!(found, ["helper Call Function@1"]);
}

// As in rustc: a pattern compares with a constant or a unit struct of this name, and otherwise makes a local name.
#[test]
fn a_pattern_can_be_a_constant() {
    let found = below_items("fn go(a: u8) { match a { TOP => {} _ => {} } }");
    assert_eq!(found, ["TOP Pattern Const@2"]);
    let found = below_items("fn go(a: u8) { match a { OTHER => { let b = OTHER; } } }");
    assert_eq!(found, Vec::<String>::new());
}

#[test]
fn items_and_imports_in_code_come_first() {
    let found = below_items("fn go() { helper(); fn helper() {} }");
    assert_eq!(found, ["helper Call in the body"]);
    let found = below_items("fn go() { use inner::deep as helper; helper(); }");
    assert_eq!(found, ["helper Call Function@18"]);
    let found = below_items("fn go() { deep(); use inner::*; }");
    assert_eq!(found, ["deep Call Function@18"]);
}

#[test]
fn self_leads_to_the_items_of_the_impl() {
    let text = "\
pub struct Lamp(u8);
impl Lamp {
pub fn new() -> Self { Self(1) }
pub fn again() -> Self { Self::new() }
}
pub trait Shape {
fn area() -> u8;
fn twice() -> u8 { Self::area() }
}
impl Shape for Lamp {
fn area() -> u8 { Self::new(); Self::twice(); 1 }
fn twice() -> u8 { Self::area() }
}
";
    let wanted = [
        "Self Call Struct@1",
        "Self::new Call Method@3",
        "Self::area Call Method@7",
        "Self::new Call Method@3",
        "Self::twice Call Method@12",
        "Self::area Call Method@11",
    ];
    assert_eq!(uses(text), wanted);
    // An older version of `syn` reads this edition
    assert_eq!(uses_in("2015", text), wanted);
}

// rustc decides between the two by the type, which is not known here.
#[test]
fn impls_for_different_arguments_are_not_guessed() {
    let text = "\
pub struct Lamp<T>(T);
impl Lamp<u8> {
pub fn new() {}
}
impl Lamp<u16> {
pub fn new() {}
}
fn go() { Lamp::new(); }
";
    assert_eq!(uses(text), ["Lamp::new Call several"]);
}

#[test]
fn consts_and_statics_have_code_too() {
    let text = "\
const fn helper() -> u8 { 1 }
const ONE: u8 = helper();
static TWO: u8 = { const INNER: u8 = ONE; INNER };
";
    let wanted = [
        "helper Call Function@1",
        "ONE Value Const@2",
        "INNER Value Const@3",
    ];
    assert_eq!(uses(text), wanted);
}

// An item further up can grow without any change to the rows of this one.
#[test]
fn places_count_from_the_item() {
    let place = |text: &str| {
        let output = parse_in("2021", text);
        let reports = reports(&output);
        reports
            .iter()
            .flat_map(|report| &report.links)
            .map(|link| link.place)
            .collect::<Vec<_>>()
    };
    let text = "fn helper() {}\nfn go() { helper(); }\n";
    assert_eq!(place(text), place(&format!("// a comment\n{text}")));
    assert_eq!(place(text).len(), 1);
}

#[test]
#[cfg(feature = "expand_macros")]
fn code_that_a_macro_made_is_read_too() {
    let text = "\
pub fn helper() {}
macro_rules! make {
($name:ident, $called:path) => { pub fn $name() { $crate::helper(); $called(); let helper = 1; helper; } };
}
pub mod inner {
pub fn deep() {}
make!(made, deep);
}
";
    let output = parse_in("2021", text);
    let graph = output.merged_graph.as_ref().expect("a graph");
    let id_of = |name: &str| {
        let mut functions = graph.functions().iter();
        functions
            .find(|node| node.name == name)
            .expect("a function")
            .id
    };
    let mut found = Vec::new();
    for report in reports(&output) {
        found.extend(report.links.iter().map(|link| (report.owner, link.target)));
    }
    let made = BodyOwnerId::from(id_of("made"));
    let wanted = ["helper", "deep"].map(|name| (made, BodyTargetId::Function(id_of(name))));
    assert_eq!(found, wanted);
}

#[test]
fn imported_variants_are_linked() {
    for import in [
        "use Mode::*;",
        "use Mode::{Off, On};",
        "use inner::again::*;",
    ] {
        let items = ITEMS.replace(
            "pub mod inner {",
            "pub mod inner { pub mod again { pub use crate::Mode::*; }",
        );
        let code = "fn go(a: Mode) { match a { Off => { let b = On(1); } On(c) => {} } }";
        let mut found = uses(&format!("{items}{import}\n{code}\n"));
        assert_eq!(found.remove(0), "Self Literal Struct@4");
        let wanted = [
            "Off Pattern Variant",
            "On Call Variant",
            "On Pattern Variant",
        ];
        assert_eq!(found, wanted, "{import}");
        let inside = format!(
            "fn go(a: Mode) {{ {import} match a {{ Off => {{ let b = On(1); }} On(c) => {{}} }} }}"
        );
        let mut found = uses(&format!("{items}{inside}\n"));
        assert_eq!(found.remove(0), "Self Literal Struct@4");
        assert_eq!(found, wanted, "in the code: {import}");
    }
}

/// Items with a macro call in a type are read later than others, and as a piece of their own.
#[test]
#[cfg(feature = "expand_macros")]
fn places_are_right_in_items_that_wait_for_a_type() {
    let text = "\
macro_rules! byte { () => { u8 }; }
pub fn helper() {}
pub struct Lamp;
impl Lamp { pub fn first(a: u8) { helper(); } pub fn second(a: byte!()) { helper(); helper(); } }
/// Docs.
pub fn go(a: byte!()) { helper(); Lamp::first(1); }
pub const ONE: Option<byte!()> = { helper(); None };
pub trait Shape { fn area(a: byte!()) { helper(); } }
";
    let helper = "helper Call Function@2";
    let wanted = [
        helper,
        helper,
        helper,
        helper,
        "Lamp::first Call Method@4",
        helper,
        "None Value outside",
        helper,
    ];
    assert_eq!(uses_in("2021", text), wanted);
    assert_eq!(uses_in("2015", text), wanted);
}

/// Its place is in the file, and its code was read from what the call made.
#[test]
#[cfg(feature = "expand_macros")]
fn places_are_right_in_items_that_a_macro_only_passes_on() {
    let text = "\
macro_rules! as_is { ($($item:item)*) => { $($item)* }; }
pub fn helper() {}
as_is! {
    pub fn first() {}
    /// Docs.
    pub  fn  go ( ) { // comment
        helper  ( ) ;   first();
        let a = [ helper , first ];
    }
}
";
    let wanted = [
        "helper Call Function@2",
        "first Call Function@4",
        "helper Value Function@2",
        "first Value Function@4",
    ];
    assert_eq!(uses_in("2021", text), wanted);
    assert_eq!(uses_in("2015", text), wanted);
}

/// The library and the program both have the module, and only the program has the items that it names.
#[test]
fn a_link_in_one_target_is_enough() {
    let dir = tempfile::tempdir().expect("temporary folder");
    let manifest = "[package]\nname = \"names\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    let files = [
        ("Cargo.toml", manifest),
        ("src/lib.rs", "mod shared;\npub fn both() {}\n"),
        (
            "src/main.rs",
            "mod shared;\nfn helper() {}\npub fn both() {}\nfn main() {}\n",
        ),
        (
            "src/shared.rs",
            "pub fn go() { crate::helper(); crate::both(); crate::none(); }\n",
        ),
    ];
    std::fs::create_dir(dir.path().join("src")).expect("folder");
    for (name, text) in files {
        std::fs::write(dir.path().join(name), text).expect("source file");
    }
    let output = try_run_phases_and_merge(dir.path()).expect("the package parses");
    assert_eq!(output.module_trees.len(), 2);
    let reports = reports(&output);
    let [report] = &reports
        .iter()
        .filter(|one| !one.links.is_empty())
        .collect::<Vec<_>>()[..]
    else {
        panic!("one body with links: {reports:?}");
    };
    let links: Vec<_> = report.links.iter().map(|link| link.place.start).collect();
    // `both` is another item in each of them
    assert_eq!(links, [14, 31, 31]);
    let gaps: Vec<_> = report.gaps.iter().map(|gap| gap.path).collect();
    assert_eq!(gaps, [["crate", "none"]]);
}
