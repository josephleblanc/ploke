//! Items that `macro_rules!` calls make are in the graph, as if they were written where the call stands.

use std::collections::BTreeSet;
use std::path::Path;

use syn_parser::error::SynParserError;
use syn_parser::parser::graph::{CodeGraph, GraphAccess, ParsedCodeGraph};
use syn_parser::parser::nodes::{AsAnyNodeId, CallGap, CallOutcome, ItemSpan};
use syn_parser::try_run_phases_and_merge;

pub(super) fn parse(
    edition: &str,
    files: &[(&str, &str)],
) -> Result<ParsedCodeGraph, SynParserError> {
    parse_at("", edition, files)
}

/// All nodes and links but the calls, without what depends on the text around them.
pub(super) fn nodes(graph: &ParsedCodeGraph) -> String {
    let mut graph = graph.graph.clone();
    graph.macro_calls.clear();
    let nodes = serde_json::to_value(&graph).expect("json");
    serde_json::to_string_pretty(&without_places(nodes)).expect("json")
}

/// `below`: a way from the folder of the package to itself.
fn parse_at(
    below: &str,
    edition: &str,
    files: &[(&str, &str)],
) -> Result<ParsedCodeGraph, SynParserError> {
    let dir = tempfile::tempdir().expect("a folder");
    let manifest =
        format!("[package]\nname = \"calls\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");

    for (name, text) in files {
        let path = dir.path().join("src").join(name);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("folder");
        std::fs::write(path, text).expect("a file");
    }
    let mut output = try_run_phases_and_merge(&dir.path().join(below))?;
    Ok(output.extract_merged_graph().expect("a graph"))
}

/// The functions with the file and the module that each is in: `lib.rs crate::a::act`.
pub(super) fn functions(graph: &ParsedCodeGraph) -> BTreeSet<String> {
    let around = |id| {
        let mut relations = graph.relations().iter();
        relations
            .find(|relation| relation.target() == id)
            .map(|relation| relation.source())
    };
    let module = |id| {
        graph
            .modules()
            .iter()
            .find(|module| module.id.as_any() == id)
    };
    let mut found = BTreeSet::new();
    for function in graph.functions() {
        let home = around(function.id.as_any())
            .and_then(module)
            .expect("a module");
        let mut file = home;
        while file.file_path().is_none() {
            file = around(file.id.as_any()).and_then(module).expect("a module");
        }
        let file = file.file_path().and_then(|path| path.file_name());
        let file = Path::new(file.expect("a file")).display().to_string();
        found.insert(format!(
            "{file} {}::{}",
            home.path.join("::"),
            function.name
        ));
    }
    found
}

pub(super) fn names(expected: &[&str]) -> BTreeSet<String> {
    expected.iter().map(|name| name.to_string()).collect()
}

/// Name, and the text in the file or `made`.
fn texts(graph: &CodeGraph, file: &str) -> BTreeSet<String> {
    let text = |span: ItemSpan| match span.written() {
        Some(range) => file[range].to_string(),
        None => "made".to_string(),
    };
    let mut texts = BTreeSet::new();
    for node in &graph.functions {
        texts.insert(format!("{}: {}", node.name, text(node.span)));
    }
    for node in &graph.impls {
        texts.insert(format!("impl: {}", text(node.span)));
        for method in &node.methods {
            texts.insert(format!("{}: {}", method.name, text(method.span)));
        }
    }
    texts
}

/// Each call by its path, with the reason if it is not expanded. No other doubt may be in them.
pub(super) fn outcomes(graph: &ParsedCodeGraph) -> Vec<(String, Option<CallGap>)> {
    let mut outcomes: Vec<_> = graph
        .macro_calls()
        .iter()
        .map(|call| {
            let gap = match &call.outcome {
                CallOutcome::Expanded => None,
                CallOutcome::ExpandedUnsure | CallOutcome::ExpandedVersionGuess => {
                    panic!("{:?} is {:?}", call.path, call.outcome)
                }
                CallOutcome::Gap(gap) => Some(gap.clone()),
            };
            (call.path.join("::"), gap)
        })
        .collect();
    outcomes.sort_by(|one, other| one.0.cmp(&other.0));
    outcomes
}

/// Leaves out where an item stands and the hashes of the text around the call and the folder of the test. Lists are sorted.
fn without_places(value: serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match value {
        Value::Object(fields) => {
            let place = [
                "span",
                "tracking_hash",
                "declaration_span",
                "file_hash",
                "file_path",
            ];
            // The value of a const is the text in the file, with the call.
            let is_block =
                |value: &Value| value.as_str().is_some_and(|text| text.starts_with("{ "));
            let fields = fields.into_iter().filter(|(name, value)| {
                !place.contains(&name.as_str()) && !(name == "value" && is_block(value))
            });
            Value::Object(
                fields
                    .map(|(name, value)| (name, without_places(value)))
                    .collect(),
            )
        }
        Value::Array(items) => {
            let mut items: Vec<_> = items.into_iter().map(without_places).collect();
            items.sort_by_key(|item| item.to_string());
            Value::Array(items)
        }
        other => other,
    }
}

#[test]
fn a_wrapper_in_the_parent_makes_items_and_modules() {
    let files = [
        (
            "lib.rs",
            "#[macro_use]\nmod macros;\nif_rt! { mod task; fn in_lib() {} }\nmod late { on! { fn deep() {} } }\n",
        ),
        (
            "macros.rs",
            "macro_rules! if_rt { ($($i:item)*) => { $( #[cfg(not(foo))] $i )* } }\nmacro_rules! on { ($($t:tt)*) => { if_rt! { $($t)* } } }\n",
        ),
        ("task/mod.rs", "on! { mod join; }\npub fn in_task() {}\n"),
        ("task/join.rs", "if_rt! { fn in_join() {} }\n"),
    ];
    for edition in ["2015", "2021"] {
        let graph = parse(edition, &files).expect("parses");
        let expected = [
            "join.rs crate::task::join::in_join",
            "lib.rs crate::in_lib",
            "lib.rs crate::late::deep",
            "mod.rs crate::task::in_task",
        ];
        assert_eq!(functions(&graph), names(&expected), "{edition}");
        let gaps = outcomes(&graph).into_iter().filter_map(|(_, gap)| gap);
        assert_eq!(gaps.count(), 0, "{edition}");
    }
}

#[test]
fn a_call_sees_the_definitions_above_it() {
    let lib = r#"
early! {}
macro_rules! make { ($n:ident) => { fn $n() {} } }
make! { first }
mod inner {
    make! { from_outside }
    macro_rules! make { ($n:ident) => { mod $n { pub fn hidden() {} } } }
    make! { second }
    macro_rules! local { () => {} }
}
make! { third }
local! {}
#[macro_use]
mod kept { macro_rules! kept { () => { fn fourth() {} } } }
kept! {}
mod child;
macro_rules! make { ($n:ident) => {} }
make! { nothing }
"#;
    let files = [("lib.rs", lib), ("child.rs", "make! { fifth }\n")];
    let graph = parse("2021", &files).expect("parses");
    let expected = [
        "child.rs crate::child::fifth",
        "lib.rs crate::first",
        "lib.rs crate::fourth",
        "lib.rs crate::inner::from_outside",
        "lib.rs crate::inner::second::hidden",
        "lib.rs crate::third",
    ];
    assert_eq!(functions(&graph), names(&expected));
    let gaps = outcomes(&graph).into_iter();
    let gaps: Vec<_> = gaps.filter_map(|(name, gap)| Some((name, gap?))).collect();
    let not_found = |name: &str| (name.to_string(), CallGap::NotFound);
    assert_eq!(gaps, [not_found("early"), not_found("local")]);
}

#[test]
fn a_macro_can_define_a_macro_and_call_itself() {
    let lib = r#"
macro_rules! define { ($name:ident) => { macro_rules! $name { ($n:ident) => { fn $n() {} } } } }
define! { made }
made! { one }
macro_rules! each { () => {}; ($n:ident $($rest:tt)*) => { made! { $n } each! { $($rest)* } } }
each! { two three }
"#;
    let graph = parse("2021", &[("lib.rs", lib)]).expect("parses");
    let expected = [
        "lib.rs crate::one",
        "lib.rs crate::three",
        "lib.rs crate::two",
    ];
    assert_eq!(functions(&graph), names(&expected));
}

/// An edit replaces the text of an item, so the text has to be this item and no other.
#[test]
fn only_an_item_that_the_call_has_word_for_word_has_a_place_in_the_file() {
    let lib = r#"
macro_rules! pass { ($($i:item)*) => { $(#[inline] $i)* } }
pass! { /// Doc.
    fn passed() { /* a comment */ } }
macro_rules! methods { ($($t:tt)*) => { impl Lamp { $($t)* fn added(&self) {} } } }
methods! { fn on(&self) {} }
macro_rules! twice { ($($i:item)*) => { mod a { $($i)* } mod b { $($i)* } } }
twice! { fn doubled() {} }
macro_rules! make { ($n:ident) => { fn $n() {} } }
make! { made }
macro_rules! drop_mark { ($(#[$a:meta])* fn $n:ident(#[mark] $x:ident: u8) {}) => { fn $n($x: u8) {} } }
drop_mark! { fn dropped(#[mark] x: u8) {} }
struct Lamp;
"#;
    let graph = parse("2021", &[("lib.rs", lib)]).expect("parses");
    let expected = [
        "added: made",
        "doubled: made",
        "dropped: made",
        "impl: made",
        "made: made",
        "on: fn on(&self) {}",
        "passed: /// Doc.\n    fn passed() { /* a comment */ }",
    ];
    assert_eq!(texts(&graph.graph, lib), names(&expected));
}

/// A rule that protects an item has to protect the call and the macro that make it, and a made item can only
/// be shown from the text of its call.
#[test]
fn an_item_leads_to_its_call_and_the_call_to_its_macro() {
    let lib = r#"
macro_rules! make { ($n:ident) => { fn $n() {} } }
fn plain() {}
macro_rules! pass { ($($i:item)*) => { $($i)* make! { inner } } }
pass! { fn passed() {} }
macro_rules! twice { ($i:item) => { mod a { $i } mod b { $i } } }
twice! { fn doubled() {} }
macro_rules! wrap { ($i:item) => { #[inline] $i } }
wrap! { fn wrapped() {} }
"#;
    let graph = parse("2021", &[("lib.rs", lib)]).expect("parses");
    let calls = graph.macro_calls();
    let call = |path: &str| calls.iter().find(|call| call.path == [path]).expect(path);
    let function = |name: &str| {
        let mut functions = graph.functions().iter();
        functions.find(|node| node.name == name).expect(name)
    };
    let made_text = |name: &str| {
        let ItemSpan::Made { call, start, end } = function(name).span else {
            panic!("{name} is written in the file");
        };
        let call = calls
            .iter()
            .find(|other| other.id == call)
            .expect("the call");
        let text = call.made_text.as_ref().expect("text");
        text[start as usize..end as usize].to_string()
    };
    assert_eq!(function("plain").span.call(), None);
    assert_eq!(function("passed").span.call(), Some(call("pass").id));
    assert_eq!(function("inner").span.call(), Some(call("make").id));
    assert_eq!(call("make").outer, Some(call("pass").id));
    assert_eq!(made_text("inner"), "fn inner () {}");
    assert_eq!(made_text("doubled"), "fn doubled() {}");
    for call in calls {
        let mut macros = graph.macros().iter();
        let used = call.definition.as_ref().expect("a macro");
        let definition =
            macros.find(|node| node.id == used.id && node.tracking_hash == Some(used.hash));
        assert_eq!(definition.map(|node| &node.name), call.path.last());
    }
    // The text is only kept for what is not in the file.
    assert_eq!(call("wrap").made_text, None);
}

/// An item that a call makes is in the same place, with the same ID, as if it stood there.
#[test]
fn calls_make_items_wherever_items_can_stand() {
    let rules = "macro_rules! m { ($($t:tt)*) => { $($t)* } }\nmacro_rules! nested { ($($t:tt)*) => { m! { $($t)* } } }\npub struct Lamp;\n";
    let around = [
        (
            "impl Lamp { fn a(&self) {} ",
            "fn b(&self) {} #[cfg(unix)] pub fn c(_: Self) {}",
            " }",
        ),
        (
            "impl Shape for Lamp { type Unit = u8; ",
            "const SIDES: u8 = 1; type Other = Self::Unit;",
            " }",
        ),
        (
            "pub trait Shape { type First: Clone; ",
            "const SIDES: u8; type Second: Copy + Send; type Third: Sync; fn d() {}",
            " }",
        ),
        (
            "#[cfg(unix)] extern \"C\" { fn e(); ",
            "pub fn f(_: *const u8); static G: u8; type H;",
            " }",
        ),
        (
            "const _: () = { ",
            "struct Hidden; impl Hidden { fn i() {} } fn j() {}",
            " };",
        ),
        ("static K: u8 = { ", "fn l() {}", " 1 };"),
    ];
    for edition in ["2015", "2021"] {
        for (before, items, after) in around {
            let written = format!("{rules}{before}{items}{after}\n");
            let written = parse(edition, &[("lib.rs", &written)]).expect("parses");
            for name in ["m", "nested"] {
                let made = format!("{rules}{before}{name}! {{ {items} }}{after}\n");
                let made = parse(edition, &[("lib.rs", &made)]).expect("parses");
                let (written, made) = (nodes(&written), nodes(&made));
                assert_eq!(written, made, "{edition}: {before} {name}!");
            }
        }
    }
}

/// So nothing that knows an item loses it when a call appears near it, or when it moves into a wrapper.
#[test]
fn a_made_item_has_the_id_of_a_written_one() {
    let rules = "macro_rules! m { ($($t:tt)*) => { $($t)* } }\nstruct S;\n";
    let written = "impl S { fn a() {} }\nimpl S { fn b() {} }\n#[cfg(unix)] fn act() {}\n";
    let wrapped =
        "m! { impl S { fn b() {} } }\nimpl S { fn a() {} }\n#[cfg(unix)] m! { fn act() {} }\n";
    let written = parse("2021", &[("lib.rs", &format!("{rules}{written}"))]).expect("parses");
    let wrapped = parse("2021", &[("lib.rs", &format!("{rules}{wrapped}"))]).expect("parses");
    // The call comes first in the file, but the impl that is written counts first.
    let impls = |graph: &ParsedCodeGraph| {
        let impls = graph.impls().iter();
        let impls = impls.map(|node| (node.id, node.methods[0].name.clone()));
        impls.collect::<Vec<_>>()
    };
    assert_eq!(impls(&written), impls(&wrapped));
    let act =
        |graph: &ParsedCodeGraph| (graph.functions()[0].id, graph.functions()[0].cfgs.clone());
    assert_eq!(act(&written), act(&wrapped));
    assert_eq!(act(&wrapped).1, ["unix"]);
}

/// In a test build, the second definition is there too, but no test build is meant by `make! {}`.
#[test]
fn a_definition_for_tests_does_not_hide_the_real_one() {
    let lib = r#"
macro_rules! make { () => { fn real() {} } }
#[cfg(test)] macro_rules! make { () => { fn fake() {} } }
make! {}
#[cfg(test)] mod tests { make! {} }
#[cfg(test)] mod checks;
"#;
    let files = [("lib.rs", lib), ("checks.rs", "make! {}\n")];
    let graph = parse("2021", &files).expect("parses");
    let expected = [
        "checks.rs crate::checks::fake",
        "lib.rs crate::real",
        "lib.rs crate::tests::fake",
    ];
    assert_eq!(functions(&graph), names(&expected));
}

#[test]
fn the_root_of_a_target_can_allow_deeper_calls() {
    let count = "macro_rules! count { () => { pub fn end() {} }; (x $($rest:tt)*) => { count! { $($rest)* } } }\n";
    let calls = format!("{count}count! {{ {} }}\n", "x ".repeat(200));
    for edition in ["2015", "2021"] {
        let graph = parse(edition, &[("lib.rs", &calls)]).expect("parses");
        assert_eq!(functions(&graph), names(&[]), "{edition}");
        let calls = format!("#![recursion_limit = \"256\"]\n{calls}");
        let graph = parse(edition, &[("lib.rs", &calls)]).expect("parses");
        assert_eq!(
            functions(&graph),
            names(&["lib.rs crate::end"]),
            "{edition}"
        );
    }
}

/// `atspi-common` does this: the attribute gives each module a name of its own, which ploke does not know.
#[test]
fn an_item_that_an_attribute_macro_renames_can_be_made_twice() {
    let cases = [
        ("mod foo { fn $n() {} }", "lib.rs crate::foo::a"),
        ("fn foo() { $n() }", "lib.rs crate::foo"),
        (
            "struct Foo { $n: [u8; { fn a() {} 1 }] }",
            "lib.rs crate::a",
        ),
    ];
    let cases = cases
        .iter()
        .flat_map(|case| [("2015", case), ("2021", case)]);
    for (edition, (item, function)) in cases {
        let rule = format!("($n:ident) => {{ #[rename::with($n)] {item} }}");
        let lib = format!("macro_rules! tests {{ {rule} }}\ntests! {{ a }}\ntests! {{ b }}\n");
        let graph = parse(edition, &[("lib.rs", &lib)]).expect("parses");
        assert_eq!(functions(&graph), names(&[function]), "{edition}");
        let gaps: Vec<_> = outcomes(&graph)
            .into_iter()
            .filter(|(_, gap)| gap.is_some())
            .collect();
        assert_eq!(
            gaps,
            [
                ("rename::with".to_string(), Some(CallGap::NotFound)),
                ("rename::with".to_string(), Some(CallGap::NotFound)),
            ],
            "{edition}"
        );
    }
}

#[test]
fn a_file_of_two_targets_has_the_macros_of_each() {
    let make = |name: &str| format!("macro_rules! make {{ () => {{ fn {name}() {{}} }} }}\n");
    let same = "#[macro_use] mod macros; mod shared;\n";
    let shared = "make! {}\nboth! {}\nmacro_rules! own { () => { fn own() {} } }\nown! {}\n";
    let files = [
        ("lib.rs", format!("{same}{}", "")),
        (
            "main.rs",
            format!(
                "#[macro_use] mod macros;\n{}mod shared;\nfn main() {{}}\n",
                make("other")
            ),
        ),
        (
            "macros.rs",
            format!(
                "{}macro_rules! both {{ () => {{ fn both() {{}} }} }}\n",
                make("first")
            ),
        ),
        ("shared.rs", shared.to_string()),
    ];
    let files: Vec<_> = files
        .iter()
        .map(|(name, text)| (*name, text.as_str()))
        .collect();
    let expected = [
        "main.rs crate::main",
        "shared.rs crate::shared::both",
        "shared.rs crate::shared::first",
        "shared.rs crate::shared::other",
        "shared.rs crate::shared::own",
    ];
    assert_eq!(made(&files), names(&expected));
}

#[test]
fn a_call_that_is_not_expanded_says_why() {
    let lib = r#"
macro_rules! one { (a) => {} }
one! { b }
macro_rules! broken { ($x) => {} }
broken! { 1 }
macro_rules! no_items { () => { 1 + 1 } }
no_items! {}
macro_rules! endless { ($($t:tt)*) => { endless! { $($t)* } } }
endless! {}
macro_rules! doubling { ($($t:tt)*) => { doubling! { $($t)* $($t)* } } }
doubling! { a }
struct S;
impl S { no_items! {} }
trait T { no_items! {} }
const _: () = { #[wasm_bindgen] extern "C" {} };
#[macro_use] mod absent;
one! { a }
"#;
    let other = "one! { a }\n";
    let graph = parse("2021", &[("lib.rs", lib), ("other.rs", other)]).expect("parses");
    let calls = graph.macro_calls().iter();
    let mut gaps: Vec<_> = calls
        .filter_map(|call| {
            let name = call.path.join("::");
            let kind = match &call.outcome {
                CallOutcome::Expanded => return None,
                CallOutcome::ExpandedUnsure => "not sure",
                CallOutcome::Gap(CallGap::Definition(_)) => "definition",
                CallOutcome::Gap(CallGap::Call(_)) => "call",
                CallOutcome::Gap(CallGap::Items(_)) => "items",
                CallOutcome::Gap(CallGap::NotFound) => "not found",
                CallOutcome::Gap(CallGap::TooDeep(128)) => "too deep",
                CallOutcome::Gap(CallGap::TooLarge(_)) => "too large",
                other => panic!("{name}: {other:?}"),
            };
            Some(format!("{name}: {kind}"))
        })
        .collect();
    gaps.sort();
    let expected = [
        "broken: definition",
        "doubling: too large",
        "endless: too deep",
        "no_items: items",
        "no_items: items",
        "no_items: items",
        "one: call",
        "one: not sure",
        "wasm_bindgen: not found",
    ];
    assert_eq!(gaps, expected);
}

/// rustc refuses the definition too: an expression could take the `+`.
#[test]
fn a_macro_with_a_wrong_matcher_is_not_expanded() {
    let lib = "macro_rules! sum { ($a:expr + $b:expr) => { fn wrong() {} } }\nsum! { 1 + 2 }\n";
    let graph = parse("2021", &[("lib.rs", lib)]).expect("parses");
    let reason = "`$a` has the kind Expr2021, which `+` must not follow";
    let gap = CallOutcome::Gap(CallGap::Definition(reason.to_string()));
    let outcomes: Vec<_> = graph
        .macro_calls()
        .iter()
        .map(|call| &call.outcome)
        .collect();
    assert_eq!(outcomes, [&gap]);
    assert!(functions(&graph).is_empty());
}

/// `c"x"` is one token only since edition 2021, and `syn` 1 stops the program at it. What is given to a macro is no Rust
/// yet, and rustc reads two tokens there.
#[test]
fn a_c_string_is_an_error_in_edition_2015() {
    let wrong = [
        "fn f() { g(c\"x\"); }",
        "fn f() { if !(g(cr#\"x\"#)) {} }",
        "fn f(a: bool) { if !a { g(c\"x\"); } }",
        "const C: &'static T = c\"x\";",
        "#![doc = c\"x\"]",
        // Only `syn` 2 reads the function, and it would take the string too
        "fn f<'a>() -> impl Send + use<'a> { c\"x\" }",
    ];
    for line in wrong {
        let error = parse("2015", &[("lib.rs", &format!("\n{line}\n"))]).expect_err(line);
        let error = error.to_string();
        assert!(error.contains("needs edition 2021 or later"), "{error}");
        assert!(error.contains("src/lib.rs:2)"), "{error}");
    }
    let lib = "macro_rules! drop { ($($t:tt)*) => {} }\ndrop!(c\"x\");\n\
        macro_rules! keep { ($t:expr) => { fn f() { $t; } } }\nkeep!(c\"x\");\n";
    let graph = parse("2015", &[("lib.rs", lib)]).expect("parses");
    let outcomes: Vec<_> = graph
        .macro_calls()
        .iter()
        .map(|call| &call.outcome)
        .collect();
    assert_eq!(outcomes[0], &CallOutcome::Expanded);
    let CallOutcome::Gap(CallGap::Items(reason)) = outcomes[1] else {
        panic!("{outcomes:?}");
    };
    assert!(reason.contains("needs edition 2021 or later"), "{reason}");
}

/// The stable rustc refuses the definition, though the call needs only its first rule.
#[test]
fn a_macro_with_unstable_syntax_is_not_expanded() {
    let rules = [
        (
            "($($i:ident)*) => { const N: usize = ${count($i)}; }",
            "`${count($i)}`",
        ),
        (
            "($i:ident) => { macro_rules! inner { ($$x:ident) => {} } }",
            "`$$`",
        ),
        ("($g:guard) => {}", "`$g:guard`"),
        ("attr() () => {}", "a rule `attr`"),
        ("derive() () => {}", "a rule `derive`"),
    ];
    for (rule, named) in rules {
        let lib = format!("macro_rules! m {{ () => {{ fn wrong() {{}} }}; {rule} }}\nm! {{}}\n");
        let graph = parse("2021", &[("lib.rs", &lib)]).expect("parses");
        let reason = format!("{named} in a definition is unstable");
        let gap = CallOutcome::Gap(CallGap::Definition(reason));
        let outcomes: Vec<_> = graph
            .macro_calls()
            .iter()
            .map(|call| &call.outcome)
            .collect();
        assert_eq!(outcomes, [&gap]);
        assert!(functions(&graph).is_empty());
    }
}

/// The names of the functions, and the calls that have an outcome of this kind.
pub(super) fn made_with(
    files: &[(&str, &str)],
    outcome: CallOutcome,
) -> (BTreeSet<String>, Vec<String>) {
    let graph = parse("2021", files).expect("parses");
    let calls = graph.macro_calls().iter();
    let calls = calls.filter(|call| call.outcome == outcome);
    let mut calls: Vec<_> = calls.map(|call| call.path.join("::")).collect();
    calls.sort();
    (functions(&graph), calls)
}

/// The names of the functions, if each call is expanded without a doubt.
pub(super) fn made(files: &[(&str, &str)]) -> BTreeSet<String> {
    let graph = parse("2021", files).expect("parses");
    let gaps: Vec<_> = outcomes(&graph)
        .into_iter()
        .filter(|(_, gap)| gap.is_some())
        .collect();
    assert_eq!(gaps, []);
    functions(&graph)
}

pub(super) fn makes(name: &str, function: &str) -> String {
    format!("macro_rules! {name} {{ () => {{ fn {function}() {{}} }} }}\n")
}

/// `tests/common` is an ordinary layout: each test program has macros of its own above the shared file.
#[test]
fn a_shared_file_gives_each_target_its_own_macros_back() {
    let test = |name: &str| {
        let own = makes(&format!("only_{name}"), &format!("only_{name}"));
        let calls = format!("kind! {{}}\nonly_{name}! {{}}\nshared! {{}}\n");
        format!(
            "{}{own}#[macro_use] mod common;\n{calls}",
            makes("kind", name)
        )
    };
    let files = [
        ("lib.rs", ""),
        ("../tests/a.rs", &test("a")),
        ("../tests/b.rs", &test("b")),
        ("../tests/common/mod.rs", &makes("shared", "shared")),
    ];
    let expected = [
        "a.rs crate::a",
        "a.rs crate::only_a",
        "a.rs crate::shared",
        "b.rs crate::b",
        "b.rs crate::only_b",
        "b.rs crate::shared",
    ];
    assert_eq!(made(&files), names(&expected));
}

#[test]
fn a_file_below_a_shared_one_has_the_macros_of_each_target() {
    let files = [
        ("lib.rs", &*format!("{}mod a;\n", makes("make", "from_lib"))),
        (
            "main.rs",
            &format!("{}mod a;\nfn main() {{}}\n", makes("make", "from_main")),
        ),
        ("a.rs", "mod b;\n"),
        ("a/b.rs", "make! {}\n"),
    ];
    let expected = [
        "b.rs crate::a::b::from_lib",
        "b.rs crate::a::b::from_main",
        "main.rs crate::main",
    ];
    assert_eq!(made(&files), names(&expected));
}

#[test]
fn a_file_with_two_places_in_a_target_has_the_macros_of_each() {
    let lib = [
        makes("make", "real"),
        format!("#[cfg(test)] {}", makes("make", "fake")),
        "#[cfg(test)] #[path = \"x.rs\"] mod x_test;\nmod x;\n".to_string(),
    ];
    let files = [("lib.rs", &*lib.concat()), ("x.rs", "make! {}\n")];
    let expected = ["x.rs crate::x::real", "x.rs crate::x_test::fake"];
    assert_eq!(made(&files), names(&expected));
}

/// Checked with `rustc -Zunpretty=expanded`, with and without `--cfg test`.
#[test]
fn each_build_has_its_own_definitions() {
    let (real, fake) = (makes("make", "real"), makes("make", "fake"));
    let fakes = format!("{real}#[cfg(test)] #[macro_use] mod fakes;\nmake! {{}}\n");
    let nested = format!("{real}#[cfg(test)] {fake}#[cfg(test)] mod t {{ mod x; }}\n");
    let by_file = format!("{real}#[cfg(test)] {fake}mod t;\n");
    let either = format!(
        "#[cfg(test)] {fake}#[cfg(not(test))] {real}make! {{}}\n#[cfg(test)] mod t {{ make! {{}} }}\n"
    );
    let cases: [(&[(&str, &str)], &[&str]); 4] = [
        (
            &[("lib.rs", &fakes), ("fakes.rs", &fake)],
            &["lib.rs crate::real"],
        ),
        (
            &[("lib.rs", &nested), ("t/x.rs", "make! {}\n")],
            &["x.rs crate::t::x::fake"],
        ),
        (
            &[
                ("lib.rs", &by_file),
                ("t.rs", "#![cfg(test)]\nmod y;\n"),
                ("t/y.rs", "make! {}\n"),
            ],
            &["y.rs crate::t::y::fake"],
        ),
        (
            &[("lib.rs", &either)],
            &["lib.rs crate::real", "lib.rs crate::t::fake"],
        ),
    ];
    for (files, expected) in cases {
        let graph = parse("2021", files).expect("parses");
        assert_eq!(functions(&graph), names(expected), "{files:?}");
    }
}

/// The graph has the items of a file that no build has. `tests/async_send_sync.rs` of tokio is one.
#[test]
fn a_file_without_a_build_has_its_own_macros() {
    let file = format!(
        "#![cfg(feature = \"off\")]\n{}make! {{}}\n",
        makes("make", "made")
    );
    let files = [("lib.rs", ""), ("../tests/a.rs", &*file)];
    let graph = parse("2021", &files).expect("parses");
    assert_eq!(functions(&graph), names(&["a.rs crate::made"]));
}

#[test]
fn a_definition_in_a_block_ends_with_the_block() {
    let fake = makes("make", "fake");
    for item in [
        "struct Q([u8; { BODY 3 }]);",
        "union Q { a: [u8; { BODY 3 }] }",
        "enum E { A = { BODY 3 } }",
        "type A = [u8; { BODY 3 }];",
        "static A: u8 = { BODY 3 };",
        "fn q(_: [u8; { BODY 3 }]) {}",
    ] {
        let item = item.replace("BODY", &fake);
        let lib = format!("{}{item}\nmake! {{}}\n", makes("make", "real"));
        for edition in ["2015", "2021"] {
            let graph = parse(edition, &[("lib.rs", &lib)]).expect("parses");
            let functions = functions(&graph);
            assert!(
                functions.contains("lib.rs crate::real"),
                "{edition} {item}: {functions:?}"
            );
        }
    }
}

/// Only the file that names the absent one goes on without it.
#[test]
fn a_file_above_an_absent_one_waits_for_the_file_between() {
    let lib = format!(
        "{}#[macro_use] mod macros;\nmake! {{}}\n",
        makes("make", "old")
    );
    let macros = format!("#[macro_use] mod absent;\n{}", makes("make", "new"));
    let files = [("lib.rs", &*lib), ("macros.rs", &macros)];
    let (functions, unsure) = made_with(&files, CallOutcome::ExpandedUnsure);
    assert_eq!(functions, names(&["lib.rs crate::new"]));
    // It is defined below what could not be read.
    assert!(unsure.is_empty(), "{unsure:?}");
}

/// The rest of `x.rs` is the same for both `mod` lines, but only one of them has its `cfg(test)` macro.
#[test]
fn a_definition_in_the_file_can_count_for_one_of_two_lines() {
    let file = format!(
        "{}#[cfg(test)] {}make! {{}}\n",
        makes("make", "real"),
        makes("make", "fake")
    );
    let lib = "#[cfg(test)] #[path = \"x.rs\"] mod x_test;\nmod x;\n";
    let files = [("lib.rs", lib), ("x.rs", &file)];
    let expected = ["x.rs crate::x::real", "x.rs crate::x_test::fake"];
    assert_eq!(made(&files), names(&expected));
}

#[test]
fn what_follows_from_a_call_is_that_of_the_target() {
    let def = |name: &str| {
        format!(
            "macro_rules! def {{ () => {{ {} }} }}\n",
            makes("make", name)
        )
    };
    let lib = format!("{}mod a;\n", def("from_lib"));
    let main = format!("{}mod a;\nfn main() {{}}\n", def("from_main"));
    let a = format!(
        "def! {{}}\nmake! {{}}\nmod b;\n{}own! {{}}\n",
        makes("own", "own")
    );
    let files = [
        ("lib.rs", &*lib),
        ("main.rs", &main),
        ("a.rs", &a),
        ("a/b.rs", "make! {}\n"),
    ];
    let expected = [
        "a.rs crate::a::from_lib",
        "a.rs crate::a::from_main",
        "a.rs crate::a::own",
        "b.rs crate::a::b::from_lib",
        "b.rs crate::a::b::from_main",
        "main.rs crate::main",
    ];
    assert_eq!(made(&files), names(&expected));
}

/// The file `x.rs` is the module only for the library, so its macros are there only for the library.
#[test]
fn a_target_does_not_have_what_a_call_makes_for_another_one() {
    let lib = "macro_rules! on { ($($t:tt)*) => { $($t)* } }\nmod a;\n";
    let main = format!(
        "macro_rules! on {{ ($($t:tt)*) => {{ {} }} }}\nmod a;\nfn main() {{}}\n",
        makes("make", "from_main")
    );
    let files = [
        ("lib.rs", lib),
        ("main.rs", &main),
        ("a.rs", "on! { #[macro_use] mod x; }\nmake! {}\n"),
        ("a/x.rs", &makes("make", "from_x")),
    ];
    let expected = [
        "a.rs crate::a::from_main",
        "a.rs crate::a::from_x",
        "main.rs crate::main",
    ];
    assert_eq!(made(&files), names(&expected));
}

/// The first one keeps or drops the item, and ploke does not know which.
#[test]
fn a_definition_under_an_attribute_macro_is_not_sure() {
    let new = makes("make", "new");
    let old = makes("make", "old");
    let lib = format!(
        "#[rustversion::since(1.40)] {new}#[rustversion::before(1.40)] {old}make! {{}}\n{}own! {{}}\n",
        makes("own", "own")
    );
    for edition in ["2015", "2021"] {
        let graph = parse(edition, &[("lib.rs", &lib)]).expect("parses");
        let calls = graph.macro_calls().iter();
        let outcomes: Vec<_> = calls.map(|call| (&*call.path[0], &call.outcome)).collect();
        // The package `rustversion` is not in the manifest.
        let attribute = ("rustversion", &CallOutcome::Gap(CallGap::NotFound));
        let expected = [
            attribute,
            attribute,
            ("make", &CallOutcome::ExpandedUnsure),
            ("own", &CallOutcome::Expanded),
        ];
        assert_eq!(outcomes, expected, "{edition}");
    }
}

#[test]
fn what_follows_from_a_call_that_is_not_sure_is_not_sure() {
    let lib = format!(
        "macro_rules! def {{ () => {{ {}make! {{}} }} }}\n{}\
         #[macro_use] #[path = \"../../outside.rs\"] mod gone;\n\
         def! {{}}\nmod m {{ make! {{}} }}\n{}own! {{}}\n",
        makes("make", "made"),
        "",
        makes("own", "own")
    );
    let (_, unsure) = made_with(&[("lib.rs", &lib)], CallOutcome::ExpandedUnsure);
    assert_eq!(unsure, ["def", "make", "make"]);
}

/// One program has another `make`, and only the last one is not sure.
#[test]
fn a_doubt_of_one_program_is_not_one_of_the_others() {
    let same = "#[path = \"../macros.rs\"] #[macro_use] mod macros;\n";
    let end = "#[path = \"../a.rs\"] mod a;\nfn main() {}\n";
    let other = makes("make", "other");
    let gone = "#[macro_use] #[path = \"../../../outside.rs\"] mod gone;\n";
    let files = [
        ("lib.rs", ""),
        ("bin/b1.rs", &*format!("{same}{end}")),
        ("bin/b2.rs", &format!("{same}{other}{end}")),
        ("bin/b3.rs", &format!("{same}{gone}{end}")),
        ("macros.rs", &makes("make", "made")),
        ("a.rs", "make! {}\n"),
    ];
    let (functions, unsure) = made_with(&files, CallOutcome::ExpandedUnsure);
    assert_eq!(unsure, ["make"]);
    let expected = [
        "a.rs crate::a::made",
        "a.rs crate::a::other",
        "b1.rs crate::main",
        "b2.rs crate::main",
        "b3.rs crate::main",
    ];
    assert_eq!(functions, names(&expected));
}

#[test]
fn a_target_does_not_follow_a_mod_line_that_it_does_not_have() {
    let files = [
        (
            "lib.rs",
            &*format!("{}mod shared;\n", makes("make", "made")),
        ),
        ("shared.rs", "#[cfg(not(test))] #[path = \"y.rs\"] mod y;\n"),
        ("y.rs", "make! {}\n"),
        (
            "../tests/a.rs",
            "#[path = \"../src/shared.rs\"] mod shared;\n",
        ),
    ];
    let graph = parse("2021", &files).expect("parses");
    assert_eq!(functions(&graph), names(&["y.rs crate::shared::y::made"]));
    let calls = outcomes(&graph).into_iter().map(|(_, gap)| gap);
    assert_eq!(calls.collect::<Vec<_>>(), [None, Some(CallGap::NotFound)]);
}

#[test]
fn a_renamed_item_can_stand_next_to_the_other_one_in_a_call() {
    let two = "fn foo() {} #[rename::with(b)] fn foo() {}";
    for (rule, call) in [
        (two.to_string(), "impl S { m! {} }"),
        (format!("impl S {{ {two} }}"), "m! {}"),
        (format!("trait T {{ {two} }}"), "m! {}"),
    ] {
        let lib = format!("struct S;\nmacro_rules! m {{ () => {{ {rule} }} }}\n{call}\n");
        for edition in ["2015", "2021"] {
            let graph = parse(edition, &[("lib.rs", &lib)]).expect(&lib);
            let renamed = ("rename::with".to_string(), Some(CallGap::NotFound));
            let expected = [("m".to_string(), None), renamed];
            assert_eq!(outcomes(&graph), expected, "{edition} {lib}");
        }
    }
}

#[test]
fn the_bounds_of_a_type_stay_with_it_if_another_one_is_left_out() {
    let types =
        "#[rename::with(a)] type Foo: Clone; #[rename::with(b)] type Foo: Send; type Bar: Copy;";
    let lib = format!(
        "macro_rules! m {{ () => {{ {types} }} }}\ntrait T {{ type Zero: Sync; m! {{}} }}\n"
    );
    for edition in ["2015", "2021"] {
        let graph = parse(edition, &[("lib.rs", &lib)]).expect("parses");
        let node = &graph.traits()[0];
        let bounds = node.associated_type_bounds.iter();
        let bounds: Vec<_> = bounds
            .map(|bound| {
                let index = bound.associated_type_index;
                (&*bound.associated_type_name, &*node.assoc_types[index].name)
            })
            .collect();
        let expected = [("Zero", "Zero"), ("Foo", "Foo"), ("Bar", "Bar")];
        assert_eq!(bounds, expected, "{edition}");
    }
}

#[test]
fn a_target_with_an_unread_file_is_not_sure() {
    let same = "#[macro_use] mod macros;\n";
    let files = [
        ("lib.rs", &*format!("{same}mod a;\n")),
        (
            "main.rs",
            &format!("{same}#[macro_use] mod gone;\nmod a;\nfn main() {{}}\n"),
        ),
        ("macros.rs", &makes("make", "made")),
        ("a.rs", "make! {}\n"),
    ];
    let (_, unsure) = made_with(&files, CallOutcome::ExpandedUnsure);
    assert_eq!(unsure, ["make"]);
}

/// `cfg(test)` holds in the files of `tests/`, so they do not have this call.
#[test]
fn a_call_that_a_target_does_not_have_is_the_same_for_it() {
    let shared = "#[cfg(not(test))] make! {}\n";
    let files = [
        (
            "lib.rs",
            &*format!("{}mod shared;\n", makes("make", "made")),
        ),
        (
            "../tests/a.rs",
            "#[path = \"../src/shared.rs\"] mod shared;\n",
        ),
        ("shared.rs", shared),
    ];
    let graph = parse("2021", &files).expect("parses");
    assert_eq!(functions(&graph), names(&["shared.rs crate::shared::made"]));
    let calls = outcomes(&graph).into_iter().map(|(_, gap)| gap);
    assert_eq!(calls.collect::<Vec<_>>(), [None, Some(CallGap::NotFound)]);
}

#[test]
fn files_outside_src_open_whatever_the_path_of_the_package_looks_like() {
    let lib = "#[path = \"../extra/e.rs\"] mod e;\nmake! {}\n#[macro_use] #[path = \"../extra/f.rs\"] mod f;\nmake2! {}\n";
    let e = format!("#![macro_use]\n{}", makes("make", "one"));
    let files = [
        ("lib.rs", lib),
        ("../extra/e.rs", &e),
        ("../extra/f.rs", &makes("make2", "two")),
    ];
    for below in ["", "src/.."] {
        let graph = parse_at(below, "2021", &files).expect("parses");
        let expected = ["lib.rs crate::one", "lib.rs crate::two"];
        assert_eq!(functions(&graph), names(&expected), "{below}");
    }
}

/// `rustversion` stands on calls like this. Only one of the two is there, and ploke does not know which.
#[test]
fn a_call_under_an_attribute_macro_is_a_gap() {
    let lib = format!(
        "{}#[rustversion::before(1.61)] make! {{}}\n#[rustversion::since(1.61)] make! {{}}\n#[rustfmt::skip] own! {{}}\n",
        makes("own", "own") + makes("make", "made").as_str()
    );
    for edition in ["2015", "2021"] {
        let graph = parse(edition, &[("lib.rs", &lib)]).expect("parses");
        assert_eq!(
            functions(&graph),
            names(&["lib.rs crate::own"]),
            "{edition}"
        );
        let gap = |name: &str| (format!("rustversion::{name}"), Some(CallGap::NotFound));
        let expected = [("own".to_string(), None), gap("before"), gap("since")];
        assert_eq!(outcomes(&graph), expected, "{edition}");
    }
}

/// Like [`an_item_that_an_attribute_macro_renames_can_be_made_twice`], wherever an item can stand.
#[test]
fn a_renamed_item_can_be_made_after_a_written_one() {
    for (before, item) in [
        ("impl S {", "fn foo() {}"),
        ("impl S {", "const FOO: u8 = 1;"),
        ("trait T {", "fn foo();"),
        ("trait T {", "type Foo;"),
        ("extern \"C\" {", "fn foo();"),
        ("extern \"C\" {", "static FOO: u8;"),
        ("mod m {", "fn foo() {}"),
        ("mod m {", "struct Foo;"),
    ] {
        let lib = format!(
            "struct S;\nmacro_rules! m {{ ($n:ident) => {{ #[rename::with($n)] {item} }} }}\n\
             {before} {item} m! {{ a }} m! {{ b }} }}\n"
        );
        for edition in ["2015", "2021"] {
            let graph = parse(edition, &[("lib.rs", &lib)]).expect(&lib);
            let renamed = ("rename::with".to_string(), Some(CallGap::NotFound));
            let expected = [
                ("m".to_string(), None),
                ("m".to_string(), None),
                renamed.clone(),
                renamed,
            ];
            assert_eq!(outcomes(&graph), expected, "{edition} {item}");
        }
    }
}

/// A `#[macro_use]` file that ploke does not find can give a name from above it another meaning. A call that is
/// not expanded cannot: rustc refuses that as ambiguous (E0659).
#[test]
fn a_call_below_an_unread_file_is_not_sure() {
    let cases: [(&str, &[&str]); 3] = [
        (
            "#[macro_use] #[path = \"../../outside.rs\"] mod macros;",
            &["make"],
        ),
        ("include!(\"defs.in\");", &[]),
        ("other_crate::define! {}", &[]),
    ];
    for (unread, not_sure) in cases {
        let lib = [
            makes("make", "old"),
            "mod above { make! {} }\nmod inside { ".to_string(),
            unread.replace("../../", "../../../"),
            " }\nmod after { make! {} }\n".to_string(),
            format!("mod below {{ {unread}\nmake! {{}}\n"),
            makes("own", "own"),
            "own! {} }\n".to_string(),
        ];
        let lib = lib.concat();
        let (functions, unsure) = made_with(&[("lib.rs", &lib)], CallOutcome::ExpandedUnsure);
        let expected = [
            "lib.rs crate::above::old",
            "lib.rs crate::after::old",
            "lib.rs crate::below::old",
            "lib.rs crate::below::own",
        ];
        assert_eq!(functions, names(&expected), "{unread}");
        // `mod inside` with `#[macro_use]` keeps nothing, since the `mod` around it has none.
        assert_eq!(unsure, not_sure, "{unread}");
    }
}

#[test]
fn a_raw_name_is_the_same_name() {
    let lib = [
        makes("make", "old"),
        makes("r#make", "new"),
        "make! {}\nmod m { r#make! {} }\n".to_string(),
    ];
    for edition in ["2015", "2021"] {
        let graph = parse(edition, &[("lib.rs", &lib.concat())]).expect("parses");
        let expected = ["lib.rs crate::m::new", "lib.rs crate::new"];
        assert_eq!(functions(&graph), names(&expected), "{edition}");
    }
}

/// `xml-rs` does this.
#[test]
fn a_file_can_say_itself_that_it_keeps_its_macros() {
    let macros = format!("#![macro_use]\n{}", makes("make", "made"));
    let files = [
        ("lib.rs", "mod macros;\nmake! {}\n"),
        ("macros.rs", &*macros),
    ];
    for edition in ["2015", "2021"] {
        let graph = parse(edition, &files).expect("parses");
        assert_eq!(
            functions(&graph),
            names(&["lib.rs crate::made"]),
            "{edition}"
        );
    }
}

/// An edit replaces all bytes of an item, so no two items may have the same ones.
#[test]
fn items_that_share_bytes_are_made() {
    let lib = r#"
macro_rules! two { (#[$a:meta] $i:item) => { mod a { #[$a] $i } mod b { $i } } }
two! { #[inline] fn both() {} }
macro_rules! nested { ($($t:tt)*) => { impl Lamp { pass! { $($t)* } } } }
macro_rules! pass { ($($t:tt)*) => { $($t)* } }
nested! { fn inside(&self) {} }
pass! { impl Lamp { fn whole(&self) {} } }
struct Lamp;
"#;
    let graph = parse("2021", &[("lib.rs", lib)]).expect("parses");
    let expected = [
        "both: made",
        "impl: impl Lamp { fn whole(&self) {} }",
        "impl: made",
        "inside: fn inside(&self) {}",
        "whole: fn whole(&self) {}",
    ];
    assert_eq!(texts(&graph.graph, lib), names(&expected));
}

/// Each target takes one of the two `mod` lines out, so in each of them the files have an order.
#[test]
fn files_that_lead_to_each_other_in_different_targets_are_expanded() {
    let choice = |on: &str, off: &str| {
        format!(
            "macro_rules! {on} {{ ($($t:tt)*) => {{ $($t)* }} }}\nmacro_rules! {off} {{ ($($t:tt)*) => {{}} }}\n"
        )
    };
    let lib = choice("in_f", "in_g") + "#[macro_use] mod f;\n";
    let main = choice("in_g", "in_f") + "#[macro_use] mod g;\nfn main() {}\n";
    let f = "in_f! { #[macro_use] #[path = \"g.rs\"] mod g; }\nmacro_rules! ff { () => { fn ff() {} } }\nff! {}\n";
    let g = "in_g! { #[macro_use] #[path = \"f.rs\"] mod f; }\nmacro_rules! gg { () => { fn gg() {} } }\ngg! {}\n";
    let files = [
        ("lib.rs", &*lib),
        ("main.rs", &main),
        ("f.rs", f),
        ("g.rs", g),
    ];
    let expected = [
        "f.rs crate::f::ff",
        "f.rs crate::g::f::ff",
        "g.rs crate::f::g::gg",
        "g.rs crate::g::gg",
        "main.rs crate::main",
    ];
    assert_eq!(made(&files), names(&expected));
}
