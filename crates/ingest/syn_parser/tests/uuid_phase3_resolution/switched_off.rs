//! What is in a file whose own `#![cfg(..)]` is false exists for no build. ploke keeps it, but nothing outside gets a name or an
//! impl from there. rustc 1.101 says for each program here what the calls run.

use ploke_core::Answer;
use syn_parser::{
    parser::{bodies::UseKind, graph::GraphAccess, nodes::AnyNodeId},
    resolve::type_resolution_v2::bodies::{How, LeadTo, resolve_types_and_bodies},
};

use super::impls_of_type::parse_files;

/// Each call of what has docs in the function `ask`: the docs of the only thing that it can run, or `?` if it is open. `any`
/// stands before an item of a trait that is meant together with those of all impls.
pub(super) fn calls(lib: &str, files: &[(&str, &str)]) -> Vec<String> {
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
    let functions = graph.functions().iter();
    let functions = functions.map(|node| (&node.name, AnyNodeId::from(node.id)));
    let methods = graph.impls().iter().flat_map(|node| &node.methods);
    let methods = methods.map(|node| (&node.name, AnyNodeId::from(node.id)));
    let ask = functions.chain(methods).find(|(name, _)| *name == "ask");
    let ask = ask.expect("`ask`").1;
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
                    let own = own.expect("docs").1;
                    match lead.how {
                        How::AnyImpl => format!("any {own}"),
                        How::Quiet => format!("quiet {own}"),
                        _ => own.to_string(),
                    }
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
    assert_eq!(both_ways(lib, off, on), ["on"]);
}

// A method of the type goes before that of a trait, and one of `Lid` before that of the `Cup` in it.
#[test]
fn what_would_hide_another_method() {
    let on = "impl crate::Fill for crate::Cup { /// on\n fn fill(&self) {} }";
    let off = "impl crate::Cup { /// off\n pub fn fill(&self) {} }";
    let lib = format!(
        "{CUP} pub trait Fill {{ fn fill(&self); }} pub fn ask(cup: &Cup) {{ cup.fill(); }}"
    );
    assert_eq!(both_ways(&lib, off, on), ["on"]);

    let on = "impl crate::Cup { /// on\n pub fn fill(&self) {} }";
    let off = "impl crate::Lid { /// off\n pub fn fill(&self) {} }";
    let lib = format!(
        "{CUP} pub struct Lid(Cup); impl std::ops::Deref for Lid {{ type Target = Cup; fn deref(&self) -> &Cup {{ &self.0 }} }} pub fn ask(lid: &Lid) {{ lid.fill(); }}"
    );
    assert_eq!(both_ways(&lib, off, on), ["on"]);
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
        ["on"]
    );
}

#[test]
fn a_module_below_such_a_file() {
    let lib = format!(
        "{CUP} pub trait Fill {{ fn fill(&self); }} pub fn ask(cup: &Cup) {{ cup.fill(); }}"
    );
    let on = "impl crate::Fill for crate::Cup { /// on\n fn fill(&self) {} }";
    let off = "mod below { impl crate::Cup { /// off\n pub fn fill(&self) {} } }";
    assert_eq!(both_ways(&lib, off, on), ["on"]);
    let text = format!("mod extra; {lib} {on}");
    let extra = "#![cfg(feature = \"absent\")] #[path = \"below.rs\"] mod below;";
    let below = "impl crate::Cup { /// off\n pub fn fill(&self) {} }";
    assert_eq!(
        calls(&text, &[("extra.rs", extra), ("below.rs", below)]),
        ["on"]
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
            assert_eq!(found, vec!["on"; wanted], "{lib}");
        }
    }
    // `std` is the package.
    let off = "#![cfg(feature = \"absent\")] pub mod process { /// off\n pub fn id() {} }";
    let lib = "mod std; pub fn ask() { std::process::id(); }";
    let std = "Outside([\"std\", \"process\", \"id\"])";
    assert_eq!(calls(lib, &[("std.rs", off)]), [std]);
}

#[test]
fn a_trait_of_the_same_name_as_in_such_a_file() {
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
            ["on"],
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

// Each of these could make another `fill` if it were there: a call that is not expanded, an impl in a function, and one from a
// macro of the file.
#[test]
fn what_could_make_an_impl_in_such_a_file() {
    let lib = format!(
        "{CUP} pub trait Fill {{ fn fill(&self); }} impl Fill for Cup {{ /// on\n fn fill(&self) {{}} }} mod extra; pub fn ask(cup: &Cup) {{ cup.fill(); }}"
    );
    for text in [
        "absent!{}",
        "fn inside() { absent!(); }",
        "fn inside() { impl crate::Cup { /// off\n pub fn fill(&self) {} } }",
        "mod below { absent!{} }",
        "macro_rules! make { () => { impl crate::Cup { /// off\n pub fn fill(&self) {} } } } make!();",
    ] {
        assert_eq!(calls(&lib, &[("extra.rs", text)]).len(), 1);
        let off = format!("#![cfg(feature = \"absent\")] {text}");
        assert_eq!(calls(&lib, &[("extra.rs", &off)]), ["on"], "{text}");
    }
}

// What the script says is not known, so both can be: a method of the type and of the trait, and the module or the one behind `*`.
#[test]
fn what_a_build_script_could_switch_on_is_a_doubt() {
    let lib = format!(
        "{CUP} pub trait Fill {{ fn fill(&self); }} impl Fill for Cup {{ /// on\n fn fill(&self) {{}} }} pub mod other {{ pub mod extra {{ /// on\n pub fn go() {{}} }} }} pub use other::*; mod extra; pub fn ask(cup: &Cup) {{ cup.fill(); extra::go(); }}"
    );
    let text = "impl crate::Cup { /// extra\n pub fn fill(&self) {} } /// extra\n pub fn go() {}";
    let script = ("../build.rs", "fn main() {}");
    for (condition, wanted) in [
        ("#![cfg(has_door)]", "?"),
        ("#![cfg(not(has_door))]", "?"),
        // A script can set a feature too, also one that the manifest has not: with `cargo:rustc-cfg=has_door` and
        // `cargo:rustc-cfg=feature="absent"`, rustc 1.101.0 takes the method of the file.
        ("#![cfg(all(has_door, feature = \"absent\"))]", "?"),
        ("#![cfg(has_door)] #![cfg(feature = \"absent\")]", "?"),
        // Decided, whatever the script says
        ("#![cfg(all(has_door, windows))]", "on"),
        ("#![cfg(has_door)] #![cfg(windows)]", "on"),
        ("#![cfg(any(has_door, unix))]", "extra"),
        // Off in the build that is assumed. Another profile or flag has it.
        ("#![cfg(not(debug_assertions))]", "?"),
        ("#![cfg(panic = \"abort\")]", "?"),
        ("#![cfg(target_feature = \"avx2\")]", "?"),
        ("#![cfg(docsrs)]", "?"),
        ("#![cfg(all(not(debug_assertions), windows))]", "on"),
        // The same script, and `--release`: rustc takes the method of the file.
        (
            "#![cfg(all(not(debug_assertions), feature = \"absent\"))]",
            "?",
        ),
    ] {
        let file = format!("{condition} {text}");
        let found = calls(&lib, &[("extra.rs", &file), script]);
        assert_eq!(found, [wanted; 2], "{condition}");
    }
    // A name and an impl can be there, also if nothing else is.
    let lib =
        format!("{CUP} mod extra; use extra::*; pub fn ask(cup: &Cup) {{ go(); cup.fill(); }}");
    let file = format!("#![cfg(has_door)] {text}");
    assert_eq!(calls(&lib, &[("extra.rs", &file), script]), ["?", "?"]);
    // A trait that is in scope or not.
    let lib = format!(
        "{CUP} pub struct Lid(Cup); impl std::ops::Deref for Lid {{ type Target = Cup; fn deref(&self) -> &Cup {{ &self.0 }} }} impl Cup {{ /// far\n pub fn dim(&self) {{}} }} mod extra; use extra::*; pub fn ask(lid: &Lid) {{ lid.dim(); }}"
    );
    let file = "#![cfg(has_door)] pub trait Dim { /// extra\n fn dim(&self) {} } impl Dim for crate::Lid {}";
    assert_eq!(calls(&lib, &[("extra.rs", file), script]), ["?"]);
}

// The macro in the file would come after the other one, and hide it.
#[test]
fn a_macro_that_a_build_script_could_switch_on_is_a_doubt() {
    let script = ("../build.rs", "fn main() {}");
    let lib = "macro_rules! make { () => { crate::on() } } #[macro_use] mod extra; /// on\n pub fn on() {} /// extra\n pub fn off() {} pub fn ask() { make!(); }";
    let file = "#![cfg(has_door)] macro_rules! make { () => { crate::off() } }";
    assert_eq!(
        calls(lib, &[("extra.rs", file), script]),
        Vec::<String>::new()
    );
}

// Each target has its own answer: the unit tests have `probe`, and a program uses the library without it.
#[test]
fn a_file_for_the_unit_tests_only() {
    let lib = format!(
        "{CUP} pub trait Fill {{ fn fill(&self); }} impl Fill for Cup {{ /// on\n fn fill(&self) {{}} }} pub mod other {{ pub mod probe {{ /// on\n pub fn go() {{}} }} }} pub use other::*; pub mod probe;"
    );
    let probe = "#![cfg(test)] impl crate::Cup { /// probe\n pub fn fill(&self) {} } /// probe\n pub fn go() {}";
    let ask = "fn ask(cup: &Cup) { cup.fill(); probe::go(); }";
    let inside = format!("{lib} #[cfg(test)] mod tests {{ use crate::*; {ask} }}");
    // An impl is asked for all of the target, and only one of its two builds has this one.
    assert_eq!(calls(&inside, &[("probe.rs", probe)]), ["?", "probe"]);
    let outside = format!("use impls::*; {ask} fn main() {{}}");
    let files = [("probe.rs", probe), ("main.rs", &outside[..])];
    assert_eq!(calls(&lib, &files), ["on", "on"]);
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

// `unix` is true, so the condition says nothing new.
#[test]
fn a_condition_that_is_true_changes_nothing() {
    let lib = format!("mod extra; {CUP} pub fn ask(cup: &Cup) {{ cup.fill(); extra::go(); }}");
    let text = "impl crate::Cup { /// on\n pub fn fill(&self) {} } /// on\n pub fn go() {}";
    for condition in ["", "#![cfg(unix)]", "#![cfg(not(feature = \"absent\"))]"] {
        let found = calls(&lib, &[("extra.rs", &format!("{condition} {text}"))]);
        assert_eq!(found, ["on", "on"], "{condition}");
    }
    // `ask` is in the normal build too, which has none of this.
    let found = calls(&lib, &[("extra.rs", &format!("#![cfg(test)] {text}"))]);
    assert_eq!(found, ["?", "?"]);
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
