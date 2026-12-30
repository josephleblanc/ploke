//! An impl inside of code has no node, but counts for the whole crate. The answers must not be sure where one can matter.

use ploke_core::Answer;
use syn_parser::{
    parser::{graph::GraphAccess, nodes::TypeDefNode},
    resolve::impls::{AssocId, CodeOwner, Member, OutsideLinks, Runs},
};

use super::impls_of_type::parse_files;

/// Whether ploke is sure that `Lamp::go()` and `lamp.go()` are the `go` of a trait.
fn are_of_trait(lib: &str) -> [bool; 2] {
    are_built(lib, true)
}

/// The same, for the package with its tests or without them.
fn are_built(lib: &str, has_tests: bool) -> [bool; 2] {
    are_beside(lib, &[], has_tests)
}

/// The same, with these files beside `lib.rs`.
fn are_beside(lib: &str, others: &[(&str, &str)], has_tests: bool) -> [bool; 2] {
    let lib = format!("pub struct Lamp; pub struct PlokeAsk(Lamp); {lib}");
    let (graph, trees) = parse_files(&lib, others);
    let package = Member::read(&graph, &trees, OutsideLinks::default()).expect("a package");
    let package = match has_tests {
        true => package,
        false => package.without_tests(),
    };
    let impls = package.impls(&[]).expect("impls").remove(0);
    let mut asks = graph.defined_types().iter().filter_map(|node| match node {
        TypeDefNode::Struct(node) if node.name == "PlokeAsk" => Some(node),
        _ => None,
    });
    let node = asks.next().expect("the question");
    let site = impls.site(CodeOwner::Item(node.id.into())).expect("a site");
    let ty = impls.type_at(&site, node.fields[0].type_id);
    let ty = ty.expect("a type");
    let path = impls.item(&site, &ty, None, "go", &[]);
    let method = impls.method(&site, &ty, "go", &[]);
    [path, method].map(|found| match found.expect("an answer") {
        Answer::All(all) => {
            let mut nodes = graph.traits().iter().flat_map(|node| &node.methods);
            let mut is_of_trait =
                |runs: &Runs| nodes.any(|node| *runs == Runs::One(AssocId::Method(node.id)));
            all.undecided.is_empty() && all.one().is_some_and(|own| is_of_trait(&own.runs))
        }
        Answer::AtLeast(_) => false,
    })
}

const SHAPE: &str = "pub trait Shape { fn go(&self) {} } impl Shape for Lamp {}";
/// With `Near`, a `Lamp` has the `go` of `Far` too.
const NEAR: &str = "pub trait Shape { fn go(&self) {} } impl Shape for Lamp {} pub trait Near {} pub trait Far { fn go(&self) {} } impl<T: Near> Far for T {}";

#[test]
fn a_hidden_impl_can_come_first() {
    for hidden in [
        "fn a() { impl Lamp { pub fn go(&self) {} } }",
        "fn a() { if true { loop { impl Lamp { pub fn go(&self) {} } } } }",
        "const _: () = { fn a() { impl Lamp { pub fn go(&self) {} } } };",
        "const _: () = { { impl Lamp { pub fn go(&self) {} } } };",
        "fn a() { mod m { impl crate::Lamp { pub fn go(&self) {} } } }",
        "struct Own; impl Own { fn a() { impl Lamp { pub fn go(&self) {} } } }",
        "trait Own { fn a() { impl Lamp { pub fn go(&self) {} } } }",
        "fn a() { fn b() { impl Lamp { pub fn go(&self) {} } } }",
        "fn a() { type Other = Lamp; impl Other { pub fn go(&self) {} } }",
        "fn a() { struct Lamp; { use crate::Lamp; impl Lamp { pub fn go(&self) {} } } }",
        "macro_rules! make { ($t:ty) => { impl $t { pub fn go(&self) {} } } } fn a() { make!(Lamp); }",
        "fn a() { thread_local! { static A: u8 = { impl Lamp { pub fn go(&self) {} } 1 }; } }",
        "macro_rules! one { () => {{ impl Lamp { pub fn go(&self) {} } 1 }} } fn a(_: [u8; one!()]) {}",
        // Nobody knows what this makes.
        "fn a() { http::make!(Lamp); }",
        "fn a(_: [u8; { impl Lamp { pub fn go(&self) {} } 1 }]) {}",
        "enum Own { A = http::make!(Lamp) }",
        // The visitor makes a node for some of these, which is as good.
        "struct Own<const N: usize>; type Other = Own<{ impl Lamp { pub fn go(&self) {} } 1 }>;",
        "struct Own<const N: usize = { impl Lamp { pub fn go(&self) {} } 1 }>;",
    ] {
        assert_eq!(
            are_of_trait(&format!("{SHAPE} {hidden}")),
            [false; 2],
            "{hidden}"
        );
    }
}

#[test]
fn a_hidden_impl_can_make_another_count() {
    assert_eq!(are_of_trait(NEAR), [true; 2]);
    for hidden in [
        "fn a() { impl Near for Lamp {} }",
        "fn a() { impl<T> Near for T {} }",
        "fn a() { struct T; impl<T> Near for T {} }",
        "fn a() { use crate::Near as Other; impl Other for Lamp {} }",
        "use crate::Near as Other; type Own = Lamp; fn a() { impl Other for Own {} }",
        "fn a() { struct Lamp; { use crate::Lamp; impl Near for Lamp {} } }",
        "fn a() { mod m { use super::*; impl Near for Lamp {} } }",
        "mod m { pub use crate::Near; } use m::*; fn a() { impl Near for Lamp {} }",
        "pub trait Has { type Out; } impl Has for u8 { type Out = Lamp; } fn a() { impl Near for <u8 as Has>::Out {} }",
        // The macro can make another `Near`, or another `Lamp`.
        "fn a() { http::make!(Lamp Near); impl Near for Lamp {} }",
        "fn a() { impl Near for http::same!(Lamp) {} }",
    ] {
        assert_eq!(
            are_of_trait(&format!("{NEAR} {hidden}")),
            [false; 2],
            "{hidden}"
        );
    }
}

#[test]
fn what_stays_in_the_code_changes_nothing_outside() {
    for hidden in [
        "",
        "fn a() { struct Own; impl Own { fn go(&self) {} } Own.go() }",
        "fn a() { enum Own { A } impl Clone for Own { fn clone(&self) -> Own { Own::A } } }",
        "fn a() { fn go() {} const B: [u8; 1 + 2] = [0; 3]; go() }",
        "fn a() { println!(\"{}\", 1); }",
        // Its rules are not known, but it makes no impl.
        "fn a() { thread_local! { static A: u8 = const { 1 }; } }",
        "macro_rules! one { () => { 1 }; ($a:tt) => { 1 + one!() } } fn a(_: [u8; one!(x)]) {}",
        "enum Own { A = 1, B = 1 << 2 } fn a(_: [u8; { 1 + 2 }]) {}",
    ] {
        assert_eq!(
            are_of_trait(&format!("{SHAPE} {hidden}")),
            [true; 2],
            "{hidden}"
        );
    }
}

/// A header says for which trait and type an impl is, so other questions do not depend on it.
#[test]
fn a_hidden_impl_counts_for_its_header() {
    for hidden in [
        "fn a() { impl std::fmt::Display for Lamp { fn fmt(&self, _: &mut std::fmt::Formatter) -> std::fmt::Result { Ok(()) } } }",
        // What `bitflags!` makes.
        "fn a() { impl http::__private::core::fmt::Binary for Lamp { fn fmt(&self) {} } }",
        // `Near` has no such method, but a trait outside with another name can be one of `std`.
        "fn a() { impl http::Near for Lamp { fn show(&self) {} } }",
        "pub struct Desk; fn a() { impl Near for Desk {} }",
        "pub struct Desk; fn a() { impl Desk { pub fn go(&self) {} } }",
        "pub struct Desk; fn a() { impl http::Shine for Desk { fn go(&self) {} } }",
        "fn a() { impl<T> Near for Vec<T> {} }",
        "fn a() { impl Near for (Lamp, Lamp) {} }",
        "pub struct Of<T>(T); fn a() { impl Near for Of<Lamp> {} }",
        "pub trait Other {} fn a() { impl<T> Other for T {} }",
        "fn a() { impl Lamp { pub fn stay(&self) {} } }",
        // What `pin_project!` makes.
        "fn a() { trait Own {} impl<T> Own for T {} impl Own for Lamp {} }",
        "macro_rules! make { () => { trait Own {} impl<T> Own for T {} } } fn a() { make!(); }",
    ] {
        assert_eq!(
            are_of_trait(&format!("{NEAR} {hidden}")),
            [true; 2],
            "{hidden}"
        );
    }
    for hidden in [
        // The trait has this method, or a name leads to it that is not known.
        "fn a() { impl http::Shine for Lamp { fn go(&self) {} } }",
        "fn a() { impl http::Shine for &Lamp { fn go(self) {} } }",
        "fn a() { impl<T> http::Shine for T { fn go(&self) {} } }",
    ] {
        assert_eq!(
            are_of_trait(&format!("{NEAR} {hidden}")),
            [false; 2],
            "{hidden}"
        );
    }
}

/// What only tests have is not in the library that others use.
#[test]
fn tests_can_be_left_out() {
    for hidden in [
        "#[cfg(test)] mod tests { fn a() { http::make!(Lamp); } }",
        "#[cfg(test)] mod tests { mod inner { http::make!(Lamp); } }",
        "#[test] fn a() { http::make!(Lamp); }",
        "#[cfg(test)] http::make!(Lamp);",
        "#[cfg(test)] fn a() { impl Near for crate::Lamp {} }",
        "#[cfg(all(test, not(windows)))] fn a() { impl Lamp { pub fn go(&self) {} } }",
        "#[cfg(test)] impl Lamp { pub fn go(&self) {} }",
        "impl Lamp { #[cfg(test)] fn a() { http::make!(Lamp); } }",
        "#[cfg(test)] impl Near for Lamp {}",
    ] {
        let lib = format!("{NEAR} {hidden}");
        assert_eq!(are_built(&lib, true), [false; 2], "{hidden}");
        assert_eq!(are_built(&lib, false), [true; 2], "{hidden}");
    }
    for hidden in [
        "#[cfg(any(test, not(windows)))] fn a() { http::make!(Lamp); }",
        "#[cfg(not(test))] fn a() { http::make!(Lamp); }",
        "mod tests { http::make!(Lamp); }",
    ] {
        let lib = format!("{NEAR} {hidden}");
        assert_eq!(are_built(&lib, false), [false; 2], "{hidden}");
    }
}

/// A file can be in no build and still be in the graph.
#[test]
fn a_file_without_a_build_makes_no_impl() {
    let lib = format!("{NEAR} mod h3;");
    for (first, is_sure) in [("#![cfg(feature = \"h3\")]", true), ("", false)] {
        for rest in [
            "fn a() { http::make!(Lamp); }",
            "mod inner { fn a() { http::make!(Lamp); } }",
            "http::make!(Lamp);",
            "impl crate::Near for crate::Lamp {}",
        ] {
            let text = format!("{first} {rest}");
            let found = are_beside(&lib, &[("h3.rs", &text)], false);
            assert_eq!(found, [is_sure; 2], "{text}");
        }
    }
}
