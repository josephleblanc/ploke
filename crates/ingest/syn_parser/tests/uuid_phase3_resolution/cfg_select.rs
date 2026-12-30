//! `cfg_select!` stands for the first arm whose condition holds. What rustc 1.101 takes and refuses was tried with each text.

use syn_parser::parser::graph::{GraphAccess, ParsedCodeGraph};
use syn_parser::parser::nodes::{CallGap, CallOutcome};

use super::macro_calls::{functions, names, nodes, outcomes, parse};

fn graph(edition: &str, text: &str) -> ParsedCodeGraph {
    parse(edition, &[("lib.rs", text)]).expect("parses")
}

#[test]
fn the_first_arm_that_holds_is_there_as_if_it_was_written() {
    let taken =
        "/// Docs.\npub struct Lamp { pub on: u8 }\nimpl Lamp { pub fn glow(&self) -> u8 { 1 } }";
    let other = "pub fn wrong() {}";
    let texts = [
        (
            String::new(),
            format!("cfg_select! {{ unix => {{ {taken} }} _ => {{ {other} }} }}"),
        ),
        (
            String::new(),
            format!("cfg_select! {{ windows => {{ {other} }}, unix => {{ {taken} }}, }}"),
        ),
        (
            String::new(),
            format!("cfg_select! {{ windows => {{ {other} }} _ => {{ {taken} }} }}"),
        ),
        (
            String::new(),
            format!("cfg_select! {{ _ => {{ {taken} }} unix => {{ {other} }} }}"),
        ),
        (
            String::new(),
            format!("cfg_select! {{ unix => {{ {taken} }} unix => {{ {other} }} }}"),
        ),
        (
            String::new(),
            format!("cfg_select! {{ false => {{ {other} }} true => {{ {taken} }} }}"),
        ),
        (
            String::new(),
            format!(
                "cfg_select! {{ feature = \"x\" => {{ {other} }} all(unix, not(windows)) => {{ {taken} }} }}"
            ),
        ),
        (
            String::new(),
            format!("core::cfg_select! {{ unix => {{ {taken} }} _ => {{}} }}"),
        ),
        (
            "use std::cfg_select as pick;".to_string(),
            format!("pick! {{ unix => {{ {taken} }} _ => {{}} }}"),
        ),
        (
            format!(
                "macro_rules! m {{ ($c:meta) => {{ cfg_select! {{ $c => {{ {taken} }} _ => {{}} }} }} }}"
            ),
            "m!(unix);".to_string(),
        ),
        (
            format!("macro_rules! all {{ () => {{ {taken} }} }}"),
            format!("cfg_select! {{ unix => all! {{}}, _ => {{ {other} }} }}"),
        ),
    ];
    for edition in ["2015", "2024"] {
        for (before, call) in &texts {
            // `core` and `std` are no names in a 2015 `use` or path without `extern crate`.
            if edition == "2015" && (call.starts_with("core") || before.starts_with("use")) {
                continue;
            }
            let text = format!("{before}\n{call}");
            let found = graph(edition, &text);
            let expected = graph(edition, &format!("{before}\n{taken}"));
            assert_eq!(nodes(&found), nodes(&expected), "{edition}: {text}");
            assert!(
                outcomes(&found).iter().all(|(_, gap)| gap.is_none()),
                "{edition}: {text}"
            );
        }
    }
}

#[test]
fn an_arm_can_have_modules_macros_and_the_items_of_an_impl() {
    let text = "cfg_select! { unix => { #[macro_use] mod inner { macro_rules! make { () => { pub fn made() {} } } pub fn deep() {} } } _ => { mod nofile; } }\n\
         make! {}\n\
         pub struct Lamp;\n\
         impl Lamp { cfg_select! { unix => { pub fn on(&self) {} } _ => { pub fn off(&self) {} } } }\n\
         pub trait Glow { cfg_select! { windows => { fn dim(); } _ => { fn bright(); } } }\n\
         extern \"C\" { cfg_select! { unix => { pub fn getpid() -> i32; } _ => {} } }";
    let graph = graph("2021", text);
    assert_eq!(
        functions(&graph),
        names(&[
            "lib.rs crate::inner::deep",
            "lib.rs crate::made",
            "lib.rs crate::getpid"
        ])
    );
    let methods = graph.impls().iter().flat_map(|node| &node.methods);
    let of_traits = graph.traits().iter().flat_map(|node| &node.methods);
    let methods: Vec<_> = methods.chain(of_traits).map(|node| &node.name).collect();
    assert_eq!(methods, ["on", "bright"]);
}

#[test]
fn a_type_can_be_chosen() {
    for text in [
        "pub type Id = cfg_select! { unix => { u8 } _ => { u16 } };",
        "pub type Id = cfg_select! { windows => u16, _ => u8 };",
    ] {
        let expected = graph("2021", "pub type Id = u8;");
        assert_eq!(nodes(&graph("2021", text)), nodes(&expected), "{text}");
    }
}

/// The graph has what a test build has as well, each item with its condition.
#[test]
fn a_test_build_can_take_another_arm() {
    let text = "cfg_select! { test => { pub fn slow() {} } unix => { pub fn fast() {} } _ => { pub fn wrong() {} } }";
    let found = graph("2021", text);
    let conditions = |name: &str| {
        let node = found.functions().iter().find(|node| node.name == name);
        node.map(|node| node.cfgs.clone())
    };
    assert_eq!(conditions("slow"), Some(vec!["test".to_string()]));
    assert_eq!(conditions("fast"), Some(vec!["not (test)".to_string()]));
    assert_eq!(conditions("wrong"), None);
}

#[test]
fn a_macro_of_the_same_name_is_not_this_one() {
    let text = "macro_rules! cfg_select { ($($t:tt)*) => { pub fn mine() {} } }\ncfg_select! { windows => { pub fn wrong() {} } }";
    let graph = graph("2021", text);
    assert_eq!(functions(&graph), names(&["lib.rs crate::mine"]));
}

/// rustc refuses each of these.
#[test]
fn what_rustc_refuses_is_not_expanded() {
    for (arms, why) in [
        ("windows => { fn a() {} }", "no condition of it holds"),
        ("", "no condition of it holds"),
        (
            "#[allow(unused)] unix => { fn a() {} }",
            "attributes cannot stand on an arm",
        ),
        ("unix => fn a() {} _ => {}", "expected"),
        ("unix => a!{} _ => {}", "expected `,`"),
        ("unix { fn a() {} }", "expected `=>`"),
        ("=> { fn a() {} }", "expected a condition"),
        ("a b => { fn a() {} }", "unsupported condition"),
    ] {
        let graph = graph(
            "2021",
            &format!("cfg_select! {{ {arms} }}\npub fn kept() {{}}"),
        );
        assert_eq!(functions(&graph), names(&["lib.rs crate::kept"]), "{arms}");
        let outcome = &graph.macro_calls()[0].outcome;
        let CallOutcome::Gap(CallGap::Call(error)) = outcome else {
            panic!("{arms}: {outcome:?}");
        };
        assert!(error.contains(why), "{arms}: {error}");
    }
}

#[test]
fn an_include_can_have_another_name() {
    let text = "use std::include as bring;\nbring!(\"more.in\");";
    let files = [("lib.rs", text), ("more.in", "pub fn brought() {}")];
    let graph = parse("2021", &files).expect("parses");
    assert_eq!(functions(&graph), names(&["lib.rs crate::brought"]));
}
