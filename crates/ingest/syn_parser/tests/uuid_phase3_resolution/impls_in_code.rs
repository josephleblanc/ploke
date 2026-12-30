//! An impl inside of code has no node, but counts for the whole crate. The answers must not be sure where one can matter.

use ploke_core::Answer;
use syn_parser::{
    parser::{graph::GraphAccess, nodes::TypeDefNode},
    resolve::impls::{AssocId, CodeOwner, Runs, impls_of_trees},
};

use super::impls_of_type::parse;

/// Whether ploke is sure that `Lamp::go()` and `lamp.go()` are the `go` of a trait.
fn are_of_trait(lib: &str) -> [bool; 2] {
    let lib = format!("pub struct Lamp; pub struct PlokeAsk(Lamp); {lib}");
    let (graph, trees) = parse(&lib);
    let impls = impls_of_trees(&graph, &trees).expect("impls").remove(0);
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
