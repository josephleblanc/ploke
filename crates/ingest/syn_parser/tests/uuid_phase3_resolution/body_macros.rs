//! What macro calls in the code of functions make.

use std::path::Path;

use ploke_core::Answer;
use syn_parser::ParserOutput;
use syn_parser::parser::bodies::UseKind;
use syn_parser::parser::code::{Code, Expanded, Expr, NotExpanded, Root, Statement, StatementEnd};

use syn_parser::parser::graph::GraphAccess;
use syn_parser::resolve::impls::{self, CodeOwner, FieldLookup, impls_of_trees};
use syn_parser::resolve::type_resolution_v2::bodies::{How, Lead};
use syn_parser::resolve::type_resolution_v2::resolve_types_of_trees;

use super::body_names::{parse_with, pin, reports, uses_of_parsed};

/// Cargo writes this in a build. ploke only expands the macros of the standard library that it knows.
pub(super) fn build_with(release: &str) -> impl Fn(&Path) {
    let stdout = format!("rustc {release} (4fe83d837 2026-12-22)\\n");
    let info = format!(r#"{{"outputs":{{"1":{{"stdout":"{stdout}"}}}}}}"#);
    move |folder: &Path| {
        std::fs::create_dir_all(folder.join("target")).expect("folder");
        std::fs::write(folder.join("target/.rustc_info.json"), &info).expect("file");
    }
}

pub(super) fn parse(text: &str) -> ParserOutput {
    parse_with("2021", text, build_with("1.101.0"))
}

/// What the code below the first line uses, without operators and types.
fn uses(text: &str) -> Vec<String> {
    let is_asked = |kind| !matches!(kind, UseKind::Operator | UseKind::Type | UseKind::Impl);
    uses_of_parsed(&parse(text), text, is_asked)
}

fn codes(output: &ParserOutput) -> Vec<&Code> {
    let graph = output.merged_graph.as_ref().expect("a graph");
    graph.graph.codes.iter().map(|code| &**code).collect()
}

fn statements(code: &Code) -> &[Statement] {
    match code.root {
        Root::Code(root) => match code[root] {
            Expr::Block(_, block) => &code[block].statements,
            _ => panic!("{code:?}"),
        },
        _ => panic!("{code:?}"),
    }
}

/// Why calls are not expanded.
fn gaps(output: &ParserOutput) -> Vec<NotExpanded> {
    let calls = codes(output);
    let calls = calls.iter().flat_map(|code| code.macro_calls.iter());
    let gaps = calls.filter_map(|(_, call)| match call.made {
        Expanded::Not(why) => Some(why),
        _ => None,
    });
    gaps.collect()
}

#[test]
fn a_made_expression_is_a_part_of_the_code() {
    let text = "\
pub fn helper() -> u8 { 1 }
macro_rules! twice { ($e:expr) => { $e + $e + helper() }; }
fn go() -> u8 { twice!(helper()) }";
    let wanted = [
        "twice!(helper()) Call Function@1",
        "helper Call Function@1",
        "helper Call Function@1",
    ];
    assert_eq!(uses(text), wanted);
}

/// `$e:expr` goes in as one expression.
#[test]
fn an_expression_stays_whole() {
    let text = "macro_rules! twice { ($e:expr) => { $e * 2 }; }\nfn go() -> u8 { twice!(1 + 2) }";
    let output = parse(text);
    let codes = codes(&output);
    let made = codes[0]
        .macro_calls
        .iter()
        .find_map(|(_, call)| match call.made {
            Expanded::Expr(made) => Some(made),
            _ => None,
        });
    let Expr::Operator(outer) = codes[0][made.expect("an expression")] else {
        panic!("{:?}", codes[0]);
    };
    let kind = format!("{:?}", codes[0][outer].kind);
    assert_eq!(kind, "Math(Mul)");
}

#[test]
fn a_made_local_and_a_written_one_are_different() {
    let text = "\
pub fn x() {}
macro_rules! hide { ($e:expr) => {{ let x = 1; $e }}; }
macro_rules! show { ($x:ident, $e:expr) => {{ let $x = 1; $e }}; }
macro_rules! own { ($e:expr) => {{ let x = $e; x(); }}; }
fn a() { hide!(x()) }
fn b() { show!(x, x()) }
fn c() { own!(1) }
fn d() { let x = 1; hide!(x()) }";
    let wanted = [
        "x Call Function@1",
        "x Call ? a value",
        "own!(1) Call ? a value",
        "x Call ? a value",
    ];
    assert_eq!(uses(text), wanted);
}

#[test]
fn a_macro_in_the_code_sees_the_locals_above_it() {
    let text = "\
pub fn f() {}
fn go() {
let f = 1;
macro_rules! run { () => { f() }; }
run!();
{ let f = 2; run!(); }
}
fn other() { macro_rules! run { () => { f() }; } let f = 1; run!(); }";
    let wanted = [
        "run!() Call ? a value",
        "run!() Call ? a value",
        "run!() Call Function@1",
    ];
    assert_eq!(uses(text), wanted);
}

#[test]
fn made_statements_stand_in_the_block_of_the_call() {
    let text = "\
pub fn helper() {}
macro_rules! make { ($name:ident) => { let $name = 1; use std::process::exit; fn inner() { helper() } helper(); }; }
fn go() { make!(helper_two); helper_two(); exit(1); inner(); }";
    let wanted = [
        "make!(helper_two) Call Function@1",
        "make!(helper_two) Call Function@1",
        "helper_two Call ? a value",
        "exit Call std::process::exit",
        "inner Call in the code",
    ];
    assert_eq!(uses(text), wanted);
}

/// The end of a statement decides when a value is dropped, so a made block stays one.
#[test]
fn a_made_block_stays_a_block() {
    let text = "\
macro_rules! make { ($e:expr) => { { let kept = $e; } }; }
fn go() { make!(1); let after = 2; }";
    let output = parse(text);
    let codes = codes(&output);
    let kinds = statements(codes[0]).iter().cloned().map(|one| match one {
        Statement::Let { .. } => "let",
        Statement::Expr { code, end } => match (&codes[0][code], end) {
            (Expr::Macro(_), StatementEnd::Semicolon) => "call",
            (Expr::Block(..), StatementEnd::Semicolon) => "block",
            _ => "other",
        },
        Statement::Macro(_) => "macro",
    });
    assert_eq!(kinds.collect::<Vec<_>>(), ["call", "block", "let"]);
}

#[test]
fn the_last_made_value_is_that_of_the_block() {
    let text = "\
macro_rules! two { () => { let a = 1; a }; }
fn with_end() { two! {}; }
fn go() -> u8 { two! {} }";
    let output = parse(text);
    let values = codes(&output).into_iter().map(|code| {
        let is_value = |one: &Statement| {
            let value = StatementEnd::Value;
            matches!(one, Statement::Expr { end, .. } if *end == value)
        };
        statements(code).iter().map(is_value).collect::<Vec<_>>()
    });
    let wanted = [vec![false, false, false], vec![false, false, true]];
    assert_eq!(values.collect::<Vec<_>>(), wanted);
}

#[test]
fn patterns_and_types_are_made_too() {
    let text = "\
pub struct Lamp;
pub const TOP: u8 = 1;
macro_rules! top { () => { TOP | 5 }; }
macro_rules! lamp { () => { Lamp }; }
fn go() { match 1 { top!() => {} _ => {} } let a: lamp!(); }";
    let found = uses(text);
    assert!(
        found.contains(&"top!() Pattern Const@2".to_string()),
        "{found:?}"
    );
}

#[test]
fn macros_of_std_run_what_they_make() {
    let text = "\
pub fn helper() -> u8 { 1 }
fn go() { let x = 1; let a = vec![helper()]; print!(\"{x}\"); assert!(helper() == 1); }";
    let output = parse(text);
    assert_eq!(gaps(&output), []);
    let found = uses(text).join("\n");
    assert!(found.contains("helper Call Function@1"), "{found}");
    assert!(found.contains("Call std::io::_print"), "{found}");
    assert!(found.contains("Call core::panicking::panic"), "{found}");
}

/// The rules are those of one release.
#[test]
fn macros_of_another_std_are_not_guessed() {
    let text = "fn go() { println!(\"a\"); }";
    for add in [build_with("1.90.0"), build_with("1.101.0-nightly")] {
        let output = parse_with("2021", text, add);
        assert_eq!(gaps(&output), [NotExpanded::Standard]);
    }
    assert_eq!(
        gaps(&parse_with("2021", text, |_| {})),
        [NotExpanded::Standard]
    );
    // Before the first build, an exact pin says the same as a build. A build goes first.
    let pinned = |release: &str| gaps(&parse_with("2021", text, pin(release)));
    assert_eq!(pinned("1.101.0"), []);
    assert_eq!(pinned("1.100.0"), [NotExpanded::Standard]);
    assert_eq!(pinned("stable"), [NotExpanded::Standard]);
    let both = |folder: &Path| {
        build_with("1.100.0")(folder);
        pin("1.101.0")(folder);
    };
    let both = parse_with("2021", text, both);
    assert_eq!(gaps(&both), [NotExpanded::Standard]);
}

/// A dependency counts only if the build has it: an optional one if a feature turns it on, one for a platform only there. Else
/// `core` is that of Rust. Cargo judges: `assert!` of the package `inner` gives a `u8`, which `go` does not take.
#[test]
fn a_dependency_that_no_build_has_gives_no_macros() {
    let text = "pub fn go() { let () = core::assert!(true); }";
    let inner = "core = { package = \"inner\", path = \"inner\"";
    let optional = format!("[dependencies]\n{inner}, optional = true }}\n");
    let feature = |entry: &str| format!("[features]\ndefault = [\"{entry}\"]\n{optional}");
    let on = |platform: &str| format!("[target.'cfg({platform})'.dependencies]\n{inner} }}\n");
    for (tables, is_there) in [
        (optional.clone(), false),
        (feature("dep:core"), true),
        (feature("core"), true),
        (feature("core/more"), true),
        (feature("core?/more"), false),
        (
            format!("[features]\nother = [\"dep:core\"]\n{optional}"),
            false,
        ),
        (on("windows"), false),
        (on("unix"), true),
        (format!("{optional}{}", on("unix")), true),
        (format!("{optional}{}", on("windows")), false),
    ] {
        let add = |folder: &Path| {
            build_with("1.101.0")(folder);
            let files = [
                (
                    "root.toml",
                    &*format!("[package]\nname = \"names\"\nedition = \"2021\"\n{tables}"),
                ),
                ("inner/Cargo.toml", "inner 2021\n[features]\nmore = []\n"),
                (
                    "inner/src/lib.rs",
                    "#[macro_export] macro_rules! assert { ($($all:tt)*) => { 7u8 } }\n",
                ),
            ];
            super::dependency_macros::write_files(folder, &files);
            let judge = tempfile::tempdir().expect("a folder");
            let output = std::process::Command::new(env!("CARGO"))
                .args(["check", "--offline", "--target-dir"])
                .arg(judge.path())
                .current_dir(folder)
                .output();
            let output = output.expect("cargo runs");
            let errors = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.success(), !is_there, "{tables}{errors}");
            let is_type = errors.contains("mismatched types");
            assert_eq!(is_type, is_there, "{tables}{errors}");
        };
        let output = parse_with("2021", text, add);
        assert_eq!(gaps(&output), [], "{tables}");
        let graph = output.merged_graph.as_ref().expect("a graph");
        assert_eq!(graph.is_dependency("core"), is_there, "{tables}");
        let found = uses_of_parsed(&output, text, |_| true);
        let is_rust = found
            .iter()
            .any(|one| one.contains("core::panicking::panic"));
        assert_eq!(is_rust, !is_there, "{tables}{found:?}");
    }
}

/// Code of the library and of programs cannot name what is only for tests, so `core` is that of Rust there. Everything
/// else can. Cargo judges as above.
#[test]
fn what_is_only_for_tests_gives_nothing_to_the_library() {
    let tables = "[dev-dependencies]\ncore = { package = \"inner\", path = \"inner\" }\n";
    // The file, the function in it, and a type that Rust has and the package too.
    let places = [
        ("src/lib.rs", "in_library", "fmt::Error", false),
        ("src/lib.rs", "in_tests", "any::TypeId", true),
        ("src/lib.rs", "in_item", "hash::SipHasher", true),
        ("src/main.rs", "in_program", "cell::UnsafeCell", false),
        ("tests/it.rs", "in_test", "time::Duration", true),
        ("examples/show.rs", "in_example", "alloc::Layout", true),
        ("benches/fast.rs", "in_benchmark", "net::Ipv4Addr", true),
    ];
    let function = |at: usize| {
        let (_, name, ty, _) = places[at];
        let ty = ty.replace("UnsafeCell", "UnsafeCell<u8>");
        format!("pub fn {name}(a: core::{ty}) {{ let () = core::assert!(true); }}\n")
    };
    let library = format!(
        "{}#[cfg(test)]\nmod tests {{\n{}}}\n#[cfg(test)]\n{}",
        function(0),
        function(1),
        function(2)
    );
    let add = |folder: &Path| {
        build_with("1.101.0")(folder);
        let program = |at: usize| format!("{}fn main() {{}}\n", function(at));
        let files = [
            (
                "root.toml",
                &*format!("[package]\nname = \"names\"\nedition = \"2021\"\n{tables}"),
            ),
            ("inner/Cargo.toml", "inner 2021"),
            (
                "inner/src/lib.rs",
                "#[macro_export] macro_rules! assert { ($($all:tt)*) => { 7u8 } }\n\
                 pub mod fmt { pub struct Error; } pub mod any { pub struct TypeId; }\n\
                 pub mod cell { pub struct UnsafeCell<T>(pub T); } pub mod time { pub struct Duration; }\n\
                 pub mod alloc { pub struct Layout; } pub mod net { pub struct Ipv4Addr; }\n\
                 pub mod hash { pub struct SipHasher; }\n",
            ),
            ("src/main.rs", &program(3)),
            ("tests/it.rs", &program(4)),
            ("examples/show.rs", &program(5)),
            ("benches/fast.rs", &program(6)),
        ];
        super::dependency_macros::write_files(folder, &files);
        let judge = tempfile::tempdir().expect("a folder");
        let check = |args: &[&str]| {
            let output = std::process::Command::new(env!("CARGO"))
                .args([
                    "check",
                    "--offline",
                    "--message-format=short",
                    "--target-dir",
                ])
                .arg(judge.path())
                .args(args)
                .current_dir(folder)
                .output();
            let output = output.expect("cargo runs");
            let errors = String::from_utf8_lossy(&output.stderr).into_owned();
            (output.status.success(), errors)
        };
        let (is_well, errors) = check(&["--lib", "--bins"]);
        assert!(is_well, "{tables}{errors}");
        let (_, errors) = check(&["--all-targets", "--keep-going"]);
        for (file, name, _, is_there) in places {
            let line = match name {
                "in_tests" => 4,
                "in_item" => 7,
                _ => 1,
            };
            let place = format!("{file}:{line}:");
            let mut lines = errors.lines();
            let is_type =
                lines.any(|text| text.contains(&place) && text.contains("mismatched types"));
            // The library and the program are checked as tests as well, where the package is there.
            let is_product = matches!(name, "in_library" | "in_program");
            assert_eq!(is_type, is_there || is_product, "{name}: {errors}");
        }
    };
    let output = parse_with("2021", &library, add);
    assert_eq!(gaps(&output), [], "{tables}");
    let graph = output.merged_graph.as_ref().expect("a graph");
    let types = resolve_types_of_trees(graph, &output.module_trees).expect("types");
    let types: Vec<_> = types.iter().flat_map(|report| &report.unresolved).collect();
    let reports = reports(&output);
    for (_, name, ty, is_there) in places {
        let mut nodes = graph.functions().iter();
        let node = nodes.find(|node| node.name == name).expect("the function");
        let mut own = reports
            .iter()
            .filter(|report| report.owner == node.id.into());
        let report = own.next().expect("its code");
        let is_rust = report.uses.iter().any(|one| {
            let leads = match &one.leads {
                Answer::All(leads) => leads,
                Answer::AtLeast(more) => &more.found,
            };
            leads
                .iter()
                .any(|lead| format!("{:?}", lead.to).contains("panicking"))
        });
        assert_eq!(is_rust, !is_there, "{name}");
        let path = format!("core::{ty}");
        let mut own = types.iter().filter(|one| one.path.join("::") == path);
        let own = own.next().expect("the type of the parameter");
        assert_eq!(!own.outside.is_empty(), is_there, "{name}");
    }
}

/// `{x}` in a text is the `x` where the text was written.
#[test]
fn a_name_in_a_format_text_is_that_of_who_wrote_it() {
    let text = "\
pub fn x() {}
macro_rules! show { ($text:literal) => {{ let x = 1; format!($text) }}; }
macro_rules! own { () => {{ let x = 1; format!(\"{x}\") }}; }
fn go() { show!(\"{x}\"); }
fn other() { own!(); }";
    let found = uses(text);
    let values: Vec<_> = found
        .iter()
        .filter(|line| line.contains(" Value Function@1"))
        .collect();
    assert_eq!(values, ["show!(\"{x}\") Value Function@1"], "{found:?}");
}

#[test]
fn a_name_means_the_macro_that_rustc_finds() {
    let text = "\
pub fn one() {}
pub fn two() {}
#[macro_export] macro_rules! first { () => { $crate::one() }; }
#[macro_export] macro_rules! second { () => { $crate::two() }; }
fn a() { use crate::second as first; first!(); }
fn b() { { use crate::second as other; other!(); } }
fn c() { use std::println as print; print!(); }
fn d() { crate::second!(); std::panic!(); }
macro_rules! println { () => { one() }; }
fn e() { println!(); }
fn f() { macro_rules! println { () => { two() }; } println!(); }";
    let found = uses(text);
    let calls: Vec<_> = found
        .iter()
        .filter(|line| line.contains("Function@"))
        .collect();
    let wanted = [
        // The text above comes before a `use`
        "first!() Call Function@1",
        "other!() Call Function@2",
        "crate::second!() Call Function@2",
        "println!() Call Function@1",
        "println!() Call Function@2",
    ];
    assert_eq!(calls, wanted, "{found:?}");
    let print = "print!() Call std::io::_print".to_string();
    assert!(found.contains(&print), "{found:?}");
}

#[test]
fn a_macro_that_a_call_defines_holds_after_it() {
    let text = "\
pub fn one() {}
macro_rules! define { ($name:ident) => { macro_rules! $name { () => { one() }; } }; }
fn go() { define!(run); run!(); }
fn other() { missing!(run); run!(); }";
    let output = parse(text);
    assert_eq!(gaps(&output), [NotExpanded::NotFound, NotExpanded::Unsure]);
    assert!(uses(text).contains(&"run!() Call Function@1".to_string()));
}

#[test]
fn what_is_not_expanded_has_its_cause() {
    let text = "\
macro_rules! one { (1) => { 1 }; }
macro_rules! forever { () => { forever!() }; }
macro_rules! wrong { () => { let }; }
fn a() { missing!(); }
fn b() { one!(2); }
fn c() { forever!(); }
fn d() { wrong!(); }
fn e() { std::thread_local!(); }";
    let wanted = [
        NotExpanded::NotFound,
        NotExpanded::Call,
        NotExpanded::TooLarge,
        NotExpanded::Result,
        NotExpanded::Standard,
    ];
    assert_eq!(gaps(&parse(text)), wanted);
}

/// A place in what a call makes is that of the words in the file, or that of the call.
#[test]
fn places_count_from_the_item_also_if_a_macro_passes_it_on() {
    let text = "\
pub fn helper() -> u8 { 1 }
macro_rules! as_is { ($($item:item)*) => { $($item)* }; }
macro_rules! same { ($e:expr) => { $e }; }
as_is! {
    /* a note */ fn go()   { same!( helper( ) ); }
}";
    assert_eq!(uses(text), ["helper Call Function@1"]);
}

/// The words of a macro that makes an item are its own, too. Those that only one has written keep their IDs.
#[test]
fn a_made_function_tells_its_locals_from_the_words_of_the_caller() {
    let text = "\
pub fn x() {}
macro_rules! make { ($name:ident, $e:expr) => { fn $name(x: u8) { $e; x(); let y = 1; y(); } }; }
macro_rules! again { ($name:ident, $e:expr) => { make!($name, { let x = 2; $e }); }; }
macro_rules! show { ($e:expr) => { $e }; }
macro_rules! nested { ($name:ident, $e:expr) => { fn $name(x: u8) { show!($e); show!(x()); show!(x()) } }; }
make!(a, x());
again!(b, x());
make!(c, show!(x()));
nested!(d, x());";
    let output = parse(text);
    let mut codes = 0;
    for report in reports(&output) {
        let calls = report.uses.iter().filter(|one| one.kind == UseKind::Call);
        // `x` of the caller is the function, and the others are locals
        let is_function = calls.map(|one| match &one.leads {
            Answer::All(found) => matches!(found[..], [Lead { how: How::One, .. }]),
            Answer::AtLeast(_) => false,
        });
        let is_function: Vec<_> = is_function.collect();
        if !is_function.is_empty() {
            assert_eq!(is_function, [true, false, false], "{report:?}");
            codes += 1;
        }
    }
    assert_eq!(codes, 4);
}

/// `f!()` before a `}` has to be a value, but at the end of what a macro made it can also make statements.
#[test]
fn a_call_at_the_end_of_made_statements_can_make_statements() {
    let text = "\
pub fn helper() {}
macro_rules! outer { ($e:expr) => { inner!($e) }; }
macro_rules! inner { ($e:expr) => { let a = $e; a; helper() }; }
fn go() { outer!(helper()); }
fn with_value() { outer!(helper()) }";
    let output = parse(text);
    assert_eq!(gaps(&output), [NotExpanded::Result]);
    let mut found = uses(text);
    found.sort();
    let wanted = [
        "helper Call Function@1",
        "outer!(helper()) Call Function@1",
        "outer!(helper()) MacroCall ? macro call",
    ];
    assert_eq!(found, wanted);
}

#[test]
fn a_format_text_can_name_self() {
    let text = "\
struct Lamp;
impl Lamp { fn show(&self) { print!(\"{self:?}\"); } }";
    assert_eq!(gaps(&parse(text)), []);
}

/// What ploke knows of `std` is a list for one release. For a project of another one, an answer that can rest on it is not
/// whole, and neither for a project that does not say which it has.
#[test]
fn no_answer_is_whole_with_the_list_of_another_release() {
    let text = "\
fn helper() {}
struct Lamp { on: bool }
trait Glow { fn glow(&self); }
impl Glow for Lamp { fn glow(&self) {} }
impl Lamp { fn new() -> Self { Lamp { on: true } } }
fn ask(x: Lamp, y: &dyn Glow) { helper(); Lamp::new(); }";
    let answers = |add: &dyn Fn(&Path)| {
        let output = parse_with("2021", text, add);
        let is_call = |kind| matches!(kind, UseKind::Call);
        let calls = uses_of_parsed(&output, text, is_call);

        let graph = output.merged_graph.as_ref().expect("a graph");
        let impls = impls_of_trees(graph, &output.module_trees).expect("impls");
        let impls = &impls[0];
        let ask = graph.functions().iter().find(|node| node.name == "ask");
        let ask = ask.expect("the question");
        let site = impls.site(CodeOwner::Function(ask.id)).expect("a site");
        let lamp = impls.type_at(&site, ask.parameters[0].type_id);
        let lamp = lamp.expect("a type");
        let is_all = |found: &dyn std::fmt::Debug| format!("{found:?}").starts_with("All");
        let copy = impls.std_trait("marker::Copy", Vec::new(), &lamp);
        let copy = copy.expect("a trait");
        let new = graph.impls().iter().flat_map(|node| &node.methods);
        let new = new.filter(|node| node.name == "new").next();
        let new = new.expect("a method").id;
        let glow = impls.type_at(&site, ask.parameters[1].type_id);
        let glow = impls.method(&site, &glow.expect("a type"), "glow", &[]);
        let glow = match glow.expect("a method") {
            Answer::All(found) => found,
            Answer::AtLeast(some) => some.found,
        };
        let gap = match impls.holds(&[], &lamp, &copy).expect("an answer") {
            impls::Answer::Undecided(doubts) => Some(impls.reason(&doubts[0])),
            _ => None,
        };

        let whole = [
            is_all(&impls.steps(&site, &lamp).expect("steps")),
            is_all(&impls.drops(&site, &lamp).expect("drops")),
            matches!(
                impls.field(&site, &lamp, "on").expect("a field"),
                FieldLookup::One { .. }
            ),
            matches!(
                impls.holds(&[], &lamp, &copy).expect("an answer"),
                impls::Answer::No
            ),
            is_all(&impls.reach(glow.one().expect("a method"))),
            is_all(&impls.normal(&[], &lamp).expect("a type")),
            is_all(&impls.method_output(new, None, &[]).expect("a type")),
            is_all(&impls.function_output(ask.id, &[]).expect("a type")),
        ];
        (calls, whole, gap)
    };
    let known = ["helper Call Function@1", "Lamp::new Call Method@5"];
    let known = (known.map(str::to_string).to_vec(), [true; 8], None);
    assert_eq!(answers(&build_with("1.101.0")), known);
    assert_eq!(answers(&pin("1.101.0")), known);
    let other = ["helper Call Function@1", "Lamp::new Call Method@5, ? doubt"];
    let other = other.map(str::to_string).to_vec();
    let open = |gap: &str| (other.clone(), [false; 8], Some(gap.to_string()));
    let gap = "std of another release of Rust";
    assert_eq!(answers(&build_with("1.100.0")), open(gap));
    assert_eq!(answers(&pin("1.100.0")), open(gap));
    let gap = "the release of Rust is not known";
    assert_eq!(answers(&|_| ()), open(gap));
    assert_eq!(answers(&pin("stable")), open(gap));
}

/// `extern crate one as other;` in a block is the package of this name, also where the root calls another one so. Cargo judges
/// that all of it can be built, and so which of the two each macro is of: what the other one makes has another type.
#[test]
fn a_package_that_a_block_names_has_its_macros() {
    let same = "\
extern crate two as one;
#[macro_export] macro_rules! own { () => { std::mem::align_of::<u8>() }; }
fn a() -> usize { extern crate one as _d; _d::nothing!(); _d::pick!() }
fn b() -> usize { extern crate one as _d; { _d::deep::pick!() } }
fn c() -> usize { extern crate self as me; me::own!() }
fn d() -> () { one::pick!() }
fn e() -> usize { extern crate one; one::pick!() }
fn f() -> () { { extern crate one as _d; } extern crate two as _d; _d::pick!() }
";
    let by_use = "\
fn g() -> usize { extern crate one as _d; use _d::pick as own_pick; own_pick!() }
fn h() -> usize { extern crate one as _d; use _d::*; pick!() }
";
    let (size, drop) = ("std::mem::size_of", "std::mem::drop");
    let wanted = [
        size,
        size,
        "std::mem::align_of",
        drop,
        size,
        drop,
        size,
        size,
    ];
    for edition in ["2015", "2018", "2021", "2024"] {
        // The path of a `use` starts at the root in 2015.
        let text = match edition {
            "2015" => same.to_string(),
            _ => format!("{same}{by_use}"),
        };
        let add = |folder: &Path| {
            build_with("1.101.0")(folder);
            let root = format!(
                "[package]\nname = \"names\"\nedition = \"{edition}\"\n[dependencies]\n\
                 one = {{ path = \"one\" }}\ntwo = {{ path = \"two\" }}\n"
            );
            let one = "#[macro_export] macro_rules! nothing { () => {}; }\n\
                #[macro_export] macro_rules! pick { () => { ::std::mem::size_of::<u8>() }; }\n\
                pub mod deep { pub use crate::pick; }\n";
            let two = "#[macro_export] macro_rules! pick { () => { std::mem::drop(1) }; }\n";
            let files = [
                ("root.toml", &*root),
                ("one/Cargo.toml", "one 2021\n"),
                ("one/src/lib.rs", one),
                ("two/Cargo.toml", "two 2021\n"),
                ("two/src/lib.rs", two),
            ];
            super::dependency_macros::write_files(folder, &files);
            let judge = tempfile::tempdir().expect("a folder");
            let output = std::process::Command::new(env!("CARGO"))
                .args(["check", "--offline", "--target-dir"])
                .arg(judge.path())
                .current_dir(folder)
                .output();
            let output = output.expect("cargo runs");
            let errors = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{edition}: {errors}");
        };
        let output = parse_with(edition, &text, add);
        assert_eq!(gaps(&output), [], "{edition}");
        let found = uses_of_parsed(&output, &text, |kind| kind == UseKind::Call);
        let made: Vec<_> = found
            .iter()
            .filter_map(|line| line.split_once(" Call ").map(|(_, to)| to))
            .collect();
        assert_eq!(made, wanted[..made.len()], "{edition}: {found:?}");
        assert_eq!(made.len(), text.matches("fn ").count(), "{edition}");
    }
}

/// Not each build has it, or nobody has the package.
#[test]
fn a_package_that_a_block_may_not_have_is_no_answer() {
    for (text, why) in [
        (
            "fn a() { #[cfg(unix)] extern crate std as _d; _d::println!(); }",
            NotExpanded::Unsure,
        ),
        (
            "fn a() { #[cfg_attr(unix, cfg(test))] extern crate std as _d; _d::println!(); }",
            NotExpanded::Unsure,
        ),
        (
            "fn a() { extern crate gone as _d; _d::println!(); }",
            NotExpanded::Package,
        ),
        (
            "fn a() { extern crate std as _d; _d::gone!(); }",
            NotExpanded::NotFound,
        ),
    ] {
        assert_eq!(gaps(&parse(text)), [why], "{text}");
    }
}

/// The items in the value of a const are in the graph, and the code has only the rest. The names that they bring hold for the
/// calls in it too.
#[test]
fn a_call_in_the_block_of_a_const_has_the_names_of_the_block() {
    let text = "\
pub const fn one() {}
#[macro_export] macro_rules! first { () => { let _ = $crate::one(); }; }
#[macro_export] macro_rules! nothing { () => {}; }
const _: () = { extern crate self as me; me::first!(); me::nothing!(); };
const _: () = { use crate::first as other; other!(); };
const _: () = { use crate::*; first!(); };
static LAMP: () = { first!(); };";
    let output = parse(text);
    assert_eq!(gaps(&output), []);
    let made = uses(text);
    let made = made.iter().filter(|line| line.contains("Call Function@1"));
    assert_eq!(made.count(), 4, "{:?}", uses(text));

    let text = "\
macro_rules! first { () => {}; }
const _: () = { macro_rules! first { () => { 1 }; } first!(); };
const _: () = { #[macro_use] mod inner { macro_rules! first { () => { 1 }; } } first!(); };
const _: () = { #[cfg(unix)] extern crate std as me; me::println!(); };";
    assert_eq!(gaps(&parse(text)), [NotExpanded::Unsure; 3]);
}

/// An item in a block has the names of the block around it, and those come before the ones further out.
#[test]
fn a_path_of_an_item_starts_in_the_nearest_block_that_has_its_name() {
    let text = "\
struct Lamp;
mod other { pub fn exit(_: i32) {} }
const _: () = { extern crate std as named; impl Lamp { fn a() { named::process::exit(1) } } };
const _: () = { use std::process as used; impl Lamp { fn b() { used::exit(2) } } };
const _: () = { use std::process as other; impl Lamp { fn c() { other::exit(3) } } };
fn outer() { use std::process as used; { impl Lamp { fn d() { used::exit(4) } } } }
fn nearer() { use std::process as used; { use crate::other as used; impl Lamp { fn e() { used::exit(5) } } } }
impl Lamp { fn f() { other::exit(6) } }
fn absent() { { use std::process as used; } impl Lamp { fn g() { used::exit(7) } } }";
    let found = uses(text);
    let calls = found.iter().filter_map(|line| line.split_once(" Call "));
    let leads: Vec<_> = calls.map(|(_, to)| to).collect();
    let std = "std::process::exit";
    let own = "Function@2";
    assert_eq!(leads, [std, std, std, std, own, own, "? not found"]);
}

/// A `use` with the name goes before all that is further out, and the macro that it leads to can be one that nobody has read.
#[test]
fn a_use_of_a_package_with_unread_macros_can_hide_a_macro() {
    let hidden = NotExpanded::BehindUse;
    for (text, why) in [
        ("use front::line; fn a() { line!(); }", Some(hidden)),
        ("use front::x as line; fn a() { line!(); }", Some(hidden)),
        ("fn a() { use front::line; line!(); }", Some(hidden)),
        ("fn a() { use front::line; { line!(); } }", Some(hidden)),
        ("fn a() { { use front::line; } line!(); }", None),
        (
            "fn a() { use front::x; { use x as line; line!(); } }",
            Some(hidden),
        ),
        (
            "use front::line; mod b { use super::line; fn a() { line!(); } }",
            Some(hidden),
        ),
        (
            "mod b { pub use front::line; } use b::line; fn a() { line!(); }",
            Some(hidden),
        ),
        // Another macro that is known is further out, or comes by a glob.
        (
            "fn a() { use front::known; { use front::x as known; known!(); } }",
            Some(hidden),
        ),
        (
            "use front::known; fn a() { use front::x as known; known!(); }",
            Some(hidden),
        ),
        (
            "fn a() { use front::x as known; use front::*; known!(); }",
            Some(hidden),
        ),
        (
            "use front::x as known; use front::*; fn a() { known!(); }",
            Some(hidden),
        ),
        // rustc refuses what a glob brings (E0659).
        ("use front::*; fn a() { line!(); }", None),
        ("use plain::line; fn a() { line!(); }", None),
        ("fn a() { use plain::line; line!(); }", None),
        ("use std::line; fn a() { line!(); }", None),
        ("use front::line::{self}; fn a() { line!(); }", None),
        ("fn a() { use front::known as line; line!(); }", None),
        ("use front::known as line; fn a() { line!(); }", None),
    ] {
        let add = |folder: &Path| {
            build_with("1.101.0")(folder);
            let root = "[package]\nname = \"names\"\nedition = \"2021\"\n[dependencies]\n\
                        front = { path = \"front\" }\nplain = { path = \"plain\" }\n";
            let files = [
                ("root.toml", root),
                (
                    "front/Cargo.toml",
                    "front 2021\n[dependencies]\next = { path = \"../ext\" }\n",
                ),
                (
                    "front/src/lib.rs",
                    "#[derive(ext::Make)] pub struct line;\n#[macro_export] macro_rules! known { () => {}; }\n",
                ),
                ("plain/Cargo.toml", "plain 2021\n"),
                ("plain/src/lib.rs", "pub struct line;\n"),
                ("ext/Cargo.toml", "ext 2021\n[lib]\nproc-macro = true\n"),
                (
                    "ext/src/lib.rs",
                    "use proc_macro::TokenStream as T;\n\
                     #[proc_macro_derive(Make)] pub fn make(_: T) -> T { T::new() }\n",
                ),
            ];
            super::dependency_macros::write_files(folder, &files);
        };
        let found = gaps(&parse_with("2021", text, add));
        assert_eq!(found, Vec::from_iter(why), "{text}");
    }
}
