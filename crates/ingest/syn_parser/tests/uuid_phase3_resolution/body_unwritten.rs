//! What code runs although nobody wrote a call: operators, `for`, `?`, each `*` that the compiler adds, and drops.

use ploke_core::Answer;
use syn_parser::parser::bodies::UseKind;
use syn_parser::parser::nodes::AnyNodeId;
use syn_parser::resolve::type_resolution_v2::bodies::{How, Lead, LeadTo};

use super::body_names::{parse_in, reports, starts_of};

/// `Cup` has both ways to its content, `Jar` only the one that reads.
const ITEMS: &str = "\
use std::ops::{Add, AddAssign, Deref, DerefMut, Index, IndexMut, Neg};
pub struct Lamp { pub size: u8, pub all: Vec<u8> }
impl Lamp { pub fn read(&self) {} pub fn change(&mut self) {} }
pub struct Cup<T>(pub T);
impl<T> Deref for Cup<T> { type Target = T; fn deref(&self) -> &T { &self.0 } }
impl<T> DerefMut for Cup<T> { fn deref_mut(&mut self) -> &mut T { &mut self.0 } }
pub struct Jar<T>(pub T);
impl<T> Deref for Jar<T> { type Target = T; fn deref(&self) -> &T { &self.0 } }
impl Index<u8> for Lamp { type Output = Lamp; fn index(&self, _: u8) -> &Lamp { self } }
impl IndexMut<u8> for Lamp { fn index_mut(&mut self, _: u8) -> &mut Lamp { self } }
impl Add<&str> for Lamp { type Output = u8; fn add(self, _: &str) -> u8 { 1 } }
impl AddAssign<u8> for Lamp { fn add_assign(&mut self, _: u8) {} }
impl Neg for Lamp { type Output = Lamp; fn neg(self) -> Lamp { self } }
impl PartialEq for Lamp { fn eq(&self, _: &Lamp) -> bool { true } }
pub struct Steps;
impl Iterator for Steps { type Item = u8; fn next(&mut self) -> Option<u8> { None } }
pub struct Low; pub struct High;
impl From<Low> for High { fn from(_: Low) -> High { High } }
fn read(_: &Lamp) {} fn change(_: &mut Lamp) {} fn text(_: &str) {}
fn low() -> Result<u8, Low> { Ok(1) }
pub struct Bell(pub u8);
impl Drop for Bell { fn drop(&mut self) {} }
pub struct Bells;
impl Iterator for Bells { type Item = Bell; fn next(&mut self) -> Option<Bell> { None } }
pub struct Later;
impl std::future::Future for Later { type Output = u8; fn poll(self: std::pin::Pin<&mut Self>, _: &mut std::task::Context<'_>) -> std::task::Poll<u8> { todo!() } }
pub struct Order;
impl std::future::IntoFuture for Order { type Output = u8; type IntoFuture = Later; fn into_future(self) -> Later { Later } }
async fn soon() -> u8 { 1 }
fn hidden() -> impl Future<Output = u8> { Later }
";

/// `Cup::deref` for a method of an impl in [`ITEMS`], and `std Add::add` for one of `std`. With `any` if each type can have
/// its own.
fn name_of(lead: &Lead, line: impl Fn(AnyNodeId) -> String) -> String {
    let name = match &lead.to {
        LeadTo::Item(id) => {
            let line = line(AnyNodeId::from(*id));
            let (_, name) = line.split_once("fn ").expect("a function");
            let name = name.split('(').next().expect("a name");
            match line.split_once(" for ") {
                Some((_, of)) => {
                    let of = of.split(['<', ' ']).next().expect("a type");
                    format!("{of}::{name}")
                }
                None => name.to_string(),
            }
        }
        LeadTo::Outside(path) => {
            let of = path.len() - 2;
            format!("{} {}", path[0], path[of..].join("::"))
        }
        to => panic!("{to:?}"),
    };
    match lead.how {
        How::AnyImpl => format!("any {name}"),
        How::One | How::OneOf => name,
    }
}

/// Each line of `body` says behind a `//` what operators and added `*` run there, in the order of the text.
#[track_caller]
fn check(head: &str, body: &str) {
    check_kinds(&[UseKind::Operator, UseKind::Deref], head, body);
}

/// The same for drops. What several values of a line have in common stands there once.
#[track_caller]
fn check_drops(head: &str, body: &str) {
    check_kinds(&[UseKind::Drop], head, body);
}

#[track_caller]
fn check_kinds(kinds: &[UseKind], head: &str, body: &str) {
    let code = body.lines();
    let code: Vec<_> = code
        .map(|line| line.split(" // ").next().unwrap_or(""))
        .collect();
    let text = format!("{ITEMS}{head} {{\n{}\n}}\n", code.join("\n"));
    let output = parse_in("2021", &text);
    let starts = starts_of(&output);
    let line_of = |at: usize| text[..at].matches('\n').count();
    let line = |id: AnyNodeId| {
        let at = starts[&id];
        let from = text[..at].rfind('\n').map_or(0, |at| at + 1);
        text[from..].lines().next().expect("a line").to_string()
    };
    // Methods in a trait impl stand in one line with it
    let first = ITEMS.lines().count() + head.lines().count();
    let mut found = vec![Vec::new(); code.len()];
    for report in reports(&output) {
        let start = starts[&AnyNodeId::from(report.owner)];
        if line_of(start) + 1 != first {
            continue;
        }
        for one in &report.uses {
            if !kinds.contains(&one.kind) {
                continue;
            }
            let (leads, gaps) = match &one.leads {
                Answer::All(leads) => (leads, &[][..]),
                Answer::AtLeast(some) => (&some.found, some.gaps()),
            };
            let at = line_of(start + one.place.start as usize) - first;
            found[at].extend(leads.iter().map(|lead| name_of(lead, line)));
            found[at].extend(gaps.iter().map(|gap| format!("? {}", gap.label())));
        }
    }
    if kinds == [UseKind::Drop] {
        found.iter_mut().for_each(Vec::dedup);
    }
    let found = code.iter().zip(&found).map(|(code, runs)| match &runs[..] {
        [] => code.to_string(),
        runs => format!("{code} // {}", runs.join(", ")),
    });
    let found: Vec<_> = found.collect();
    assert_eq!(found.join("\n"), body);
}

#[test]
fn operators_run_the_impl_of_their_types() {
    let body = "\
let x = 1u8 + 2;
let x = -lamp(); // Lamp::neg
let y = x + \"a\"; // Lamp::add
let same = lamp() == lamp(); // Lamp::eq
let other = lamp() != lamp(); // std PartialEq::ne, Lamp::eq
let both = [lamp()] == [lamp()]; // std PartialEq::eq, Lamp::eq
let mut z = lamp();
z += 1; // Lamp::add_assign
let n = y as u32 + 1;
let late = Default::default();
let sum = lamp() + late; // Lamp::add";
    check("fn go(lamp: fn() -> Lamp)", body);
}

/// `&String` for the `&str` of the impl.
#[test]
fn the_right_side_is_converted() {
    let body = "let x = lamp + &name; // Lamp::add, std Deref::deref";
    check("fn go(lamp: Lamp, name: String)", body);
}

#[test]
fn a_star_runs_the_deref_of_its_type() {
    let body = "\
let a = *one;
let b = &**cup; // Cup::deref
let c = &mut **cup; // Cup::deref_mut
**cup = lamp; // Cup::deref_mut
let d = &*jar; // Jar::deref
let e = *boxed;";
    let head = "fn go(one: &u8, cup: &mut Cup<Lamp>, lamp: Lamp, jar: Jar<u8>, boxed: Box<u8>)";
    check(head, body);
}

/// rustc finds out what is done with a place after it has read it.
#[test]
fn what_is_done_with_a_place_says_which_deref_runs() {
    let body = "\
let a = cup.size; // Cup::deref
cup.size = 1; // Cup::deref_mut
cup.size += 1; // Cup::deref_mut
let b = &cup.all; // Cup::deref
let c = &mut cup.all; // Cup::deref_mut
cup.read(); // Cup::deref
cup.change(); // Cup::deref_mut
cup.all.absent(1); // Cup::deref, Cup::deref_mut, ? no such item
let Lamp { ref mut size, .. } = *cup; // Cup::deref_mut
match cup.size { ref mut size => {} } // Cup::deref_mut
if let Lamp { ref size, .. } = *cup {} // Cup::deref
let e = || cup.size; // Cup::deref
let f = || cup.size = 2; // Cup::deref_mut";
    check("fn go(mut cup: Cup<Lamp>)", body);
}

/// Of several, each runs.
#[test]
fn each_deref_on_the_way_runs() {
    let body = "\
let a = twice.size; // Cup::deref, Jar::deref
let b = &mut **deep; // Cup::deref_mut, Cup::deref_mut";
    check(
        "fn go(twice: Cup<Jar<Lamp>>, mut deep: Cup<Cup<Lamp>>)",
        body,
    );
}

/// A cell in a `Jar` is changed without a `deref_mut` of it, which it does not have.
#[test]
fn a_place_behind_a_pointer_is_changed_without_a_deref_mut() {
    let body = "\
unsafe { **jar = 1 }; // Jar::deref
unsafe { *other.1 = 1 }; // Jar::deref";
    check("fn go(jar: Jar<*mut u8>, other: Jar<(u8, *mut u8)>)", body);
}

#[test]
fn an_index_runs_the_index_of_its_type() {
    let body = "\
let a = &lamp[1]; // Lamp::index
let b = &mut lamp[1]; // Lamp::index_mut
lamp[1].size = 1; // Lamp::index_mut
lamp[1].change(); // Lamp::index_mut
let c = &cup[1]; // Cup::deref, Lamp::index
cup[1].size = 1; // Cup::deref_mut, Lamp::index_mut
let d = list[0];
let e = &all[0]; // std Index::index
all[0] = 1; // std IndexMut::index_mut
let f = &list[1..]; // std Index::index";
    let head = "fn go(mut lamp: Lamp, mut cup: Cup<Lamp>, list: &[u8], mut all: Vec<u8>)";
    check(head, body);
}

/// `&Cup<Lamp>` for a `&Lamp`, wherever a value is converted.
#[test]
fn a_conversion_runs_each_deref() {
    let body = "\
read(&cup); // Cup::deref
read(&lamp);
change(&mut cup); // Cup::deref_mut
let a: &Lamp = &cup; // Cup::deref
let b = [&lamp, &cup]; // Cup::deref
text(&name); // std Deref::deref
text(\"a\");
let c = &cup as &Lamp; // Cup::deref
return &cup; // Cup::deref";
    check(
        "fn go<'a>(cup: &'a mut Cup<Lamp>, lamp: Lamp, name: String) -> &'a Lamp",
        body,
    );
}

/// The first value is converted to what the second one is.
#[test]
fn an_earlier_value_is_converted_to_a_later_one() {
    let body = "\
let a = match x {
true => &cup, // Cup::deref
false => &lamp,
};";
    check("fn go(x: bool, cup: Cup<Lamp>, lamp: Lamp)", body);
}

#[test]
fn for_and_question_mark_run_their_traits() {
    let body = "\
for x in Steps {} // std IntoIterator::into_iter, Steps::next
for x in &all {} // std IntoIterator::into_iter, std Iterator::next
let a = low()?; // High::from
let b = || -> Result<u8, Low> { Ok(low()?) }; // std From::from
let c = || { let x = low()?; Ok::<_, High>(x) }; // High::from
Ok(())";
    check("fn go(all: Vec<u8>) -> Result<(), High>", body);
}

#[test]
fn a_star_can_give_a_dyn() {
    let body = "\
let a = &**fault; // Fault::deref
let b: &(dyn Shape + Send + Sync) = &**fault; // Fault::deref
&**fault // Fault::deref";
    let items = "pub trait Shape {} pub struct Fault; \
        impl Deref for Fault { type Target = dyn Shape + Send + Sync + 'static; fn deref(&self) -> &Self::Target { todo!() } }";
    check(
        &format!("{items}\nfn go(fault: &Fault) -> &(dyn Shape + 'static)"),
        body,
    );
}

#[test]
fn an_await_makes_a_future_and_asks_it() {
    let body = "\
let a = Later.await; // std IntoFuture::into_future, Later::poll
let b = Order.await; // Order::into_future, Later::poll
let c = async { 1 }.await; // std IntoFuture::into_future
let d = soon().await; // std IntoFuture::into_future
let e = by.await; // std IntoFuture::into_future, std Future::poll, any std Future::poll
let f = hidden().await; // std IntoFuture::into_future, any std Future::poll
let g = of.await; // std IntoFuture::into_future, any std Future::poll";
    let by = "std::pin::Pin<Box<dyn Future<Output = u8>>>";
    check(
        &format!("async fn go<F: Future<Output = u8>>(by: {by}, of: F)"),
        body,
    );
}

/// What is called is behind a `deref` of ours.
#[test]
fn a_called_value_can_be_behind_a_deref() {
    let body = "\
jar(); // Jar::deref
cup.0();
(cup.1)(); // Cup::deref_mut";
    let head = "fn go(jar: Jar<fn()>, mut cup: Cup<(u8, Box<dyn FnMut()>)>)";
    check(head, body);
}

#[test]
fn each_value_that_the_code_has_can_be_dropped() {
    let body = "\
let a = Bell(1); // Bell::drop
let b = &a;
let c = a;
let d = (1, \"a\", b.0);
let e = Some(bell()); // Bell::drop
let f = [(1, bell())]; // Bell::drop
let g = |own: Bell| own.0; // Bell::drop
let h = async { let _own = Bell(1); }; // Bell::drop
let i = move || b.0;
let j = move || { &c; }; // Bell::drop
for x in Bells {} // Bell::drop
bell(); // Bell::drop
let k: fn() -> Bell = bell;
let l = lent.0 + 1;
let m = other::make(); // ? not found";
    check_drops("fn go(bell: fn() -> Bell, lent: &Bell)", body);
}

/// Nothing in the code shows that a type has a `Drop`. So each macro that nobody has read can have written one.
#[test]
fn an_attribute_on_something_else_can_make_a_drop() {
    let body = "\
let a = Bell(1); // Bell::drop
let b = Steps; // ? doubt";
    check_drops("#[other::add]\nfn beside() {}\nfn go()", body);
}

/// Whatever the macro stands on, it can put a `Drop` for another type beside it.
#[test]
fn a_macro_on_any_kind_of_item_can_make_a_drop() {
    let body = "\
let a = Bell(1); // Bell::drop
let b = Steps; // ? doubt";
    for item in [
        "#[derive(other::Add)] struct Z;",
        "#[derive(other::Add)] enum Z { A }",
        "#[derive(other::Add)] union Z { a: u8 }",
        "const _: () = { #[derive(other::Add)] struct Z; };",
        "#[other::add] struct Z;",
        "#[other::add] enum Z { A }",
        "#[other::add] union Z { a: u8 }",
        "#[other::add] trait Z {}",
        "trait Z { #[other::add] fn z(); }",
        "trait Z { #[other::add] const Z: u8; }",
        "trait Z { #[other::add] type Z; }",
        "#[other::add] impl Low {}",
        "impl Low { #[other::add] fn z() {} }",
        "impl Low { #[other::add] const Z: u8 = 1; }",
        "#[other::add] type Z = u8;",
        "#[other::add] const Z: u8 = 1;",
        "#[other::add] static Z: u8 = 1;",
        "#[other::add] use std::fmt;",
        "#[other::add] mod z {}",
        "mod z { #[other::add] fn z() {} }",
        "#[other::add] macro_rules! z { () => {} }",
        "#[other::add] extern \"C\" {}",
        "#[other::add] extern crate std as z;",
    ] {
        check_drops(&format!("{item}\nfn go()"), body);
    }
}

/// An impl in a function counts for the whole package, and rustc runs the `Drop` that such a macro makes there.
#[test]
#[ignore = "a macro on an item in a function counts for nothing outside of it (R28 in protection-gaps.md)"]
fn a_macro_on_an_item_in_a_function_can_make_a_drop() {
    let body = "\
let a = Bell(1); // Bell::drop
let b = Steps; // ? doubt";
    for item in ["#[derive(other::Add)] struct Z;", "#[other::add] fn y() {}"] {
        check_drops(&format!("fn z() {{ {item} }}\nfn go()"), body);
    }
}

/// The `'a` of the macro is not the one around it. So the first `break` gives the block its type, and `&cup` has to become it.
#[test]
fn a_label_of_a_macro_is_its_own() {
    let body = "\
macro_rules! m { ($e:expr) => { 'a: { $e; if no { break 'a; } } } }
let s = 'a: { m!(if no { break 'a &lamp; }); &cup }; // Cup::deref";
    check("fn go(no: bool, lamp: Lamp, cup: Cup<Lamp>)", body);
}

/// It is dropped here only if another drop panics.
#[test]
fn what_the_caller_gets_is_dropped_here_only_beside_another_drop() {
    check_drops("fn go() -> Bell", "Bell(1)");
    let body = "\
let a = Bell(1); // Bell::drop
Bell(2) // Bell::drop";
    check_drops("fn go() -> Bell", body);
}

/// The `&mut Lamp` in the cup is taken as it is.
#[test]
fn a_method_that_takes_what_a_type_leads_to_changes_it() {
    let body = "\
cup.change(); // Cup::deref_mut
cup.read(); // Cup::deref
shared.read(); // Cup::deref";
    check("fn go(mut cup: Cup<&mut Lamp>, shared: Cup<&Lamp>)", body);
}

#[test]
fn what_is_not_known_is_a_gap() {
    let body = "\
let a = x.size; // ? doubt about a type
let b = -x; // ? doubt about a type
read(&x); // ? doubt about a type
let c = *x; // ? doubt about a type";
    check("fn go(x: other::Lamp)", body);
}

/// What `--between` found first, with the types of `std` that lead to something else.
#[test]
fn the_pointers_of_std_run_their_deref() {
    let body = "\
let a = part[0]; // std Deref::deref
let b = part[at as usize].clone(); // std Deref::deref
let c = [all, rest].concat(); // std Deref::deref
let d = [&cup, &lamp]; // Cup::deref
let e = [rest, all].concat(); // std Deref::deref
let f = shared.size.count_ones(); // std Deref::deref
let g = &shared.all; // std Deref::deref
call(&lamp); // std Deref::deref
let h = if yes { &name } else { text }; // std Deref::deref
let i = match yes { true => &name, false => text }; // std Deref::deref";
    let head = "fn go(part: std::rc::Rc<[u8]>, at: u8, all: &Vec<u8>, rest: &[u8], shared: std::sync::Arc<Lamp>, \
        call: std::sync::Arc<dyn Fn(&Lamp)>, cup: Cup<Lamp>, lamp: Lamp, yes: bool, name: String, text: &str)";
    check(head, body);
}

/// Which `*` is added depends on a type that nobody knows, also if it is that of another value.
#[test]
fn what_is_added_by_an_unknown_type_is_a_gap() {
    let body = "\
let a = [all, x]; // ? doubt about a type, ? doubt about a type
let b = [all, all, x]; // ? doubt about a type, ? doubt about a type, ? doubt about a type
let c = match yes { true => all, false => x }; // ? doubt about a type, ? doubt about a type
let d = x[0]; // ? doubt about a type, ? doubt about a type, Lamp::index, ? doubt about a type, ? doubt about a type
x(1); // ? doubt about a type
let e = [1, 2];
let f = [all, all];";
    check("fn go(x: other::Lamp, all: &Vec<u8>, yes: bool)", body);
}

/// The name of a type in a package that nobody has read can be an alias for a reference.
#[test]
fn a_name_of_another_package_can_be_a_reference() {
    let body = "\
let a: serde::Lamp = &cup; // ? type of another package
let b: &Lamp = far; // ? type of another package
let c: serde::Cup = far; // ? type of another package
let d: serde::Lamp = far;
let e: serde::Lamp = &lamp;
let f: serde::Lamp = Lamp { size: 1, all };";
    check(
        "fn go(cup: Cup<Lamp>, lamp: Lamp, far: serde::Lamp, all: Vec<u8>)",
        body,
    );
}

/// For rustc, `(a, b) = value` is `let (x, y) = value; a = x; b = y;`, so each part is converted.
#[test]
fn each_part_of_an_assigned_value_is_converted() {
    let body = "\
(a, _) = (&cup, 1); // Cup::deref
(a, _) = (&lamp, 1);
[a, ..] = [&cup, &cup]; // Cup::deref
(a, n) = (&cup, 2); // Cup::deref
(a, _) = (make!(), 1); // ? type of a macro call
(s, _) = (&mut cup, 1); // Cup::deref_mut
(n, _) = (1, 1);";
    check(
        "fn go<'x>(mut a: &'x Lamp, mut s: &'x mut Lamp, mut n: u8, mut cup: Cup<Lamp>, lamp: Lamp)",
        body,
    );
}
