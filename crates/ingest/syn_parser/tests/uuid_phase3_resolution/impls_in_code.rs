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
        "thread_local! { static A: u8 = { impl Lamp { pub fn go(&self) {} } 1 }; }",
        "const _: () = { assert!({ impl Lamp { pub fn go(&self) {} } true }); };",
        // The file can have an impl.
        "fn a() { include!(\"hidden.rs\"); }",
        "fn a() { std::include!(\"hidden.rs\"); }",
        "use std::include as other; fn a() { other!(\"hidden.rs\"); }",
        "fn a() { let b = vec![include!(\"hidden.rs\")]; }",
        // Nobody knows what this makes.
        "fn a() { http::make!(Lamp); }",
        "const _: () = { debug_assert_eq!(http::make!(Lamp), 1); };",
        "thread_local! { static A: Vec<u8> = vec![{ impl Lamp { pub fn go(&self) {} } 1 }]; }",
        "thread_local! { static A: Vec<u8> = vec![http::make!(Lamp)]; }",
        "thread_local! { static A: Vec<u8> = vec![absent!(Lamp)]; }",
        // Not the `vec!` of `std`.
        "macro_rules! vec { ($t:ty) => {{ impl $t { pub fn go(&self) {} } 1 }} } thread_local! { static A: u8 = vec![Lamp]; }",
        "use http::vec; thread_local! { static A: u8 = vec![Lamp]; }",
        "thread_local! { static A: u8 = include!(\"other.rs\"); }",
        "fn a(_: [u8; { impl Lamp { pub fn go(&self) {} } 1 }]) {}",
        "enum Own { A = http::make!(Lamp) }",
        // Reserved words before the call, and as the name of one.
        "thread_local! { static A: u8 = if ::http::make!(Lamp) { 1 } else { 2 }; }",
        "use http::make as r#match; thread_local! { static A: u8 = r#match!(Lamp); }",
        "use http::make as r#match; fn a(_: [u8; r#match!(Lamp)]) {}",
        "thread_local! { static A: u8 = 'a: { break 'a http::make!(Lamp) }; }",
        "thread_local! { static A: u8 = 'a: { break 'a ::http::make!(Lamp) }; }",
        "fn a(_: [u8; 'a: { break 'a http::make!(Lamp) }]) {}",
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

/// Places for items. `@` is where they stand.
const PLACES: &[&str] = &[
    "fn a() { @ }",
    "fn a() { let b = 1; @ }",
    "fn a() { let b = || { @ }; }",
    "fn a() { let b = async { @ }; }",
    "fn a() { if true { loop { @ } } }",
    "fn a() { match 1 { _ => { @ } } }",
    "fn a() { fn b() { @ } }",
    "fn a() { mod m { @ } }",
    "fn a() { const B: u8 = { @ 1 }; }",
    "fn a() { static B: u8 = { @ 1 }; }",
    "fn a() { let b: [u8; { @ 1 }] = [1]; }",
    "fn a() { let b = [1; { @ 1 }]; }",
    "fn a() { struct Own([u8; { @ 1 }]); }",
    "fn a() { enum Own { A = { @ 1 } } }",
    "fn a() { struct Own; impl Own { fn b() { @ } } }",
    "fn a() { struct Own; impl Own { const B: u8 = { @ 1 }; } }",
    "fn a() { trait Own { fn b() { @ } } }",
    "const A: u8 = { @ 1 };",
    "const A: u8 = { { @ 1 } };",
    "const A: u8 = { fn b() { @ } 1 };",
    "static A: u8 = if true { @ 1 } else { 2 };",
    "struct Own; impl Own { fn a() { @ } }",
    "struct Own; impl Own { const A: u8 = { @ 1 }; }",
    "struct Own; impl Own { const A: u8 = { { @ 1 } }; }",
    "trait Own { fn a() { @ } }",
    "trait Own { const A: u8 = { @ 1 }; }",
    "trait Own { const A: u8 = { { @ 1 } }; }",
    "fn a(_: [u8; { @ 1 }]) {}",
    "struct Own([u8; { @ 1 }]);",
    "struct Own<const N: usize>; type Other = Own<{ @ 1 }>;",
    "struct Own<const N: usize = { @ 1 }>;",
    "enum Own { A = { @ 1 } }",
    "macro_rules! own { () => { @ } } fn a() { own!(); }",
    "macro_rules! own { ($($t:tt)*) => { $($t)* } } fn a() { own! { @ } }",
    "macro_rules! own { ($($t:tt)*) => {{ $($t)* 1 }} } fn a() { let b = own! { @ }; }",
    "fn a() { macro_rules! own { () => { @ } } own!(); }",
    "fn a() { assert!({ @ true }); }",
    "fn a() { thread_local! { static B: u8 = { @ 1 }; } }",
    "thread_local! { static A: u8 = { @ 1 }; }",
];

/// The items on which an attribute can be a macro.
const ITEMS: &[&str] = &[
    "struct Z;",
    "enum Z { A }",
    "union Z { a: u8 }",
    "trait Z {}",
    "impl Lamp {}",
    "impl Clone for Lamp { fn clone(&self) -> Lamp { Lamp } }",
    "fn z() {}",
    "type Z = u8;",
    "const Z: u8 = 1;",
    "const _: u8 = 1;",
    "static Z: u8 = 1;",
    "use std::fmt;",
    "mod z {}",
    "extern \"C\" {}",
    "extern crate std as z;",
    "macro_rules! z { () => {} }",
];

/// For rustc an impl counts in the whole crate, wherever it stands, and what a macro makes stands where the item does.
#[test]
fn a_macro_on_an_item_in_code_can_make_any_impl() {
    let mut hidden: Vec<String> = Vec::new();
    for makes in [
        "#[derive(http::Make)] struct Z;",
        "#[http::make] fn z() {}",
        "http::make! {}",
    ] {
        hidden.extend(PLACES.iter().map(|place| place.replace('@', makes)));
    }
    let in_function = |item: &str| format!("fn a() {{ {item} }}");
    hidden.extend(
        ITEMS
            .iter()
            .map(|item| in_function(&format!("#[http::make] {item}"))),
    );
    let others = [
        "#[derive(http::Make)] enum Z { A }",
        "#[derive(http::Make)] union Z { a: u8 }",
        "#[derive(Debug, http::Make)] struct Z;",
        "#[derive(Debug)] #[derive(http::Make)] struct Z;",
        "#[std::prelude::v1::derive(http::Make)] struct Z;",
        "#[allow(unused)] #[http::make] struct Z;",
        "#[derive(Debug)] #[http::make] struct Z;",
        "trait Z { #[http::make] fn z(); }",
        "trait Z { #[http::make] const Z: u8; }",
        "trait Z { #[http::make] type Z; }",
        "trait Z { http::make! {} }",
        "impl Lamp { #[http::make] fn z() {} }",
        "impl Lamp { #[http::make] const Z: u8 = 1; }",
        "struct Z; impl Iterator for Z { #[http::make] type Item = u8; fn next(&mut self) -> Option<u8> { None } }",
        "impl Lamp { http::make! {} }",
        "extern \"C\" { #[http::make] fn z(); }",
        "extern \"C\" { #[http::make] static Z: u8; }",
        "extern \"C\" { http::make! {} }",
        "#[cfg_attr(all(), derive(http::Make))] struct Z;",
        "#[cfg_attr(all(), http::make)] fn z() {}",
        // Only nightly Rust takes a macro on a statement.
        "#[http::make] let z = 1;",
        "#[http::make] println!();",
        // A name of the prelude can be another one, and `derive` can have another name.
        "use http::Debug; #[derive(Debug)] struct Z;",
        "use http::Make as Debug; #[derive(Debug)] struct Z;",
        "{ #[derive(Debug)] struct Z; } use http::Debug;",
        "use http::test; #[test] fn z() {}",
        "use http::derive; #[derive(Debug)] struct Z;",
        "use http::make as derive; #[derive(Debug)] struct Z;",
        "use std::prelude::v1::derive as other; #[other(http::Make)] struct Z;",
        "#[absent] fn z() {}",
        "#[derive(Absent)] struct Z;",
    ];
    hidden.extend(others.map(in_function));
    hidden.extend(
        [
            "use http::Debug; fn a() { #[derive(Debug)] struct Z; }",
            "use http::test; fn a() { #[test] fn z() {} }",
            "use http::derive; fn a() { #[derive(Debug)] struct Z; }",
            "use std::prelude::v1::derive as other; fn a() { #[other(http::Make)] struct Z; }",
            "use std::prelude::v1::derive as other; #[other(http::Make)] struct Z;",
        ]
        .map(String::from),
    );
    for hidden in hidden {
        assert_eq!(
            are_of_trait(&format!("{SHAPE} {hidden}")),
            [false; 2],
            "{hidden}"
        );
    }
}

/// What these make is known: impls for their own type, or none.
#[test]
fn a_known_macro_on_an_item_in_code_changes_nothing_outside() {
    let items = [
        "#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)] struct Z;",
        "#[derive(Default)] enum Z { #[default] A }",
        "#[derive(std::fmt::Debug, ::core::clone::Clone)] struct Z;",
        "#[std::prelude::v1::derive(Debug)] struct Z;",
        "use std::prelude::v1::derive; #[derive(Debug)] struct Z;",
        "#[allow(unused)] #[inline] #[rustfmt::skip] #[doc(hidden)] fn z() {}",
        "#[derive(Debug)] struct Z { #[allow(unused)] a: u8 }",
        "#[test] fn z() {}",
        "#[cfg_attr(all(), allow(unused))] fn z() {}",
        // Nothing of it is in this build.
        "#[cfg(windows)] #[derive(http::Make)] struct Z;",
        "#[cfg(windows)] #[http::make] fn z() {}",
        "#[http::make] #[cfg(windows)] fn z() {}",
        "#[cfg(windows)] mod z { #[http::make] fn z() {} }",
    ];
    let mut hidden: Vec<String> = Vec::new();
    hidden.extend(items.map(|item| format!("fn a() {{ {item} }}")));
    let places = PLACES.iter().filter(|place| !stays_open(place));
    hidden.extend(places.map(|place| place.replace('@', "#[derive(Debug)] struct Z;")));
    hidden.extend(
        [
            "use std::fmt::Debug; fn a() { #[derive(Debug)] struct Z; }",
            "use std::fmt::Debug as Show; fn a() { #[derive(Show)] struct Z; }",
            "fn a() { use std::fmt::Debug as Show; #[derive(Show)] struct Z; }",
            // If `http` has a `Debug`, rustc refuses the name: `AmbiguityKind::GlobVsOuter`, E0659.
            "fn a() { use http::*; #[derive(Debug)] struct Z; }",
        ]
        .map(String::from),
    );
    for hidden in hidden {
        assert_eq!(
            are_of_trait(&format!("{SHAPE} {hidden}")),
            [true; 2],
            "{hidden}"
        );
    }
}

/// Where no name of a macro is looked up, so that each derive can be any: a module in a function, and code that is only kept as
/// text. The items of a function have nodes like those of a module, which keep the same parts as text.
fn stays_open(place: &str) -> bool {
    let place = place.strip_prefix("fn a() { ").unwrap_or(place);
    place.contains("mod m")
        || place.contains("thread_local!")
        || [
            "fn a(_:",
            "struct Own([",
            "struct Own<",
            "enum Own",
            "type Other",
        ]
        .iter()
        .any(|start| place.starts_with(start))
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
        "thread_local! { static A: u8 = const { 1 }; }",
        "thread_local! { static A: Vec<String> = vec![format!(\"{}\", ::std::concat!(\"a\"))]; }",
        "macro_rules! make { () => { thread_local! { static A: Vec<u8> = vec![1]; } } } make!();",
        "const _: () = { if 1 > 4 { unimplemented!() } };",
        "const _: () = { debug_assert_eq!(1, 1); assert!(1 < 4, \"text\"); todo!(); };",
        "const _: () = assert!(1 < 4);",
        "macro_rules! one { () => { 1 }; ($a:tt) => { 1 + one!() } } fn a(_: [u8; one!(x)]) {}",
        "enum Own { A = 1, B = 1 << 2 } fn a(_: [u8; { 1 + 2 }]) {}",
        // `!` after a reserved word is no macro call.
        "thread_local! { static A: u8 = if !cfg!(unix) { 1 } else { 2 }; }",
        "thread_local! { static A: fn(bool) -> bool = |a| { return !(a); }; }",
        "thread_local! { static A: u8 = match !true { _ => 1 }; }",
        "fn a(_: [u8; { if !(1 > 2) { 1 } else { 2 } }]) {}",
        // Nor is it after a lifetime, whatever its name. With `::`, the path starts after it.
        "thread_local! { static A: bool = 'a: { break 'a !(1 > 2) }; }",
        "thread_local! { static A: bool = 'r#if: { break 'r#if !(1 > 2) }; }",
        "thread_local! { static A: bool = 'vec: { break 'vec !(1 > 2) }; }",
        "thread_local! { static A: Vec<u8> = 'a: { break 'a vec![1] }; }",
        "thread_local! { static A: Vec<u8> = 'a: { break 'a ::std::vec![1] }; }",
        "fn a(_: [u8; 'a: { break 'a !0usize & 3 }]) {}",
        "fn a(_: [u8; 'vec: { break 'vec !0usize & 3 }]) {}",
        "fn a(_: [u8; 'r#if: { break 'r#if !0usize & 3 }]) {}",
        // A text is no code.
        "thread_local! { static A: &str = \"impl make!()\"; }",
        "fn a(_: [u8; \"impl make!()\".len()]) {}",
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
        "fn a() { mod m { impl http::Shine for crate::Lamp { fn go(&self) {} } } }",
        "fn a() { mod m { impl http::Shine for &crate::Lamp { fn go(self) {} } } }",
        "fn a() { mod m { impl<T> http::Shine for T { fn go(&self) {} } } }",
    ] {
        assert_eq!(
            are_of_trait(&format!("{NEAR} {hidden}")),
            [false; 2],
            "{hidden}"
        );
    }
}

/// An impl in a block has a node, and counts as one in a module.
#[test]
fn an_impl_in_a_block_is_known() {
    for (near, is_sure) in [
        ("impl Near for Lamp {}", false),
        ("impl Near for &Lamp {}", true),
        ("struct Lamp; impl Near for Lamp {}", true),
        ("trait Near {} impl Near for Lamp {}", true),
        // No trait with this name is in scope.
        ("impl http::Shine for Lamp { fn go(&self) {} }", true),
    ] {
        for around in [
            "fn a() { NEAR }",
            "struct Own; impl Own { fn a() { loop { NEAR } } }",
        ] {
            let lib = format!("{NEAR} {}", around.replace("NEAR", near));
            assert_eq!(are_of_trait(&lib), [is_sure; 2], "{lib}");
        }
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

/// The answers for `lamp.glow()` and `Lamp::glow(..)` with a `lamp` of the type `ask`: the number of methods, and whether that is
/// all.
fn glows(lib: &str, ask: &str, asker: &str) -> [(usize, bool); 2] {
    let lib = format!("pub struct Lamp; pub struct PlokeAsk({ask}); {lib}");
    let (graph, trees) = parse_files(&lib, &[]);
    let package = Member::read(&graph, &trees, OutsideLinks::default()).expect("a package");
    let impls = package.impls(&[]).expect("impls").remove(0);
    let mut functions = graph.functions().iter();
    let node = functions.find(|node| node.name == asker);
    let owner = CodeOwner::Function(node.expect("the function that asks").id);
    let mut structs = graph.defined_types().iter().filter_map(|node| match node {
        TypeDefNode::Struct(node) if node.name == "PlokeAsk" => Some(node),
        _ => None,
    });
    let site = impls.site(owner).expect("a site");
    let ty = structs.next().expect("the question").fields[0].type_id;
    let ty = impls.type_at(&site, ty).expect("a type");
    let path = impls.item(&site, &ty, None, "glow", &[]);
    let method = impls.method(&site, &ty, "glow", &[]);
    [method, path].map(|found| match found.expect("an answer") {
        Answer::All(all) => (all.methods.len(), all.undecided.is_empty()),
        Answer::AtLeast(some) => (some.found.methods.len(), false),
    })
}

/// rustc 1.101 judged each of these: with an impl or trait in place of `unknown!()` it takes the program, and means another
/// method, exactly where the answer has to be open. Else it refuses it: E0592 for a second `glow` of one type, E0116 for a
/// type of another package, E0599 for a trait that is made in another function.
#[test]
fn a_call_that_is_not_read_leaves_what_rust_promises() {
    const OWN: &str = "impl Lamp { pub fn glow(&self) {} }";
    const OF_U8: &str = "pub struct Of<T>(T); impl Of<u8> { pub fn glow(&self) {} }";
    const BEHIND: &str = "impl Lamp { pub fn glow(&self) {} } pub struct Shade(Lamp); impl std::ops::Deref for Shade { type Target = Lamp; fn deref(&self) -> &Lamp { &self.0 } }";
    const SHINE: &str = "pub trait Shine { fn glow(&self); }";
    let shining = format!("{SHINE} impl Shine for Lamp {{ fn glow(&self) {{}} }}");
    let of_both = format!("{OWN} {SHINE}");
    let elsewhere = "fn other() { unknown!(); } fn ask() {}";
    let in_const = "const _: () = { unknown!(); };";
    let here = "fn ask() { unknown!(); }";
    let (one, open) = ((1, true), (1, false));
    let cases = [
        (OWN, "Lamp", elsewhere, [one, one]),
        // A trait whose method takes `self` comes before `&self`, and it is in scope where it is made.
        (OWN, "Lamp", here, [open, one]),
        (OF_U8, "Of<u8>", elsewhere, [one, one]),
        // `impl Of<u16>` can have its own.
        (OF_U8, "Of<u16>", elsewhere, [(0, false); 2]),
        // `impl Shade` can have one, which comes first.
        (BEHIND, "Shade", elsewhere, [open, (0, false)]),
        (&shining, "Lamp", elsewhere, [open, open]),
        // The trait takes `&self` too, so the one of the type stays the first.
        (&of_both, "Lamp", elsewhere, [one, one]),
        ("", "Lamp", elsewhere, [(0, false); 2]),
    ];
    for (lib, ask, rest, wanted) in cases {
        let lib = format!("{lib} {rest}");
        assert_eq!(glows(&lib, ask, "ask"), wanted, "{ask}: {lib}");
    }
    let lib = format!("{OWN} {in_const} fn ask() {{}}");
    assert_eq!(glows(&lib, "Lamp", "ask"), [open, one], "{lib}");
}
