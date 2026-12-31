//! What is in a file whose own `#![cfg(..)]` is false exists for no build. ploke keeps it, so no code outside may be led there
//! for certain, and it may not hide what rustc takes. rustc 1.101 says for each program here what the calls run.

use ploke_core::Answer;
use syn_parser::{
    parser::{bodies::UseKind, graph::GraphAccess, nodes::AnyNodeId},
    resolve::type_resolution_v2::bodies::{LeadTo, resolve_types_and_bodies},
};

use super::impls_of_type::parse_files;

/// Each call of what has docs in the function `ask`: the docs of the only thing that it can run, or `?` if it is open.
fn calls(lib: &str, files: &[(&str, &str)]) -> Vec<String> {
    let (graph, trees) = parse_files(lib, files);
    let mut docs: Vec<(AnyNodeId, &str)> = Vec::new();
    let mut add = |id: AnyNodeId, text: &Option<String>| {
        let text = text.as_deref().unwrap_or("no docs").trim();
        docs.push((id, text.to_string().leak()));
    };
    for node in graph.functions() {
        add(node.id.into(), &node.docstring);
    }
    let of_impls = graph.impls().iter().flat_map(|node| &node.methods);
    let of_traits = graph.traits().iter().flat_map(|node| &node.methods);
    for node in of_impls.chain(of_traits) {
        add(node.id.into(), &node.docstring);
    }
    let bodies = resolve_types_and_bodies(&graph, &trees).expect("bodies").1;
    let ask = graph.functions().iter().find(|node| node.name == "ask");
    let ask = AnyNodeId::from(ask.expect("`ask`").id);
    let mut bodies = bodies.bodies.iter();
    let body = bodies.find(|body| AnyNodeId::from(body.owner) == ask);
    let uses = body.expect("a body").uses.iter();
    let uses = uses.filter(|one| matches!(one.kind, UseKind::Call | UseKind::MethodCall));
    let says = uses.map(|one| match &one.leads {
        Answer::All(found) => match &found[..] {
            [lead] => match &lead.to {
                LeadTo::Item(id) => {
                    let id = AnyNodeId::from(*id);
                    let own = docs.iter().find(|(own, _)| *own == id);
                    own.expect("docs").1.to_string()
                }
                other => format!("{other:?}"),
            },
            other => format!("{} things", other.len()),
        },
        Answer::AtLeast(_) => "?".to_string(),
    });
    says.collect()
}

/// The same with `off` before `on` and after it, in the text and by the names of the files.
fn both_ways(lib: &str, off: &str, on: &str) -> Vec<String> {
    let off = format!("#![cfg(feature = \"absent\")] {off}");
    let [first, last] = [["a_off", "b_on"], ["d_off", "c_on"]].map(|[of_off, of_on]| {
        let mut lines = [format!("mod {of_off};"), format!("mod {of_on};")];
        lines.sort();
        let files = [
            (format!("{of_off}.rs"), &off[..]),
            (format!("{of_on}.rs"), on),
        ];
        let files = files.each_ref().map(|(name, text)| (&name[..], *text));
        calls(&format!("{} {lib}", lines.concat()), &files)
    });
    assert_eq!(first, last, "the order of the files matters: {lib}");
    first
}

const CUP: &str = "pub struct Cup;";

// Rust takes only one `take` for a type, so the one that is there is meant.
#[test]
fn the_same_impl_for_two_systems() {
    let of = |what: &str| {
        format!(
            "impl crate::Cup {{ /// {what}\n pub fn take(&self) {{}} /// {what}\n pub fn new() {{}} }}"
        )
    };
    let lib = format!("{CUP} pub fn ask(cup: &Cup) {{ cup.take(); Cup::new(); }}");
    assert_eq!(both_ways(&lib, &of("off"), &of("on")), ["on", "on"]);
}

// `Cup<u16>` has another `take`, so for a `Cup<u8>` only the type says which one is meant.
#[test]
fn an_impl_for_some_arguments() {
    let lib = "pub struct Cup<T>(pub T); pub fn ask(cup: &Cup<u8>) { cup.take(); }";
    let on = "impl<T> crate::Cup<T> { /// on\n pub fn take(&self) {} }";
    let off = "impl crate::Cup<u8> { /// off\n pub fn take(&self) {} }";
    assert_eq!(both_ways(lib, off, on), ["on"]);
    let on = "impl crate::Cup<u8> { /// on\n pub fn take(&self) {} }";
    let off = "impl<T> crate::Cup<T> { /// off\n pub fn take(&self) {} }";
    assert_eq!(both_ways(lib, off, on), ["?"]);
}

// A method of the type goes before that of a trait, and one of `Lid` before that of the `Cup` in it.
#[test]
fn what_would_hide_another_method() {
    let on = "impl crate::Fill for crate::Cup { /// on\n fn fill(&self) {} }";
    let off = "impl crate::Cup { /// off\n pub fn fill(&self) {} }";
    let lib = format!(
        "{CUP} pub trait Fill {{ fn fill(&self); }} pub fn ask(cup: &Cup) {{ cup.fill(); }}"
    );
    assert_eq!(both_ways(&lib, off, on), ["?"]);
    assert_eq!(both_ways(&lib, "", on), ["on"]);

    let on = "impl crate::Cup { /// on\n pub fn fill(&self) {} }";
    let off = "impl crate::Lid { /// off\n pub fn fill(&self) {} }";
    let lib = format!(
        "{CUP} pub struct Lid(Cup); impl std::ops::Deref for Lid {{ type Target = Cup; fn deref(&self) -> &Cup {{ &self.0 }} }} pub fn ask(lid: &Lid) {{ lid.fill(); }}"
    );
    assert_eq!(both_ways(&lib, off, on), ["?"]);
    assert_eq!(both_ways(&lib, "", on), ["on"]);
}

// For rustc nothing has `Has`, so `Cup` has only one `show`.
#[test]
fn a_trait_that_only_such_a_file_implements() {
    let lib = format!(
        "{CUP} pub trait Has {{ /// has\n fn show(&self) {{}} }} pub trait Show {{ fn show(&self); }} pub fn ask(cup: &Cup) {{ cup.show(); }}"
    );
    let on = "impl crate::Show for crate::Cup { /// on\n fn show(&self) {} }";
    assert_eq!(
        both_ways(&lib, "impl crate::Has for crate::Cup {}", on),
        ["?"]
    );
    assert_eq!(both_ways(&lib, "", on), ["on"]);
}

#[test]
fn a_module_below_such_a_file() {
    let lib = format!(
        "{CUP} pub trait Fill {{ fn fill(&self); }} pub fn ask(cup: &Cup) {{ cup.fill(); }}"
    );
    let on = "impl crate::Fill for crate::Cup { /// on\n fn fill(&self) {} }";
    let off = "mod below { impl crate::Cup { /// off\n pub fn fill(&self) {} } }";
    assert_eq!(both_ways(&lib, off, on), ["?"]);
    let text = format!("mod extra; {lib} {on}");
    let extra = "#![cfg(feature = \"absent\")] #[path = \"below.rs\"] mod below;";
    let below = "impl crate::Cup { /// off\n pub fn fill(&self) {} }";
    assert_eq!(
        calls(&text, &[("extra.rs", extra), ("below.rs", below)]),
        ["?"]
    );
}

// `extra` is the module that `*` brings in.
#[test]
fn a_name_that_leads_into_such_a_file() {
    let other = "pub mod other { pub mod extra { /// on\n pub fn go() {} pub struct Cup; impl Cup { /// on\n pub fn new() {} } } } pub use other::*;";
    let off = "#![cfg(feature = \"absent\")] /// off\n pub fn go() {} pub struct Cup; impl Cup { /// off\n pub fn new() {} }";
    for (code, wanted) in [
        ("pub fn ask() { extra::go(); extra::Cup::new(); }", 2),
        (
            "use extra::{go as run, Cup as Mug}; pub fn ask() { run(); Mug::new(); }",
            2,
        ),
        ("pub fn ask() { use crate::extra::*; go(); Cup::new(); }", 2),
        (
            "pub mod user { use crate::extra::*; pub fn ask() { go(); } }",
            1,
        ),
    ] {
        for lines in [["mod extra;", other], [other, "mod extra;"]] {
            let lib = format!("{} {code}", lines.concat());
            let found = calls(&lib, &[("extra.rs", off)]);
            assert_eq!(found, vec!["?"; wanted], "{lib}");
        }
    }
    // `std` is the package.
    let off = "#![cfg(feature = \"absent\")] pub mod process { /// off\n pub fn id() {} }";
    let lib = "mod std; pub fn ask() { std::process::id(); }";
    assert_eq!(calls(lib, &[("std.rs", off)]), ["?"]);
}

#[test]
fn a_trait_that_such_a_file_could_have() {
    let lib = "mod extra; pub struct Cup; pub struct Lid(Cup); impl std::ops::Deref for Lid { type Target = Cup; fn deref(&self) -> &Cup { &self.0 } } impl Cup { /// far\n pub fn go(&self) {} } pub mod other { pub mod extra { pub trait Tr { /// on\n fn go(&self) {} } impl Tr for crate::Lid {} } } pub use other::*;";
    let off = "#![cfg(feature = \"absent\")] pub struct Tr;";
    for code in [
        "use extra::Tr; pub fn ask(lid: &Lid) { lid.go(); }",
        "use extra::*; pub fn ask(lid: &Lid) { lid.go(); }",
        "pub fn ask(lid: &Lid) { use crate::extra::Tr; lid.go(); }",
        "pub fn ask(lid: &Lid) { use crate::extra::*; lid.go(); }",
    ] {
        assert_eq!(
            calls(&format!("{lib} {code}"), &[("extra.rs", off)]),
            ["?"],
            "{code}"
        );
    }
}

#[test]
fn a_macro_of_such_a_file_is_not_called() {
    let on = "#[macro_export] macro_rules! make { () => { $crate::on() } }";
    let off = "#![cfg(feature = \"absent\")] #[macro_export] macro_rules! make { () => { $crate::off() } }";
    let items = "/// on\n pub fn on() {} /// off\n pub fn off() {} pub fn ask() { make!(); crate::make!(); }";
    for lines in [
        "#[macro_use] mod on; #[macro_use] mod off;",
        "#[macro_use] mod off; #[macro_use] mod on;",
    ] {
        let found = calls(
            &format!("{lines} {items}"),
            &[("on.rs", on), ("off.rs", off)],
        );
        assert_eq!(found, ["on", "on"], "{lines}");
    }
}

// Nobody compiles it.
#[test]
fn code_in_such_a_file_is_open() {
    let lib = format!(
        "mod extra; {CUP} impl Cup {{ /// on\n pub fn fill(&self) {{}} }} /// on\n pub fn go() {{}}"
    );
    let code = "use crate::{Cup, go}; pub fn ask(cup: &Cup) { cup.fill(); go(); }";
    assert_eq!(calls(&lib, &[("extra.rs", code)]), ["on", "on"]);
    let off = format!("#![cfg(feature = \"absent\")] {code}");
    assert_eq!(calls(&lib, &[("extra.rs", &off)]), ["?", "?"]);
}

// `unix` is true, so the condition says nothing new. Tests are a build too.
#[test]
fn a_condition_that_is_true_changes_nothing() {
    let lib = format!("mod extra; {CUP} pub fn ask(cup: &Cup) {{ cup.fill(); extra::go(); }}");
    let text = "impl crate::Cup { /// on\n pub fn fill(&self) {} } /// on\n pub fn go() {}";
    for condition in [
        "",
        "#![cfg(unix)]",
        "#![cfg(not(feature = \"absent\"))]",
        "#![cfg(test)]",
    ] {
        let found = calls(&lib, &[("extra.rs", &format!("{condition} {text}"))]);
        assert_eq!(found, ["on", "on"], "{condition}");
    }
}

// `sys` of `std`: its own `sync` goes before the one that `*` brings, and a module is no function or macro of that name.
#[test]
fn a_module_behind_a_glob_is_no_other_name() {
    let own = "mod sys { pub use crate::*; pub mod sync { pub struct Lock; impl Lock { /// on\n pub fn new() -> Lock { Lock } /// on\n pub fn take(&self) {} } } }";
    let off = [("sync.rs", "#![cfg(feature = \"absent\")] pub struct Lock;")];
    for (line, ask) in [
        (
            "use crate::sys::sync as locks;",
            "locks::Lock::new().take();",
        ),
        ("use crate::sys::sync;", "sync::Lock::new().take();"),
        ("", "sys::sync::Lock::new().take();"),
    ] {
        let lib = format!(
            "pub mod sync; {own} mod user {{ use crate::sys; {line} pub fn ask() {{ {ask} }} }}"
        );
        assert_eq!(calls(&lib, &off), ["on", "on"], "{line}");
    }
    // Without a `sync` of its own, `sys` can only have the other one. rustc refuses that (E0432).
    let lib = "pub mod sync; mod sys { pub use crate::*; } mod user { use crate::sys::sync as locks; pub fn ask() { locks::take(); } }";
    let off = [(
        "sync.rs",
        "#![cfg(feature = \"absent\")] /// off\n pub fn take() {}",
    )];
    assert_eq!(calls(lib, &off), ["?"]);
}
