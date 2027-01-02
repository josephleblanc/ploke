//! What the names in the code of functions, consts and statics lead to.

use std::collections::HashMap;
use std::path::Path;

use ploke_core::Answer;
use syn_parser::parser::bodies::{BodyOwnerId, BodyPlace, UseKind};

use syn_parser::parser::code::{Pat, Root};
use syn_parser::parser::nodes::{AnyNodeId, TypeDefNode};

use syn_parser::resolve::impls::{Arg, Const, impls_of_trees};
use syn_parser::resolve::type_resolution_v2::bodies::{
    BodyCause, BodyReport, BodyTargetId, CodeUse, How, Lead, LeadTo, resolve_types_and_bodies,
};
use syn_parser::{GraphAccess, ParserOutput, try_run_phases_and_merge};

pub(super) fn parse_in(edition: &str, text: &str) -> ParserOutput {
    parse_with(edition, text, pin("1.101.0"))
}

/// `add` puts more into the folder of the package.
/// The release that a project asks rustup for. Without a known one, no answer is whole.
pub(super) fn pin(release: &str) -> impl Fn(&Path) {
    let text = format!("[toolchain]\nchannel = \"{release}\"\n");
    move |folder: &Path| {
        std::fs::write(folder.join("rust-toolchain.toml"), &text).expect("file");
    }
}

pub(super) fn parse_with(edition: &str, text: &str, add: impl Fn(&Path)) -> ParserOutput {
    let dir = tempfile::tempdir().expect("temporary folder");
    let manifest = format!(
        "[package]\nname = \"names\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n[dependencies]\nderive_more = \"1\"\nserde = \"1\"\n"
    );
    std::fs::create_dir(dir.path().join("src")).expect("folder");
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
    std::fs::write(dir.path().join("src/lib.rs"), text).expect("source file");
    add(dir.path());
    try_run_phases_and_merge(dir.path()).expect("the package parses")
}

pub(super) fn reports(output: &ParserOutput) -> Vec<BodyReport<'_>> {
    let graph = output.merged_graph.as_ref().expect("a graph");
    let found = resolve_types_and_bodies(graph, &output.module_trees);
    found.expect("bodies").1.bodies
}

/// The byte at which each item starts.
pub(super) fn starts_of(output: &ParserOutput) -> HashMap<AnyNodeId, usize> {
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

fn parts<'u>(one: &'u CodeUse<'_>) -> (&'u [Lead], &'u [BodyCause]) {
    match &one.leads {
        Answer::All(found) => (found, &[]),
        Answer::AtLeast(more) => (&more.found, more.gaps()),
    }
}

/// Every use in code that `is_asked`, in order: its text, kind and what it leads to, items as their kind and line. `any` is
/// for the items of all impls of a trait, `or` for one of several, and `?` for why there can be more.
fn uses_of(edition: &str, text: &str, is_asked: impl Fn(UseKind) -> bool) -> Vec<String> {
    uses_of_parsed(&parse_in(edition, text), text, is_asked)
}

/// Whether it runs without being written. `body_unwritten.rs` asks about these.
pub(super) fn is_unwritten(one: &CodeUse<'_>) -> bool {
    matches!(one.kind, UseKind::Deref | UseKind::Drop)
}

/// Without what nobody wrote.
pub(super) fn uses_of_parsed(
    output: &ParserOutput,
    text: &str,
    is_asked: impl Fn(UseKind) -> bool,
) -> Vec<String> {
    let starts = starts_of(output);
    let mut all = Vec::new();
    for report in reports(output) {
        assert_ne!(report.code.root, Root::Unread);
        let start = starts[&AnyNodeId::from(report.owner)];
        let written = report.uses.iter().filter(|one| !is_unwritten(one));
        for one in written.filter(|one| is_asked(one.kind)) {
            let from = start + one.place.start as usize;
            let written = &text[from..start + one.place.end as usize];
            let kind = one.kind.as_str();
            let leads = leads_of(one, &starts, text);
            all.push((from, format!("{written} {kind} {leads}")));
        }
    }
    all.sort();
    all.into_iter().map(|(_, line)| line).collect()
}

/// `text` is that of the file, for the lines at which items start.
pub(super) fn leads_of(
    one: &CodeUse<'_>,
    starts: &HashMap<AnyNodeId, usize>,
    text: &str,
) -> String {
    let line = |start: &usize| text[..*start].matches('\n').count() + 1;
    let (found, gaps) = parts(one);
    let mut leads: Vec<String> = Vec::new();
    for lead in found {
        let to = match &lead.to {
            LeadTo::Item(id) => {
                let place = starts.get(&AnyNodeId::from(*id));
                let line = place.map(|start| format!("@{}", line(start)));
                format!("{}{}", id.kind_str(), line.unwrap_or_default())
            }
            LeadTo::Outside(path) => path.join("::"),
            LeadTo::InCode => "in the code".to_string(),
            LeadTo::Foreign(name) => format!("extern {name}"),
            LeadTo::Elsewhere(id) => panic!("there is no other member: {id:?}"),
        };
        leads.push(match lead.how {
            How::One => to,
            How::OneOf => format!("or {to}"),
            How::AnyImpl => format!("any {to}"),
            How::Quiet => format!("quiet {to}"),
        });
    }
    leads.extend(gaps.iter().map(|gap| format!("? {}", gap.label())));
    leads.join(", ")
}

fn uses_in(edition: &str, text: &str) -> Vec<String> {
    uses_of(edition, text, |kind| {
        !matches!(kind, UseKind::Operator | UseKind::Type | UseKind::Impl)
    })
}

pub(super) fn uses(text: &str) -> Vec<String> {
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
            "<Lamp as Shape>::area Call Method@15",
        ),
        ("Lamp::area();", "Lamp::area Call Method@15"),
        ("T::area();", "T::area Call any Method@12"),
        ("Shape::area();", "Shape::area Call any Method@12"),
    ] {
        let found = below_items(&format!("fn go<T: Shape>(lamp: Lamp) {{ {code} }}"));

        assert_eq!(found, [wanted], "{code}");
    }
}

#[test]

fn what_needs_types_is_a_gap_with_its_cause() {
    for (code, wanted) in [
        (
            "let f = |x| x.glow();",
            "glow MethodCall ? type from later code",
        ),
        ("<fn()>::area();", "<fn()>::area Call ? no such item"),
        ("missing();", "missing Call ? not found"),
        ("Lamp::missing();", "Lamp::missing Call ? no such item"),
    ] {
        let found = below_items(&format!("fn go<T: Shape>(lamp: Lamp) {{ {code} }}"));
        assert_eq!(found, [wanted], "{code}");
    }
    // Without a build and a pin, no macro of `std` is expanded.
    let text = format!("{ITEMS}fn go() {{ println!(\"{{}}\", helper()); }}\n");
    let is_asked = |kind| {
        !matches!(
            kind,
            UseKind::Operator | UseKind::Type | UseKind::Impl | UseKind::Literal
        )
    };
    let found = uses_of_parsed(&parse_with("2021", &text, |_| {}), &text, is_asked);
    assert_eq!(found.len(), 1);
    assert!(found[0].ends_with("MacroCall ? macro call"), "{found:?}");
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
        ("run();", vec!["run Call ? a value"]),
        (
            "let helper = || 1; helper();",
            vec!["helper Call ? a value"],
        ),
        ("(desk.run)();", vec!["run Call ? a value"]),
        ("(desk.0)();", vec!["( Call ? a value"]),
        (
            "helper()();",
            vec!["helper Call Function@1", "( Call ? a value"],
        ),
        // What the constant holds runs.
        ("TOP();", vec!["TOP Call Const@2, ? a value"]),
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
    let reports = reports(&output);
    let uses = reports.iter().flat_map(|report| &report.uses);
    for one in uses.filter(|one| !is_unwritten(one)) {
        let ([lead], []) = parts(one) else {
            panic!("{one:?}")
        };
        let LeadTo::Outside(path) = &lead.to else {
            panic!("{one:?}")
        };
        paths.push(format!("{} {}", one.kind.as_str(), path.join("::")));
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

/// From edition 2018 on, `::name` is a package and never a module of this one.
#[test]
fn a_path_that_starts_with_colons_leads_to_a_package() {
    let text = "\
pub fn helper() {}
extern crate self as own;
mod std { pub mod fs { pub fn write() {} } }
mod serde { pub fn to() {} }
mod absent { pub fn to() {} }
fn go() {
::std::fs::write();
::core::mem::drop(1);
::serde::to();
::renamed::to();
::own::helper();
::absent::to();
std::fs::write();
}";
    let rename = |folder: &Path| {
        let manifest = folder.join("Cargo.toml");
        let known = std::fs::read_to_string(&manifest).expect("manifest");
        let more = "renamed = { package = \"itoa\", version = \"1\" }\n";
        std::fs::write(manifest, known + more).expect("manifest");
    };
    for edition in ["2018", "2021", "2024"] {
        let output = parse_with(edition, text, rename);
        let wanted = [
            "::std::fs::write Call std::fs::write",
            "::core::mem::drop Call core::mem::drop",
            "::serde::to Call serde::to",
            "::renamed::to Call renamed::to",
            "::own::helper Call Function@1",
            "::absent::to Call absent::to",
            "std::fs::write Call Function@3",
        ];
        assert_eq!(uses_of_parsed(&output, text, |_| true), wanted, "{edition}");
    }
}

// As in rustc: what a glob import brings comes before the names of packages, but not after `::`. Nobody has read `itoa` here, so
// it can have a module `serde`.
#[test]
fn a_glob_import_can_bring_a_module_called_like_a_package() {
    let text = "\
use itoa::*;
fn go() {
serde::to();
::serde::to();
}";
    let more = |folder: &Path| {
        let manifest = folder.join("Cargo.toml");
        let known = std::fs::read_to_string(&manifest).expect("manifest");
        std::fs::write(manifest, known + "itoa = \"1\"\n").expect("manifest");
    };
    let output = parse_with("2021", text, more);
    let wanted = [
        "serde::to Call or itoa::serde::to, or serde::to",
        "::serde::to Call serde::to",
    ];
    assert_eq!(uses_of_parsed(&output, text, |_| true), wanted);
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
    assert_eq!(found, ["helper Call Function@20"]);
    // No module in code has a node, and what it has stays in the code.
    let found = below_items("fn go() { mod own { pub fn helper() {} } own::helper(); }");
    assert_eq!(found, ["own::helper Call in the code"]);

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
        "Self::area Call any Method@7",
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
    assert_eq!(uses(text), ["Lamp::new Call or Method@3, or Method@6"]);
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
            .flat_map(|report| &report.uses)
            .map(|one| one.place)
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
        for one in &report.uses {
            found.push((report.owner, parts(one).0.to_vec()));
        }
    }

    let made = BodyOwnerId::from(id_of("made"));
    let wanted = ["helper", "deep"].map(|name| {
        let to = LeadTo::Item(BodyTargetId::Function(id_of(name)));
        (made, vec![Lead { how: How::One, to }])
    });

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
        "None Value std::prelude::v1::None",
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

/// The library and the program both have the module, and only the program has all items that it names. The body is one in
/// each of them, so what is not known in the library stays.
#[test]
fn what_is_missing_in_one_target_stays() {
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
    let with_uses = reports.iter().filter(|one| !one.uses.is_empty());
    let counts = with_uses.map(|report| {
        let written = report.uses.iter().filter(|one| !is_unwritten(one));
        let counts = written.map(|one| {
            let (found, gaps) = parts(one);
            (one.path.join("::"), found.len(), gaps.len())
        });
        counts.collect::<Vec<_>>()
    });
    let mut counts: Vec<_> = counts.collect();
    counts.sort_by_key(|uses| uses[0].1);
    let count = |name: &str, found, gaps| (format!("crate::{name}"), found, gaps);
    let library = [
        count("helper", 0, 1),
        count("both", 1, 0),
        count("none", 0, 1),
    ];
    let program = [
        count("helper", 1, 0),
        count("both", 1, 0),
        count("none", 0, 1),
    ];
    let wanted = [library, program];
    assert_eq!(counts, wanted);
}

/// Bounds and arguments that nobody wrote do not hide what a type has. `G: Copy` says nothing of the `T` of `Gen::new()`.
#[test]
fn types_that_are_not_written_in_full() {
    let items = "\
pub struct Gen<T>(T);
impl<T: Copy + Shape> Gen<T> {
pub fn new() {}
}
pub trait Shape { type Out: Shape;
fn area() -> u8;
}
";
    for (code, wanted) in [
        ("Gen::new();", "Gen::new Call Method@3"),
        ("G::Out::area();", "G::Out::area Call any Method@6"),
        (
            "<G as Shape>::Out::area();",
            "<G as Shape>::Out::area Call any Method@6",
        ),
        ("<G::Out>::area();", "<G::Out>::area Call any Method@6"),
        (
            "<G::Out as Shape>::area();",
            "<G::Out as Shape>::area Call any Method@6",
        ),
        ("H::area();", "H::area Call ? no such item"),
    ] {
        let found = uses(&format!(
            "{items}pub fn go<G: Copy + Shape, H>() {{ {code} }}\n"
        ));
        assert_eq!(found, [wanted], "{code}");
    }
}

/// What an inner block may have does not hide what is around it, and the other way round.
#[test]
fn a_name_that_may_come_from_two_places_has_both() {
    for (code, wanted) in [
        (
            "{ use std::fs::*; helper(); }",
            "helper Call or std::fs::helper, or Function@1",
        ),
        (
            "fn helper() {} { use std::fs::*; helper(); }",
            "helper Call or std::fs::helper, or Function@20",
        ),
        (
            "let helper = 1; { use std::fs::*; helper(); }",
            "helper Call std::fs::helper, ? a value",
        ),
        (
            "make!(helper); helper();",
            "helper Call Function@1, ? macro in the body?",
        ),
        (
            "use std::fs::*; use crate::inner::deep; deep();",
            "deep Call Function@18",
        ),
    ] {
        let mut found = below_items(&format!("fn go() {{ {code} }}"));
        found.retain(|one| !one.contains("MacroCall"));
        assert_eq!(found, [wanted], "{code}");
    }
}

/// An impl in the code says what `Self` is, and the names around an item do not hold in it.
#[test]
fn items_in_code_have_their_own_names() {
    let code = "\
struct Desk; trait Low { fn low(); }
impl Desk { fn new() { Self::two(); Desk::new(); Self::three(); } fn two() {} }
impl Low for Desk { fn low() {} }
impl Low for Lamp { fn low() { Self::new(); Self::low(); } }
let helper = 1;
fn own<T>() { helper(); T::area(); }";
    let found = below_items(&format!("fn go<T: Shape>() {{ {code} }}"));
    let wanted = [
        "Self::two Call Method@21",
        "Desk::new Call Method@21",
        "Self::three Call ? no such item",
        "Self::new Call Method@8",
        "Self::low Call Method@23",
        "helper Call Function@1",
        "T::area Call ? no such item",
    ];
    assert_eq!(found, wanted);
    let code = code.replace("let helper = 1;", "");
    let found = below_items(&format!(
        "fn go<T: Shape>() {{ mod own {{ use crate::*; {code} }} }}"
    ));
    let wanted = [
        "Self::two Call in the code",
        "Desk::new Call in the code",
        "Self::three Call ? in the body",
        "Self::new Call Method@8",
        "Self::low Call in the code",
        "helper Call Function@1",
        "T::area Call ? needs types",
    ];
    assert_eq!(found, wanted);
}

/// Types and operators are uses as well. `a + b` runs an impl of a trait of `std`, if the types are not built in.
#[test]
fn types_and_operators_are_uses() {
    let text = format!("{ITEMS}fn go() {{ let a: Lamp = b + *c; let d: Vec<Mode> = 1 as Out; }}\n");
    let is_asked = |kind| matches!(kind, UseKind::Operator | UseKind::Type);
    let found = uses_of("2021", &text, is_asked);
    let wanted = [
        "Lamp Type Struct@4",
        "+ Operator ? not found",
        "* Operator ? not found",
        "Vec<Mode> Type std::prelude::v1::Vec",
        "Mode Type Enum",
        "Out Type ? not found",
    ];
    assert_eq!(found, wanted);
}

/// It runs wherever the type or trait is used, and nothing there names this function.
#[test]
fn an_impl_in_code_names_what_it_is_for() {
    let code = "\
macro_rules! same { ($($item:item)*) => { $($item)* } }
fn go() { same! {
    impl Drop for Lamp { fn drop(&mut self) { helper() } }
    impl Shape for &[Mode] { fn area() -> u8 { 1 } }
    struct Own; impl Unit { fn own(_: Own) {} }
} }
";
    let found = uses_of("2021", &format!("{ITEMS}{code}"), |kind| {
        kind == UseKind::Impl
    });
    let wanted = [
        "Drop Impl std::prelude::v1::Drop",
        "Lamp Impl Struct@4",
        "Shape Impl Trait",
        "Mode Impl Enum",
        "Unit Impl Struct@5",
    ];
    assert_eq!(found, wanted);
}

/// The tree has none of the code that a derive makes here, and nothing else says so. `Copy` and `Eq` make none.
#[test]
fn a_derive_in_code_says_who_made_what_is_missing() {
    let code = "\
use derive_more::Debug;
macro_rules! same { ($item:item) => { $item } }
fn go() {
    same! { #[derive(Clone, Copy, serde::Serialize, Debug, Parser, std::hash::Hash)] struct One; }
    { use std::fmt::Debug; same! { #[::core::prelude::v1::derive(Debug, core::cmp::PartialEq, Eq)] enum Two {} } }
}
";
    let found = uses_of("2021", &format!("{ITEMS}{code}"), |kind| {
        kind == UseKind::MacroCall
    });
    let wanted = [
        "Clone MacroCall ? derived",
        "serde::Serialize MacroCall ? macro call",
        "Debug MacroCall ? macro call",
        "Parser MacroCall ? macro call",
        "std::hash::Hash MacroCall ? derived",
        "Debug MacroCall ? derived",
        "core::cmp::PartialEq MacroCall ? derived",
    ];
    assert_eq!(found, wanted);
}

/// Modules and built-in types share some names. A path leads through the module if that has the next name, and else into the
/// type. rustc's MIR gives the same functions and consts.
#[test]
fn a_module_with_the_name_of_a_built_in_type() {
    let shape = "pub trait Shape { fn area(); } impl Shape for str { fn area() {} } impl Shape for f32 { fn area() {} } impl Shape for u8 { fn area() {} }\n";
    let calls = "str::from_utf8(b); let a = f32::consts::PI; let a = f32::MAX; f32::is_nan(1.0); f32::area(); <str as Shape>::area(); <f32 as Shape>::area();";
    let of_modules = [
        "str::from_utf8 Call std::str::from_utf8",
        "f32::consts::PI Value std::f32::consts::PI",
        "f32::MAX Value std::f32::MAX",
        "f32::is_nan Call std::primitive::f32::is_nan",
        "f32::area Call Method@1, ? doubt",
        "<str as Shape>::area Call Method@1",
        "<f32 as Shape>::area Call Method@1",
    ];
    let lib = "mod lib { pub use std::str; pub use std::f32; }";
    for text in [
        format!("use std::str; use std::f32; fn go(b: &[u8]) {{ {calls} }}"),
        format!("fn go(b: &[u8]) {{ use std::str; use std::f32; {calls} }}"),
        format!("use std::{{f32, str}}; fn go(b: &[u8]) {{ {{ {calls} }} }}"),
        format!("use crate::lib::*; {lib} fn go(b: &[u8]) {{ {calls} }}"),
        format!("use crate::lib::{{str, f32}}; {lib} fn go(b: &[u8]) {{ {calls} }}"),
        format!("{lib} fn go(b: &[u8]) {{ use crate::lib::{{str, f32}}; {calls} }}"),
        format!("{lib} fn go(b: &[u8]) {{ use crate::lib::*; {calls} }}"),
    ] {
        assert_eq!(uses(&format!("{shape}{text}")), of_modules, "{text}");
    }

    let calls = "u8::mine(); let a = u8::MAX; u8::area(); <u8 as Shape>::area();";
    let of_type = [
        "u8::MAX Value std::primitive::u8::MAX",
        "u8::area Call Method@1, ? doubt",
        "<u8 as Shape>::area Call Method@1",
    ];
    let own = "mod u8 { pub fn mine() {} }";
    for text in [
        format!("\n\n{own} fn go() {{ {calls} }}"),
        format!("use inner::*; mod inner {{\n\npub {own} }} fn go() {{ {calls} }}"),
        format!("fn go() {{ use inner::u8; {calls} }} mod inner {{\n\npub {own} }}"),
    ] {
        let found = uses(&format!("{shape}{text}"));
        assert_eq!(found[0], "u8::mine Call Function@4", "{text}");
        assert_eq!(found[1..], of_type, "{text}");
    }
    let found = uses(&format!("{shape}fn go() {{ {own} {calls} }}"));
    // Open: a module in a function does not say which names it surely does not have.
    let open = [
        "u8::mine Call in the code",
        "u8::MAX Value ? in the body",
        "u8::area Call ? in the body",
        "<u8 as Shape>::area Call Method@1",
    ];
    assert_eq!(found, open);

    // Open: another package is not read, so the import can be for a macro, a module or a type.
    let text = "use serde::str; fn go(b: &[u8]) { let a: &str = b; str::from_utf8(b); }";
    let found = uses_of("2021", text, |_| true);
    let either = [
        "str Type or serde::str, or std::primitive::str",
        "str::from_utf8 Call or serde::str::from_utf8, or std::primitive::str::from_utf8",
    ];
    assert_eq!(found, either);

    // The same if `*` can bring it in. Which one it is is known when the packages are linked.
    let calls = "str::from_utf8(&[]); let a = usize::MAX; let b: u8 = 1;";
    let of_globs = [
        "str::from_utf8 Call or serde::str::from_utf8, or std::primitive::str::from_utf8, or serde::*::from_utf8",
        "usize::MAX Value or serde::usize::MAX, or std::primitive::usize::MAX, or serde::*::MAX",
        "u8 Type or serde::u8, or std::primitive::u8",
    ];
    for text in [
        format!("use serde::*; fn go(b: &[u8]) {{ {calls} }}"),
        format!("fn go(b: &[u8]) {{ use serde::*; {calls} }}"),
        format!("use inner::*; mod inner {{ pub use serde::*; }} fn go(b: &[u8]) {{ {calls} }}"),
    ] {
        assert_eq!(uses_of("2021", &text, |_| true), of_globs, "{text}");
    }
    let calls = "str::from_utf8(&[]); let a = usize::MAX; f32::is_nan(1.0); let b: u8 = 1;";
    let of_std = [
        "str::from_utf8 Call std::str::from_utf8",
        "usize::MAX Value std::usize::MAX",
        "f32::is_nan Call std::primitive::f32::is_nan",
    ];
    for text in [
        format!("use std::*; fn go(b: &[u8]) {{ {calls} }}"),
        format!("fn go(b: &[u8]) {{ use std::*; {calls} }}"),
    ] {
        assert_eq!(uses_of("2021", &text, |_| true), of_std, "{text}");
    }

    // Open: what a macro call that is not expanded makes in the module could be `MAX`.
    let text =
        "use inner::*; mod inner { pub mod u8 { other::make!(); } } fn go() { let a = u8::MAX; }";
    assert_eq!(uses(text), ["u8::MAX Value ? macro?"]);

    let found = uses("fn go(b: &[u8]) { str::from_utf8(b); let a = f32::MAX; }");
    let of_types = [
        "str::from_utf8 Call std::primitive::str::from_utf8",
        "f32::MAX Value std::primitive::f32::MAX",
    ];
    assert_eq!(found, of_types);
}

/// `super` in a module that stands in a function is the module of the function: blocks do not count.
#[test]
fn super_in_a_module_in_code() {
    let code = "\
fn go() {
    mod one {
        use super::*;
        pub fn f() { helper(); super::helper(); self::g(); super::inner::deep() }
        pub fn g() {}
        pub mod two { pub fn f() { super::g(); super::super::helper(); super::super::missing() } }
    }
    one::two::f();
    one::helper()
}
";
    let calls = |found: Vec<String>| -> Vec<String> {
        let calls = found.into_iter().filter(|one| one.contains(" Call "));
        calls.collect()
    };
    let wanted = [
        "helper Call Function@1",
        "super::helper Call Function@1",
        "self::g Call in the code",
        "super::inner::deep Call Function@18",
        "super::g Call in the code",
        "super::super::helper Call Function@1",
        "super::super::missing Call ? not found",
        "one::two::f Call in the code",
        "one::helper Call Function@1",
    ];
    assert_eq!(calls(below_items(code)), wanted);
    // In a module of the file, `super` is not the one around that
    let text = format!("fn helper() {{}}\nmod below {{\n{ITEMS}{code}}}\n");
    let below = wanted.map(|one| one.replace("@18", "@20").replace("@1", "@3"));
    assert_eq!(calls(uses(&text)), below);
}

/// `Clone` is no type, so nothing of the package that is called `clone` is in question.
#[test]
fn a_path_through_a_trait_of_std_can_mean_each_impl() {
    let text = "\
use std::fmt::Display as Shown;
pub struct Lamp;
impl Lamp { fn clone(&self) {} fn default() {} }
impl Clone for Lamp { fn clone(&self) -> Self { Lamp } }
fn go(lamp: &Lamp) { Clone::clone(lamp); <Lamp as Clone>::clone(lamp); core::default::Default::default() }
fn made() -> String { String::from(\"\"); From::from(\"\") }
fn show(f: &mut std::fmt::Formatter) { Shown::fmt(&1, f); std::iter::Iterator::next(&mut (0..1)); }";
    let wanted = [
        "Lamp Value Struct@2",
        "Clone::clone Call any std::clone::Clone::clone",
        "<Lamp as Clone>::clone Call Method@4",
        "core::default::Default::default Call any std::default::Default::default",
        "String::from Call std::prelude::v1::String::from",
        "From::from Call any std::convert::From::from",
        "Shown::fmt Call any std::fmt::Display::fmt",
        "std::iter::Iterator::next Call any std::iter::Iterator::next",
    ];
    assert_eq!(uses_in("2021", text), wanted);
}

/// Nothing in a block can have the name `self`, so neither `use serde::*` nor a macro call makes it doubtful.
#[test]
fn self_is_never_an_item_of_the_block() {
    let code = "impl Lamp { fn lit(&self) -> bool { use serde::*; made!(self); self.on } }";
    let found = uses(&format!("{ITEMS}{code}\n"));
    assert_eq!(found[1..], ["made!(self) MacroCall ? macro call"]);
}

/// Each local name leads to the pattern that makes it, also where another one or a macro has the same name.
#[test]
fn a_local_name_has_its_pattern() {
    let code = "\
fn go(a: u8) {
    let b = a;
    { let a = b; a; Lamp { on: a } };
    macro_rules! m { ($x:expr) => { let a = 1; $x } } m!(a);
    match b { Mode::On(c) if c > b => c, Mode::Off => TOP, _ => { fn a() {} a } };
    let run = |a| a; run(1)
}
";
    let text = format!("{ITEMS}{code}");
    let output = parse_in("2021", &text);
    let start = text.find("fn go").expect("the function");
    let reports = reports(&output);
    let go = reports.iter().find(|one| one.uses.len() > 3);
    let go = go.expect("the report of `go`");
    let at = |place: BodyPlace| {
        let before = &text[start..start + place.start as usize];
        let line = before.matches('\n').count();
        (
            line,
            place.start as usize - before.rfind('\n').map_or(0, |at| at + 1),
        )
    };
    let made = go.code.pats.iter().filter_map(|(id, pat)| match pat {
        Pat::Bind { local, .. } => Some((*local, at(go.code.place_of(id)))),
        _ => None,
    });
    let made: HashMap<_, _> = made.collect();
    let mut found: Vec<_> = go
        .locals
        .iter()
        .map(|(path, local)| {
            let name = go.code[*local].name;
            (at(go.code.place_of(*path)), go.code.text(name), made[local])
        })
        .collect();
    found.sort();
    // The `a` after `fn a() {}` is that function.
    let wanted = [
        ((1, 12), "a", (0, 6)),
        ((2, 14), "b", (1, 8)),
        ((2, 17), "a", (2, 10)),
        ((2, 31), "a", (2, 10)),
        ((3, 57), "a", (0, 6)),
        ((4, 10), "b", (1, 8)),
        ((4, 29), "c", (4, 23)),
        ((4, 33), "b", (1, 8)),
        ((4, 38), "c", (4, 23)),
        ((5, 18), "a", (5, 15)),
        ((5, 21), "run", (5, 8)),
    ];
    assert_eq!(found, wanted);
}

const RUNS: &str = "\
pub trait Run {
fn run(&self) {}
fn with<U>(&self, _: U) {}
}
pub struct Shell;
impl Run for Shell {
fn run(&self) {}
fn with<U>(&self, _: U) {}
}
pub struct Pipe;
impl Run for Pipe {}
pub trait Give<T> { fn give(&self, _: T) {} }
impl Give<u8> for Pipe {}
impl Give<u16> for Pipe { fn give(&self, _: u16) {} }
pub struct Wrap<T>(pub T);
impl Run for Wrap<u8> { fn run(&self) {} }
impl Run for Wrap<u16> { fn run(&self) {} }
pub fn keep<S, T>(_: S, _: fn(&S) -> T) {}
pub fn each<S>(_: &[S], _: impl Fn(&S)) {}
pub fn of_dyn(_: fn(&(dyn Run + 'static))) {}
pub fn print<T, const N: usize>(_: T, _: impl Copy) {}
pub fn open<T>() -> T { loop {} }
";

/// The arguments of `x.give(y)` can say which impl it is, and they are looked at after the method is found.
#[test]
fn the_arguments_of_a_method_say_which_impl_has_it() {
    for (code, wanted) in [
        ("Pipe.give(1u16);", "Method@14"),
        // The default in the trait.
        ("Pipe.give(1u8);", "Method@12"),
        ("(&&Pipe).give(1u16);", "Method@14"),
        ("let x = open(); Pipe.give(x); let y: u16 = x;", "Method@14"),
        // Nothing says which one, or ploke does not know it.
        ("Pipe.give(missing());", "any Method@12"),
        ("t.give(1u8);", "any Method@12"),
    ] {
        let text = format!("{RUNS}fn go<T: Give<u8>>(t: T) {{ {code} }}\n");
        let found = uses_of("2021", &text, |kind| kind == UseKind::MethodCall);
        assert_eq!(found, [format!("give MethodCall {wanted}")], "{code}");
    }
}

/// What the types around it say of a function of a trait. `Run::run` for a `Shell` is the one of `Shell`, and not the default.
#[test]
fn a_function_of_a_trait_as_a_value_is_that_of_its_type() {
    let any = "any Method@2";
    for (code, name, wanted) in [
        ("keep(Shell, Run::run);", "Run::run", "Method@7"),
        ("each(&[Shell], Run::run);", "Run::run", "Method@7"),
        (
            "let f = Run::with::<u8>; f(&Shell, 1);",
            "Run::with::<u8>",
            "Method@8",
        ),
        ("let f = Run::run; f(&Shell);", "Run::run", "Method@7"),
        // It has no function of its own, so this is the default for sure.
        ("keep(Pipe, Run::run);", "Run::run", "Method@2"),
        (
            "let f = Give::give; f(&Pipe, 1u16);",
            "Give::give",
            "Method@14",
        ),
        (
            "let f = Give::give; f(&Pipe, 1u8);",
            "Give::give",
            "Method@12",
        ),
        ("keep(Wrap(1u16), Run::run);", "Run::run", "Method@17"),
        // Nothing says which one, or ploke does not know it.
        ("keep(t, Run::run);", "Run::run", any),
        ("keep(t, T::run);", "T::run", any),
        ("keep(missing(), Run::run);", "Run::run", any),
        ("keep(Wrap(missing()), Run::run);", "Run::run", any),
        (
            "let f = Give::give; f(&Pipe, missing());",
            "Give::give",
            "any Method@12",
        ),
        ("of_dyn(Run::run);", "Run::run", any),
    ] {
        let text = format!("{RUNS}fn go<T: Run>(t: T) {{ {code} }}\n");
        let found = uses_of("2021", &text, |kind| kind == UseKind::Value);
        let found: Vec<_> = found.iter().filter(|line| line.contains("::")).collect();
        assert_eq!(found, [&format!("{name} Value {wanted}")], "{code}");
    }
}

/// The same for a call, whose arguments and result say the type. Each answer that is not open is what the real compiler ran.
#[test]
fn a_call_by_the_path_of_a_trait_is_that_of_its_type() {
    let more = "\
pub trait Make: Sized { fn make() -> Self; fn give<T>(_: T) -> Self; const TOP: Self; const ALL: [Self; 2]; fn or() -> Self { loop {} } }
impl Make for Shell { fn make() -> Self { Shell } fn give<T>(_: T) -> Self { Shell } const TOP: Self = Shell; const ALL: [Self; 2] = [Shell, Shell]; }
impl Make for Pipe { fn make() -> Self { Pipe } fn give<T>(_: T) -> Self { Pipe } const TOP: Self = Pipe; const ALL: [Self; 2] = [Pipe, Pipe]; }
impl<T: Make> Make for Vec<T> { fn make() -> Self { loop {} } fn give<U>(_: U) -> Self { loop {} } const TOP: Self = Vec::new(); const ALL: [Self; 2] = [Vec::new(), Vec::new()]; }
pub struct Holds { shell: Shell, wrap: Wrap<u8> }
impl std::ops::Deref for Wrap<u8> { type Target = Shell; fn deref(&self) -> &Shell { &Shell } }
pub fn take(_: Shell) {}
pub trait Glow { fn glow(&self); }
impl Glow for Shell { fn glow(&self) {} }
";
    let mut wrong = Vec::new();
    for (code, name, wanted) in [
        // `Self` comes from what stands for `self`: a place, a field, a reference of either kind.
        ("Run::run(&Shell);", "Run::run", "Method@7"),
        ("Run::run(&holds.shell);", "Run::run", "Method@7"),
        (
            "let mut s = Shell; Run::run(&mut s);",
            "Run::run",
            "Method@7",
        ),
        // No `*` is added to make a type fit: `Wrap` has the trait itself, and a `*` that is written counts.
        ("Run::run(&holds.wrap);", "Run::run", "Method@16"),
        ("Run::run(&*holds.wrap);", "Run::run", "Method@7"),
        ("Run::with(&Shell, 1);", "Run::with", "Method@8"),
        ("Run::run(&Pipe);", "Run::run", "Method@2"),
        // ... or from what is expected: a `let`, a field, a parameter, what the function gives, the type around.
        ("let _: Shell = Make::make();", "Make::make", "Method@24"),
        (
            "Holds { shell: Make::make(), ..holds };",
            "Make::make",
            "Method@24",
        ),
        ("take(Make::make());", "Make::make", "Method@24"),
        ("let _: Pipe = Make::give(1);", "Make::give", "Method@25"),
        (
            "let _: Vec<Shell> = Make::make();",
            "Make::make",
            "Method@26",
        ),
        ("let _: Shell = Make::or();", "Make::or", "Method@23"),
        // ... or from later code.
        ("let s = Make::make(); take(s);", "Make::make", "Method@24"),
        (
            "let (mut s, p) = (Make::make(), Pipe); s = p;",
            "Make::make",
            "Method@25",
        ),
        // The arguments of the trait choose the impl too, whether they are written or not.
        ("Give::give(&Pipe, 1u16);", "Give::give", "Method@14"),
        ("Give::give(&Pipe, 1u8);", "Give::give", "Method@12"),
        (
            "Give::<u16>::give(&Pipe, 1);",
            "Give::<u16>::give",
            "Method@14",
        ),
        (
            "Give::<_>::give(&Pipe, 1u16);",
            "Give::<_>::give",
            "Method@14",
        ),
        (
            "keep(Pipe, |p| Give::give(p, 1u16));",
            "Give::give",
            "Method@14",
        ),
        // A const has its type from what is expected.
        ("let _: Shell = Make::TOP;", "Make::TOP", "AssocConst@24"),
        (
            "let _: [Pipe; 2] = Make::ALL;",
            "Make::ALL",
            "AssocConst@25",
        ),
        // What the caller chose, or what the type does not say.
        ("Run::run(&t);", "Run::run", "any Method@2"),
        ("let _: T = Make::make();", "Make::make", "any Method@23"),
        ("let _: T = Make::TOP;", "Make::TOP", "any AssocConst@23"),
        (
            "let d: &dyn Glow = &Shell; Glow::glow(d);",
            "Glow::glow",
            "any Method@30",
        ),
        // Of a type or argument that ploke does not know it says nothing.
        ("Run::run(&missing());", "Run::run", "any Method@2"),
        ("Run::run(&Wrap(missing()));", "Run::run", "any Method@2"),
        (
            "Give::give(&Pipe, missing());",
            "Give::give",
            "any Method@12",
        ),
        ("let _ = Make::make();", "Make::make", "any Method@23"),
    ] {
        let text = format!("{RUNS}{more}fn go<T: Run + Make>(t: T, holds: Holds) {{ {code} }}\n");
        let found = uses_of("2021", &text, |kind| {
            matches!(kind, UseKind::Call | UseKind::Value)
        });
        let found: Vec<_> = found
            .iter()
            .filter(|line| line.starts_with(&format!("{name} ")))
            .collect();
        let kind = match wanted.contains("Const") {
            true => "Value",
            false => "Call",
        };
        if found != [&format!("{name} {kind} {wanted}")] {
            wrong.push(format!("{code} {found:?}, not {wanted}"));
        }
    }
    assert_eq!(wrong, Vec::<String>::new());
}

/// An impl that a macro call can have made counts only where no known one fits: rustc refuses a second impl of a trait for the
/// same type (E0119), and with an impl in the place of `unknown!()` it ran that one in each case that is open here.
#[test]
fn a_call_that_is_not_read_makes_no_second_impl_of_a_trait() {
    let items = "\
pub trait Shine { fn glow(&self); }
pub struct Lamp;
impl Shine for Lamp { fn glow(&self) {} }
pub struct Cup;
pub struct Of<T>(T);
impl Shine for Of<u8> { fn glow(&self) {} }
pub struct Each<T>(T);
impl<T> Shine for Each<T> { fn glow(&self) {} }
fn other() { unknown!(); }
";
    for (of, wanted) in [
        ("Lamp", Some("Method@3")),
        ("Of(1u8)", Some("Method@6")),
        ("Each(Cup)", Some("Method@8")),
        ("Cup", None),
        ("Of(1u16)", None),
    ] {
        let text = format!("{items}fn go() {{ Shine::glow(&{of}); }}\n");
        let found = uses_of("2021", &text, |kind| kind == UseKind::Call);
        let wanted = wanted.unwrap_or("any Method@1");
        assert!(
            found.contains(&format!("Shine::glow Call {wanted}")),
            "{of}: {found:?}"
        );
    }
}

/// `print::<Lamp>` is another value than `print::<Cup>`. Each argument that is not known says so by itself.
#[test]
fn a_function_as_a_value_has_its_arguments() {
    for (code, wanted) in [
        ("open::<Shell>;", "Shell"),
        ("print::<Shell, 3>;", "Shell, 3, ? type from later code"),
        ("let f = print::<_, 3>; f(Pipe, 1u8);", "Pipe, 3, u8"),
        (
            "print::<Missing, 3>;",
            "? written type, 3, ? type from later code",
        ),
        // The type that has the trait, and then the argument of the trait or its own
        ("let f = Give::give; f(&Pipe, 1u16);", "Pipe, u16"),
        ("Shell::with::<u8>;", "Shell, u8"),
        ("go::<Shell>;", "Shell"),
    ] {
        let text = format!("{RUNS}fn go<T: Run>(t: T) {{ {code} }}\n");
        let output = parse_in("2021", &text);
        let graph = output.merged_graph.as_ref().expect("a graph");
        let impls = impls_of_trees(graph, &output.module_trees).expect("impls");
        let mut found = Vec::new();
        for report in reports(&output) {
            for (id, _) in report.code.exprs.iter() {
                let args = report.types.args(report.code, id).into_iter();
                let args = args.map(|arg| match arg {
                    Answer::All(Arg::Type(ty)) => impls[0].text(&ty),
                    Answer::All(Arg::Const(Const::Value(value))) => value.to_string(),
                    Answer::All(value) => format!("{value:?}"),
                    Answer::AtLeast(more) => format!("? {}", more.gaps()[0].label()),
                });
                let args = args.collect::<Vec<_>>().join(", ");
                found.extend((!args.is_empty()).then_some(args));
            }
        }
        // `f` is the same function.
        found.dedup();
        assert_eq!(found, [wanted], "{code}");
    }
}

/// An item that nobody has read comes before a package, the prelude and the built-in types, also if a macro makes it:
/// `resolve_ident_in_lexical_scope` in rustc_resolve/src/ident.rs. The programs `*_hidden_by_what_a_macro_makes` and
/// `own_script_prelude_function` in tests/rustc_reach run such an item.
#[test]
fn what_is_not_read_can_hide_a_name_from_outside() {
    let code = "drop(1u8); Some(1); Vec::<u8>::new(); core::mem::drop(1); u8::max(1, 2);";
    let names = [
        "drop Call",
        "Some Call",
        "Vec::<u8>::new Call",
        "core::mem::drop Call",
        "u8::max Call",
    ];
    let is_call = |kind| kind == UseKind::Call;
    for (around, is_open) in [
        ("", false),
        ("other::make!();", true),
        ("mod inner { other::make!(); } use inner::*;", true),
        (
            "mod inner { pub use crate::deep::*; } mod deep { other::make!(); } use inner::*;",
            true,
        ),
        // A module that the code does not read from.
        ("mod inner { other::make!(); }", false),
        // All of it is read.
        (
            "macro_rules! make { () => { struct More; } } make!();",
            false,
        ),
    ] {
        let text = format!("{around} fn go() {{ {code} }}");
        let found = uses_of("2021", &text, is_call);
        assert_eq!(found.len(), names.len(), "{found:?}");
        for (found, name) in found.iter().zip(names) {
            let wanted = format!("{name} ? macro?");
            assert_eq!(found == &wanted, is_open, "{around}: {found}");
        }
    }
    // An item or an import with the name is the one that is meant: a second one is refused (E0428, E0255).
    for (around, code, wanted) in [
        ("fn drop(_: u8) {}", "drop(1)", "drop Call Function@1"),
        ("use std::mem::drop;", "drop(1)", "drop Call std::mem::drop"),
        (
            "use std::mem;",
            "mem::drop(1)",
            "mem::drop Call std::mem::drop",
        ),
        (
            "",
            "::std::mem::drop(1)",
            "::std::mem::drop Call std::mem::drop",
        ),
    ] {
        let text = format!("other::make!(); {around} fn go() {{ {code} }}");
        assert_eq!(uses_of("2021", &text, is_call), [wanted], "{around}");
    }
}

/// With a build script that never ran: what each use says that is called `name`, as it is written.
fn uses_beside_a_script(text: &str, name: &str) -> Vec<String> {
    uses_in_edition("2021", text, name)
}

fn uses_in_edition(edition: &str, text: &str, name: &str) -> Vec<String> {
    let output = parse_with(edition, text, |folder| {
        pin("1.101.0")(folder);
        std::fs::write(folder.join("build.rs"), "fn main() {}").expect("file");
    });
    let all = uses_of_parsed(&output, text, |_| true);
    let start = format!("{name} ");
    all.into_iter()
        .filter(|one| one.starts_with(&start))
        .collect()
}

/// The name of the last call in `code`: `Cup::fill`, and `fill` of `cup.fill()`.
fn last_call(code: &str) -> &str {
    let before = code.rsplit_once('(').expect("a call").0;
    let is_end = |c: char| !(c.is_alphanumeric() || "_:<>".contains(c));
    let name = before.rsplit(is_end).next().expect("a part");
    match name.ends_with(">::fill") {
        true => "<Cup as Fill>::fill",
        false => name,
    }
}

/// Asserts that none of `cases`, the code around and the code of a function, has a certain answer for its last call.
#[track_caller]
fn all_are_open<'a>(cases: impl IntoIterator<Item = (String, &'a str)>) {
    let mut wrong = Vec::new();
    for (around, code) in cases {
        let text = format!("{around} fn go() {{ {code} }}");
        let found = uses_beside_a_script(&text, last_call(code));
        // `any`: the one of a trait or that of an impl
        let is_open = |one: &String| one.contains(" ? ") || one.contains(" any ");
        if found.is_empty() || !found.iter().all(is_open) {
            wrong.push((text, found));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// What is further out is only certain if nothing nearer can be there, and an item that only the build script could bring is
/// known by name. In the programs `own_script_*` of tests/rustc_reach/scripts.txt rustc runs the nearer one.
#[test]
fn a_name_that_an_item_behind_a_script_can_have_is_open() {
    let cases = [
        // Values
        ("#[cfg(loud)] fn drop(_: u8) {}", "drop(1)"),
        ("#[cfg(loud)] const Some: fn(u8) = make;", "Some(1)"),
        ("#[cfg(loud)] static Some: fn(u8) = make;", "Some(1)"),
        ("#[cfg(loud)] struct Some(u8);", "Some(1)"),
        ("#[cfg(loud)] extern \"C\" { fn drop(_: u8); }", "drop(1)"),
        // Types and modules
        ("#[cfg(loud)] struct String;", "String::new()"),
        ("#[cfg(loud)] enum String {}", "String::new()"),
        ("#[cfg(loud)] union String { a: u8 }", "String::new()"),
        ("#[cfg(loud)] type String = Loud;", "String::new()"),
        ("#[cfg(loud)] trait Default {}", "Default::default()"),
        ("#[cfg(loud)] mod Vec {}", "Vec::new()"),
        ("#[cfg(loud)] struct u8;", "u8::max_value()"),
        ("#[cfg(loud)] mod core {}", "core::mem::drop(1)"),
        (
            "#[cfg(loud)] extern crate self as core;",
            "core::mem::drop(1)",
        ),
        (
            "#[cfg(loud)] extern crate self as core;",
            "::core::mem::drop(1)",
        ),
        // Imports
        (
            "mod low { pub fn drop(_: u8) {} } #[cfg(loud)] use low::drop;",
            "drop(1)",
        ),
        (
            "mod low { pub fn on(_: u8) {} } #[cfg(loud)] use low::on as drop;",
            "drop(1)",
        ),
        (
            "mod low { pub fn drop(_: u8) {} } #[cfg(loud)] use low::{self, drop};",
            "drop(1)",
        ),
        (
            "mod low { pub fn drop(_: u8) {} } #[cfg(loud)] use low::*;",
            "drop(1)",
        ),
        // By a glob of this package, in the module and in code
        (
            "mod low { #[cfg(loud)] pub fn drop(_: u8) {} } use low::*;",
            "drop(1)",
        ),
        (
            "mod low { pub fn on() {} } use low::*; #[cfg(loud)] fn on() {}",
            "on()",
        ),
        (
            "mod low { #[cfg(loud)] pub fn drop(_: u8) {} }",
            "{ use low::*; drop(1) }",
        ),
        (
            "mod low { pub fn drop(_: u8) {} }",
            "{ #[cfg(loud)] use low::*; drop(1) }",
        ),
        // Variants, and what the other one of two with a name has
        (
            "enum Mode { #[cfg(loud)] Some(u8), Off } use Mode::*;",
            "Some(1)",
        ),
        (
            "enum Mode { #[cfg(loud)] Some(u8) } use Mode::*;",
            "Some(1)",
        ),
        (
            "enum Mode { #[cfg(loud)] Some(u8), Off }",
            "{ use Mode::*; Some(1) }",
        ),
        (
            "#[cfg(loud)] enum Mode { Some(u8) } #[cfg(not(loud))] enum Mode { Off } use Mode::*;",
            "Some(1)",
        ),
        (
            "#[cfg(loud)] mod low { pub fn drop(_: u8) {} } #[cfg(not(loud))] mod low {} use low::*;",
            "drop(1)",
        ),
        (
            "#[cfg(loud)] mod low { pub fn drop(_: u8) {} } #[cfg(not(loud))] mod low {}",
            "{ use low::*; drop(1) }",
        ),
        // By a `use` of this package
        (
            "mod low { #[cfg(loud)] pub fn drop(_: u8) {} } use low::drop;",
            "drop(1)",
        ),
        (
            "mod low { #[cfg(loud)] pub fn drop(_: u8) {} #[cfg(not(loud))] pub mod drop {} } use low::drop;",
            "drop(1)",
        ),
        // In the code itself
        ("fn on() {}", "{ #[cfg(loud)] fn on() {} on() }"),
        // Any name
        ("#[cfg(loud)] other::make!();", "drop(1)"),
        ("#[cfg(loud)] #[other::make] fn on() {}", "drop(1)"),
    ];
    all_are_open(cases.map(|(around, call)| (around.to_string(), call)));
}

/// `thread_local!` of `std` makes a const for each name in its brackets. In the programs `thread_local_*` of
/// tests/rustc_reach/fool.txt rustc takes it, and runs its first value.
#[test]
fn a_name_that_thread_local_makes_is_open() {
    let all = "mod all { pub struct Cup; pub static FOO: Cup = Cup; }";
    let made = "thread_local! { static ONE: u8 = 1; pub static FOO: u8 = 2 }";
    let code = "fn go() { FOO.with(|_| {}); }";
    for text in [
        format!("{all} use all::*; {made} {code}"),
        format!("{all} mod low {{ pub use crate::all::*; {made} }} use low::*; {code}"),
        format!("{all} use all::*; {made} use self::FOO as BAR; fn go() {{ BAR.with(|_| {{}}); }}"),
        format!("{all} use all::*; mod low {{ {made} }} use low::FOO; {code}"),
        format!("{all} use all::*; fn go() {{ {made} FOO.with(|_| {{}}); }}"),
        format!("{all} use all::*; thread_local! {{ static FOO: u8 }} {code}"),
    ] {
        let name = if text.contains("BAR.") { "BAR" } else { "FOO" };
        let found = uses_beside_a_script(&text, name);
        let is_open = |one: &String| one.contains(" ? ");
        assert!(
            !found.is_empty() && found.iter().all(is_open),
            "{text}: {found:?}"
        );
    }
    // It makes no other name, no type, and none that is seen elsewhere.
    for (text, name) in [
        (format!("{made} fn go() {{ drop(1); }}"), "drop"),
        (
            format!(
                "{all} use all::*; mod low {{ thread_local! {{ static FOO: u8 = 1; }} }} use low::*; {code}"
            ),
            "FOO",
        ),
        (
            "thread_local! { static String: u8 = 1; } fn go() { String::new(); }".to_string(),
            "String::new",
        ),
    ] {
        let found = uses_beside_a_script(&text, name);
        let is_known = |one: &String| !one.contains(" ? ") && !one.contains(" any ");
        assert!(
            !found.is_empty() && found.iter().all(is_known),
            "{text}: {found:?}"
        );
    }
}

/// What a derive on an item in code makes stands in the same block, and comes before what is further out. See
/// `own_function_hidden_in_code_by_what_a_derive_makes` of tests/rustc_reach/hidden.txt.
#[test]
fn a_name_that_a_derive_in_code_can_make_is_open() {
    for (code, is_open) in [
        ("#[derive(other::Make)] struct Z; open();", true),
        ("{ open(); } #[derive(other::Make)] struct Z;", true),
        ("#[derive(other::Make)] struct Z; || open();", true),
        ("#[derive(Debug)] struct Z; open();", false),
        ("{ #[derive(other::Make)] struct Z; } open();", false),
        ("#[derive(other::Make)] struct Z; crate::open();", false),
    ] {
        let text = format!("fn open() {{}} fn go() {{ {code} }}");
        let name = match code.contains("crate::") {
            true => "crate::open",
            false => "open",
        };
        let found = uses_beside_a_script(&text, name);
        assert!(
            !found.is_empty() && found.iter().all(|one| one.contains(" ? ") == is_open),
            "{text}: {found:?}"
        );
    }
}

/// rustc refuses a `use` whose first name is made by a macro and also brought by a glob import (E0659). It says nothing for a name
/// further on, nor in edition 2015, and takes the nearer one. See the programs `use_*` of tests/rustc_reach/fool.txt.
#[test]
fn a_name_further_on_in_a_use_that_a_macro_can_make_is_open() {
    let all = "mod all { pub mod Foo { pub fn go(_: u8) {} } pub fn val(_: u8) {} } use all::*;";
    for hidden in [
        "other::make!();",
        "#[other::make] fn Foo();",
        "#[cfg(loud)] #[other::make] enum Foo { go(u8) }",
        "#[cfg(loud)] #[derive(other::Make)] enum Foo { go(u8) }",
        "#[cfg(loud)] other::make!();",
    ] {
        for (edition, rest) in [
            ("2021", "use self::Foo::go; fn on() { go(1); }"),
            ("2021", "mod low { use crate::Foo::go; fn on() { go(1); } }"),
            ("2021", "mod low { use super::Foo::go; fn on() { go(1); } }"),
            (
                "2021",
                "use self::Foo::{self as Bar, go}; fn on() { go(1); }",
            ),
            ("2021", "mod low { use crate::Foo::*; fn on() { go(1); } }"),
            ("2015", "use Foo::go; fn on() { go(1); }"),
        ] {
            let text = format!("{all} {hidden} {rest}");
            let found = uses_in_edition(edition, &text, "go");
            let is_open = |one: &String| one.contains(" ? ");
            assert!(
                !found.is_empty() && found.iter().all(is_open),
                "{edition} {text}: {found:?}"
            );
        }
    }
    // Another kind of name in the same `use`
    let text = format!(
        "{all} mod low {{ pub fn Foo() {{}} other::make!(); }} use low::Foo; fn on() {{ Foo(); Foo::go(1); }}"
    );
    let found = uses_beside_a_script(&text, "Foo::go");
    assert!(
        found.iter().all(|one| one.contains(" ? ")) && !found.is_empty(),
        "{found:?}"
    );
    let found = uses_beside_a_script(&text, "Foo");
    assert!(
        found.iter().all(|one| !one.contains(" ? ")) && !found.is_empty(),
        "{found:?}"
    );
}

/// A name that no nearer item can have stays certain.
#[test]
fn a_name_that_no_item_behind_a_script_can_have_stays() {
    let mut wrong = Vec::new();
    for (around, call, wanted) in [
        (
            "#[cfg(loud)] fn other(_: u8) {}",
            "drop(1)",
            "std::prelude::v1::drop",
        ),
        // A name of another kind
        (
            "#[cfg(loud)] mod drop {}",
            "drop(1)",
            "std::prelude::v1::drop",
        ),
        (
            "#[cfg(loud)] fn String() {}",
            "String::new()",
            "std::prelude::v1::String::new",
        ),
        // Nobody here sees it.
        (
            "mod low { #[cfg(loud)] fn drop(_: u8) {} } use low::*;",
            "drop(1)",
            "std::prelude::v1::drop",
        ),
        (
            "mod low { #[cfg(loud)] pub fn drop(_: u8) {} }",
            "drop(1)",
            "std::prelude::v1::drop",
        ),
        // The module has no such name.
        (
            "mod low { pub fn on() {} } #[cfg(loud)] use low::*;",
            "drop(1)",
            "std::prelude::v1::drop",
        ),
        // Nothing can be beside it (E0428).
        (
            "#[cfg(loud)] use low::*; mod low { pub fn on() {} } fn on() {}",
            "on()",
            "Function@1",
        ),
        // No build on this system has it.
        (
            "#[cfg(all(loud, windows))] fn drop(_: u8) {}",
            "drop(1)",
            "std::prelude::v1::drop",
        ),
        (
            "#[cfg(loud)] fn drop(_: u8) {}",
            "::std::mem::drop(1)",
            "std::mem::drop",
        ),
    ] {
        let text = format!("{around} fn go() {{ {call} }}");
        let found = uses_beside_a_script(&text, last_call(call));
        if !matches!(&found[..], [one] if one.ends_with(&format!("Call {wanted}"))) {
            wrong.push((text, found));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The same for the members of a type and a trait. As in rustc, those of the type come before those of a trait, and both before
/// what `Deref` leads to (`rustc_hir_typeck/src/method/probe.rs`); what an impl has comes before what its trait provides.
#[test]
fn a_member_that_one_behind_a_script_can_hide_is_open() {
    let fill = "trait Fill { const RUN: fn(); fn fill(&self); fn new() {} } impl Fill for Cup { const RUN: fn() = on; fn fill(&self) {} } fn on() {}";
    let jug = "struct Jug; impl Jug { fn fill(&self) {} } impl std::ops::Deref for Cup { type Target = Jug; fn deref(&self) -> &Jug { &Jug } }";
    let cases = [
        (format!("struct Cup; {fill} impl Cup {{ #[cfg(loud)] fn fill(&self) {{}} }}"), "Cup.fill()"),
        (format!("struct Cup; {fill} #[cfg(loud)] impl Cup {{ fn fill(&self) {{}} }}"), "Cup.fill()"),
        (format!("struct Cup; {fill} impl Cup {{ #[cfg(loud)] fn fill(&self) {{}} }}"), "Cup::fill(&Cup)"),
        (format!("struct Cup; {fill} impl Cup {{ #[cfg(loud)] fn new() {{}} }}"), "Cup::new()"),
        (format!("struct Cup; {fill} impl Cup {{ #[cfg(loud)] other::make!(); }}"), "Cup.fill()"),
        (format!("struct Cup; {fill} impl Cup {{ #[cfg(loud)] #[other::make] fn on(&self) {{}} }}"), "Cup.fill()"),
        (format!("struct Cup; {jug} impl Cup {{ #[cfg(loud)] fn fill(&self) {{}} }}"), "Cup.fill()"),
        (format!("struct Cup; {jug} trait Fill {{ fn fill(&self); }} #[cfg(loud)] impl Fill for Cup {{ fn fill(&self) {{}} }}"), "Cup.fill()"),
        ("struct Cup; trait Near: Sized { #[cfg(loud)] fn fill(self) {} } impl Near for Cup {} trait Far { fn fill(&self); } impl Far for Cup { fn fill(&self) {} }".to_string(), "Cup.fill()"),
        ("struct Cup; trait Fill { fn fill(&self) {} } impl Fill for Cup { #[cfg(loud)] fn fill(&self) {} }".to_string(), "Cup.fill()"),
        ("struct Cup; trait Fill { fn fill() {} } impl Fill for Cup { #[cfg(loud)] fn fill() {} }".to_string(), "<Cup as Fill>::fill()"),
        ("enum Cup { #[cfg(loud)] fill(u8), Off } impl Cup { fn fill(_: u8) {} }".to_string(), "Cup::fill(1)"),
    ];
    all_are_open(cases);
    // For rustc an impl in code counts in the whole crate.
    let own = "impl crate::Cup { pub fn fill(&self) {} }";
    let hidden = [
        format!("#[cfg_attr(not(loud), cfg(any()))] {own}"),
        format!("#[cfg_attr(not(loud), cfg_attr(all(), cfg(any())))] {own}"),
        format!("cfg_select! {{ loud => {{ {own} }} _ => {{}} }}"),
        format!("fn never() {{ #[cfg(loud)] {own} }}"),
        format!("fn never() {{ #[cfg(loud)] {{ {own} }} }}"),
        format!("fn never() {{ #[cfg(loud)] let one = {{ {own} 1 }}; }}"),
        format!("fn never() {{ #[cfg(loud)] other::make!(); }}"),
        format!("fn never() {{ match 1 {{ #[cfg(loud)] 1 => {{ {own} }} _ => {{}} }} }}"),
        format!("fn never() {{ cfg_select! {{ loud => {{ {own} }} _ => {{}} }} }}"),
        format!("fn never() {{ #[cfg_attr(not(loud), cfg(any()))] {own} }}"),
        format!("fn never() {{ mod m {{ #[cfg(loud)] {own} }} }}"),
        format!("fn never() {{ fn in_it() {{ #[cfg(loud)] {{ {own} }} }} }}"),
        format!("const NEVER: u8 = {{ #[cfg(loud)] {{ {own} }} 1 }};"),
        format!("static NEVER: u8 = {{ #[cfg(loud)] {{ {own} }} 1 }};"),
        format!("struct Jug; impl Jug {{ fn never() {{ #[cfg(loud)] {{ {own} }} }} }}"),
        format!("struct Jug; impl Jug {{ const NEVER: u8 = {{ #[cfg(loud)] {{ {own} }} 1 }}; }}"),
        format!("trait Never {{ fn never() {{ #[cfg(loud)] {{ {own} }} }} }}"),
        format!("trait Never {{ const NEVER: u8 = {{ #[cfg(loud)] {{ {own} }} 1 }}; }}"),
    ];
    let hidden = hidden.map(|hidden| (format!("struct Cup; {fill} {hidden}"), "Cup.fill()"));
    all_are_open(hidden);
    for (around, wanted) in [
        (
            "struct Cup; fn never() { #[cfg(loud)] { let one = 1; one + 1; } }",
            "Method@1",
        ),
        // Another name, and another type
        (
            "struct Cup; impl Cup { #[cfg(loud)] fn on(&self) {} }",
            "Method@1",
        ),
        (
            "struct Cup; struct Jug; impl Jug { #[cfg(loud)] fn fill(&self) {} }",
            "Method@1",
        ),
        // Two of a name in impls of the type are refused (E0592).
        (
            "struct Cup; impl Cup { fn fill(&self) {} #[cfg(loud)] fn on(&self) {} }",
            "Method@1",
        ),
    ] {
        let text = format!("{around} {fill} fn go() {{ Cup.fill() }}");
        let found = uses_beside_a_script(&text, "fill");
        assert_eq!(found, [format!("fill MethodCall {wanted}")], "{around}");
    }
}

/// In a signature, a field, a header and a bound too: nobody knows which type or trait the name is.
#[test]
fn a_type_that_an_item_behind_a_script_can_be_is_open() {
    let mut wrong = Vec::new();
    for (hidden, rest) in [
        (
            "struct Option<T>(T);",
            "fn look(it: Option<u8>) { it.is_some(); }",
        ),
        (
            "struct Option<T>(T);",
            "struct Cup { it: Option<u8> } fn look(cup: Cup) { cup.it.is_some(); }",
        ),
        (
            "struct Option<T>(T);",
            "fn made() -> Option<u8> { None } fn look() { made().is_some(); }",
        ),
        (
            "struct Option<T>(T);",
            "trait Fill { fn is_some(&self) -> bool; } impl Fill for Option<u8> { fn is_some(&self) -> bool { true } } fn look(it: std::option::Option<u8>) { Fill::is_some(&it); }",
        ),
        (
            "trait ToString { fn to_string(&self); }",
            "fn look<T: ToString>(it: T) { it.to_string(); }",
        ),
        (
            "trait ToString { fn to_string(&self); }",
            "fn look(it: impl ToString) { it.to_string(); }",
        ),
        (
            "trait ToString { fn to_string(&self); }",
            "fn look(it: &dyn ToString) { it.to_string(); }",
        ),
        (
            "trait ToString { fn to_string(&self); }",
            "trait Fill: ToString {} fn look<T: Fill>(it: T) { it.to_string(); }",
        ),
        (
            "trait ToString { fn to_string(&self); }",
            "fn look<T>(it: T) where T: ToString { it.to_string(); }",
        ),
        ("struct u16;", "fn look(it: u16) { it.count_ones(); }"),
        (
            "mod core {}",
            "fn look(it: core::option::Option<u8>) { it.is_some(); }",
        ),
    ] {
        let text = format!("#[cfg(loud)] {hidden} {rest}");
        let call = &rest[..rest.rfind("; }").expect("a call")];
        let found = uses_beside_a_script(&text, last_call(call));
        // By a header that nobody can read, it is any impl of the trait.
        let is_open = |one: &String| {
            one.contains(" ? ") || one.starts_with("Fill::") && one.contains(" any ")
        };
        if found.is_empty() || !found.iter().all(is_open) {
            wrong.push((text, found));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
