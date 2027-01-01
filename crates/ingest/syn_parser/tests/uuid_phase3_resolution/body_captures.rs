//! What closures take from the code around them, and how they can be called. rustc judges each line of these tests.

use std::process::Command;

use ploke_core::Answer;
use syn_parser::GraphAccess;
use syn_parser::parser::bodies::BodyOwnerId;
use syn_parser::parser::nodes::GraphNode;
use syn_parser::resolve::impls::{Arg, ParamKey, Ty, impls_of_trees};

use super::body_names::{parse_in, reports};
use super::body_types::short;

const ITEMS: &str = "\
pub struct Text(u8);
impl Text {
pub fn new() -> Self { Text(1) }
pub fn len(&self) -> usize { 1 }
pub fn push(&mut self, x: char) {}
}
impl PartialEq for Text { fn eq(&self, other: &Self) -> bool { true } }
impl Clone for Text { fn clone(&self) -> Self { Text(1) } }
pub enum Maybe<T> { Some(T), None }
pub struct Lamp { pub level: u8, pub name: Text, pub pair: (Text, Text), pub at: [Text; 2] }
impl Lamp {
pub fn read(&self) {}
pub fn change(&mut self) {}
pub fn end(self) {}
}
pub struct Guard { pub name: Text, pub level: u8 }
impl Drop for Guard { fn drop(&mut self) {} }
#[repr(packed)]
pub struct Tight { pub level: u8, pub wide: u32 }
pub union Either { pub small: u8, pub wide: u32 }
pub enum Mode { Off, Dim(Text) }
pub enum Only { One(Text, u8) }
pub struct Unit;
pub struct Smart(Text);
impl std::ops::Deref for Smart { type Target = Text; fn deref(&self) -> &Text { &self.0 } }
impl std::ops::DerefMut for Smart { fn deref_mut(&mut self) -> &mut Text { &mut self.0 } }
pub struct Shelf(Text);
impl std::ops::Index<u8> for Shelf { type Output = Text; fn index(&self, _: u8) -> &Text { &self.0 } }
impl std::ops::IndexMut<u8> for Shelf { fn index_mut(&mut self, _: u8) -> &mut Text { &mut self.0 } }
pub struct Case<T>(T);
impl<T> std::ops::Deref for Case<T> { type Target = T; fn deref(&self) -> &T { &self.0 } }
impl<T> std::ops::DerefMut for Case<T> { fn deref_mut(&mut self) -> &mut T { &mut self.0 } }
pub trait Long { fn long(&self) -> u8; fn cut(&mut self) {} }
impl Long for [Text] { fn long(&self) -> u8 { 1 } }
pub struct Room { pub shelf: Shelf, pub lent: &'static Shelf, pub few: [Text; 2], pub smart: Smart }
pub fn eat<T>(x: T) {}
pub struct List<T>(T);
pub fn listed<T>(x: &Vec<T>) -> List<T> { loop {} } pub fn empty<T>() -> List<T> { loop {} }
pub fn put<T>(x: &mut List<T>, y: T) {} pub fn alike<T>(x: List<T>, y: (T,)) {}
pub fn read() -> (&'static Text,) { loop {} } pub fn all() -> (&'static mut Text,) { loop {} }
pub fn view(x: &Text) {}
pub fn edit(x: &mut Text) {}
pub fn lamp() -> Lamp { loop {} }
pub fn guard() -> Guard { loop {} }
pub fn mode() -> Mode { loop {} }
pub struct Tag { pub text: &'static Text } pub struct Mark(&'static Text); pub type Alias = Link<'static>;
pub struct Link<'a> { pub text: &'a Text } pub struct Loop<'a>(&'a Text); pub enum Knot<'a> { One(&'a Text), Two { text: &'a Text }, Three(&'static Text) }
pub struct Any<T> { pub text: T } pub struct Both { pub all: &'static &'static Text } pub struct Row { pub all: &'static [Text] }
pub fn still(x: &'static Text) {} pub fn named<'a>(x: &'a Text) {} pub fn early<'a>(x: &'a Text) where 'a: 'static {}
pub fn alike_to<T>(x: &mut T, y: T) {}
pub trait Hold<'a> { fn hold(&self, x: &'a Text) {} fn lend(&self, x: &Text) {} fn keep(&self, x: &'static Text) {} }
pub struct Hand; impl Hold<'_> for Hand { fn keep(&self, x: &Text) {} }
";

/// Each line `let a = || ..; // Fn(&u8)` has a closure. Behind `//` stands how it can be called and what it takes, or
/// `? cause = Fn(&u8)` where ploke does not know it.
#[track_caller]
fn check(edition: &str, head: &str, body: &str) {
    check_beside(edition, "", head, body);
}

/// The same with items that only rustc sees, such as a `mod other` that is a package for ploke, which nobody has read.
#[track_caller]
fn check_beside(edition: &str, unread: &str, head: &str, body: &str) {
    check_in(edition, ("pub fn", unread, ""), head, body);
}

/// The same with what stands before `go`, such as the start of an impl, and after it.
#[track_caller]
fn check_in(edition: &str, (before, unread, after): (&str, &str, &str), head: &str, body: &str) {
    let text = format!("#![allow(warnings)]\n{ITEMS}{before} go{head} {{\n{body}\n}}\n{after}");
    let output = parse_in(edition, &text);
    let graph = output.merged_graph.as_ref().expect("a graph");
    let impls = impls_of_trees(graph, &output.module_trees).expect("impls");
    let functions = graph.functions().iter();
    let functions = functions.map(|node| {
        (
            node.name(),
            BodyOwnerId::from(node.id),
            &node.generic_params,
        )
    });
    let methods = graph.impls().iter().flat_map(|node| &node.methods);
    let methods = methods.map(|node| (node.name(), node.id.into(), &node.generic_params));
    let go = functions.chain(methods).find(|(name, ..)| *name == "go");
    let (_, go, params) = go.expect("`fn go`");
    let all = reports(&output);
    let report = all.iter().find(|one| one.owner == go);
    let report = report.expect("the code of `go`");
    let ploke = |name: &str| {
        let mut locals = report.code.locals.iter();
        let local = locals.find(|(_, local)| report.code.text(local.name) == name);
        let (id, _) = local.expect("a local name");
        let (ty, gaps) = match report.types.local(report.code, id) {
            Answer::All(ty) => (ty, String::new()),
            Answer::AtLeast(more) => (more.found.clone(), more.gaps()[0].label().to_string()),
        };
        let Ty::Code(own) = ty else {
            return format!("? {gaps}");
        };
        match &own.args[..] {
            [Arg::Type(Ty::Builtin(kind)), Arg::Type(captures)] => {
                let mut captures = short(&impls[0].text(captures));
                for param in params {
                    let own = impls[0].text(&Ty::Param(ParamKey::Own(param.id)));
                    captures = captures.replace(&own, param.kind.name().expect("a name"));
                }
                match captures.contains('_') {
                    true => format!("? {gaps}"),
                    false => format!("{}{captures}", trait_of(kind)),
                }
            }
            _ => format!("? {gaps}"),
        }
    };

    let dir = tempfile::tempdir().expect("temporary folder");
    let file = dir.path().join("lib.rs");
    std::fs::write(&file, text.clone() + unread).expect("source");
    let run = |args: &[&str]| {
        let mut rustc = Command::new("rustc");
        rustc.args([&format!("--edition={edition}"), "--crate-type=lib"]);
        rustc.args(args).current_dir(dir.path()).arg(&file);
        rustc
            .env("RUSTC_BOOTSTRAP", "1")
            .output()
            .expect("rustc runs")
    };
    let checked = run(&["--emit=metadata"]);
    let errors = String::from_utf8_lossy(&checked.stderr);
    assert!(checked.status.success(), "{errors}");
    let tree = run(&["-Zunpretty=thir-tree"]);
    let tree = String::from_utf8_lossy(&tree.stdout).into_owned();

    let within = match before.contains("async") {
        true => "go::{closure#0}",
        false => "go",
    };
    let mut wrong = Vec::new();
    let lines = body.lines().filter_map(|line| line.split_once(" // "));
    let mut count = 0;
    for (number, (line, said)) in lines.enumerate() {
        let name = line.trim_start_matches("let ").trim_start_matches("mut ");
        let name = name.split(' ').next().expect("a name");
        let (own, judge) = said.split_once(" = ").unwrap_or((said, said));
        let found = (ploke(name), rustc_type(&tree, within, number));
        if (own, judge) != (found.0.as_str(), found.1.as_str()) {
            wrong.push(format!("{line}\n  ploke {}\n  rustc {}", found.0, found.1));
        }
        count += 1;
    }
    assert!(count > 0, "nothing is asked");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn trait_of(kind: &str) -> &'static str {
    match kind {
        "i8" => "Fn",
        "i16" => "FnMut",
        "i32" => "FnOnce",
        other => panic!("{other} is no kind"),
    }
}

/// From `Closure(DefId(0:31 ~ lib[abd5]::go::{closure#1}), [i8, Binder { .. }, (u8,)])`.
/// `within` is the code around it: that of an `async fn` is a closure itself.
fn rustc_type(tree: &str, within: &str, number: usize) -> String {
    let id = format!("::{within}::{{closure#{number}}}), [");
    let mut starts = tree.match_indices(&id);
    let is_type = |at: usize| {
        tree[..at]
            .rsplit_once("DefId(")
            .is_some_and(|own| own.0.ends_with("Closure("))
    };
    let (at, _) = starts
        .find(|(at, _)| is_type(*at))
        .expect("a type of the closure");
    let args = &tree[at + id.len()..];
    let (kind, rest) = args.split_once(", Binder").expect("a kind");
    let kind = kind.rsplit(", ").next().expect("a kind");
    // The signature ends with `bound_vars: [..] }, `
    let rest = rest.split_once("bound_vars: [").expect("a signature").1;
    let captures = rest.split_once("] }, ").expect("captures").1;
    let end = captures.find(")])").expect("an end");
    let mut captures = captures[..=end].to_string();
    for part in [
        "'{erased} ",
        "Binder { value: ",
        ", bound_vars: []",
        " }",
        "_usize",
        ", std::alloc::Global",
        "/#0",
        "/#1",
        "/#2",
    ] {
        captures = captures.replace(part, "");
    }
    format!("{}{}", trait_of(kind), short(&captures))
}

/// `consume_or_copy` and the borrows of `expr_use_visitor.rs`.
#[test]
fn what_the_code_does_decides() {
    check(
        "2021",
        "(a: Text, mut b: Text, c: u8, mut d: u8, e: &Text, f: &mut Text)",
        "\
let t01 = || a.len(); // Fn(&Text,)
let t02 = || { c; }; // Fn(&u8,)
let t03 = move || { c; }; // Fn(u8,)
let t04 = move || { Text::new(); }; // Fn()
let t05 = move || e.len(); // Fn(&Text,)
let t06 = || e.len(); // Fn(&Text,)
let t07 = || eat(e); // Fn(&&Text,)
let t08 = || d += 1; // FnMut(&mut u8,)
let t09 = || d = c; // FnMut(&mut u8, &u8)
let t10 = || b.push('x'); // FnMut(&mut Text,)
let t11 = || edit(&mut b); // FnMut(&mut Text,)
let t12 = || f.push('x'); // FnMut(&mut Text,)
let t13 = || edit(f); // FnMut(&mut Text,)
let t14 = || f.len(); // Fn(&Text,)
let t15 = || view(f); // Fn(&Text,)
let t16 = || { let x: &Text = &a; x.len() }; // Fn(&Text,)
let t17 = || d as u32; // Fn(&u8,)
let t18 = || if c > d { a.len() } else { 0 }; // Fn(&u8, &u8, &Text)
let t19 = || a == *e; // Fn(&Text, &Text)
let t20 = || -> &Text { &a }; // Fn(&Text,)
let t21 = || -> &Text { e }; // Fn(&Text,)
let t22 = || [c]; // Fn(&u8,)
let t23 = || (c, e); // Fn(&u8, &&Text)
let t24 = || { let x = &*f; x.len() }; // Fn(&Text,)
let t25 = || { let x: &mut Text = f; x.len() }; // FnMut(&mut Text,)
let t26 = || { let a = 1; a }; // Fn()
let t27 = |a: u8| a; // Fn()
let t28 = || [e; 2]; // Fn(&&Text,)
let t29 = || match c { 1 => 2, x => x }; // Fn(&u8,)
let t30 = || match a { _ => 1 }; // Fn()
let t31 = || { let _ = a; }; // Fn()
let t32 = || { let x = f; }; // FnOnce(&mut Text,)
let t35 = move || a.len(); // Fn(Text,)
let t36 = || { b; }; // FnOnce(Text,)",
    );
}

/// Only the part that is used is taken (RFC 2229), as far as the rules in `upvar.rs` allow.
#[test]
fn parts_of_a_variable_are_taken() {
    check(
        "2021",
        "(lamp: Lamp, mut own: Lamp, by: &Lamp, to: &mut Lamp, last: &mut Lamp, boxed: Box<Lamp>, deep: &mut &mut Lamp, raw: *mut Lamp, \
         guard: Guard, tight: Tight, either: Either, many: &[Lamp], both: (Lamp, Lamp), smart: Smart, mut other: Smart)",
        "\
let t01 = || lamp.name.len(); // Fn(&Text,)
let t02 = || own.level = 1; // FnMut(&mut u8,)
let t03 = || by.name.len(); // Fn(&Lamp,)
let t04 = || by.pair.0.len(); // Fn(&Lamp,)
let t05 = || to.name.push('x'); // FnMut(&mut Text,)
let t06 = || to.name.len(); // Fn(&Text,)
let t07 = move || last.name.len(); // Fn(&mut Lamp,)
let t08 = move || by.name.len(); // Fn(&Lamp,)
let t09 = || deep.level = 1; // FnMut(&mut u8,)
let t10 = || boxed.name.len(); // Fn(&Text,)
let t11 = move || boxed.name.len(); // Fn(Box<Lamp>,)
let t12 = || unsafe { (*raw).level }; // Fn(&*mut Lamp,)
let t13 = || unsafe { (*raw).level = 1 }; // Fn(&*mut Lamp,)
let t14 = || guard.level; // Fn(&u8,)
let t15 = move || guard.name.len(); // Fn(Guard,)
let t16 = || { tight.wide; }; // Fn(&Tight,)
let t17 = || unsafe { either.small }; // Fn(&Either,)
let t18 = || lamp.at[0].len(); // Fn(&[Text; 2],)
let t19 = || many[0].level; // Fn(&[Lamp],)
let t20 = || (both.0.name.len(), both.1.level); // Fn(&Text, &u8)
let t21 = || (both.1.level, both.0.name.len()); // Fn(&Text, &u8)
let t22 = || (both.1.level, &both); // Fn(&(Lamp, Lamp),)
let t23 = || (&both, both.1.level); // Fn(&(Lamp, Lamp),)
let t24 = || { own.pair.0.push('x'); own.pair.1.len() }; // FnMut(&mut Text, &Text)
let t25 = || { own.pair.0.push('x'); own.pair.clone() }; // FnMut(&mut (Text, Text),)
let t26 = || smart.len(); // Fn(&Smart,)
let t27 = || other.push('x'); // FnMut(&mut Smart,)
let t28 = || { *other = Text::new(); }; // FnMut(&mut Smart,)
let t29 = || { own.change(); }; // FnMut(&mut Lamp,)
let t30 = || { by.read(); }; // Fn(&Lamp,)
let t31 = || { to.change(); }; // FnMut(&mut Lamp,)
let t32 = || { to.pair = (Text::new(), Text::new()); }; // FnMut(&mut (Text, Text),)
let t33 = || Lamp { level: 2, ..own }; // FnOnce(Text, (Text, Text), [Text; 2])
let t34 = || { both.0.name; both.1.end(); }; // FnOnce(Text, Lamp)",
    );
}

/// `x[i]` and `*x` that are calls: the method behind them says whether they change `x`. What methods an array has only `std` says.
#[test]
fn a_method_says_how_the_places_before_it_are_taken() {
    check(
        "2021",
        "(mut lamp: Lamp, mut shelf: Shelf, mut case: Case<Lamp>, mut lent: Case<&mut Text>, mut deep: Case<Shelf>, \
         near: &usize, far: &usize)",
        "\
let t01 = || lamp.at.long(); // ? doubt about a type = Fn(&[Text; 2],)
let t02 = || lamp.at.cut(); // ? doubt about a type = FnMut(&mut [Text; 2],)
let t03 = || shelf[1].len(); // Fn(&Shelf,)
let t04 = || shelf[1].push('x'); // FnMut(&mut Shelf,)
let t05 = || case.name.len(); // Fn(&Case<Lamp>,)
let t06 = || case.name.push('x'); // FnMut(&mut Case<Lamp>,)
let t07 = || case.at.long(); // ? doubt about a type = Fn(&Case<Lamp>,)
let t08 = || case.at.cut(); // ? doubt about a type = FnMut(&mut Case<Lamp>,)
let t09 = || lent.len(); // Fn(&Case<&mut Text>,)
let t10 = || lent.push('x'); // FnMut(&mut Case<&mut Text>,)
let t11 = || deep[1].len(); // Fn(&Case<Shelf>,)
let t12 = || deep[1].push('x'); // FnMut(&mut Case<Shelf>,)
let t13 = |at: &&usize| *at <= near; // Fn(&usize,)
let t14 = |at: &&usize| *at == near; // Fn(&&usize,)
let t15 = |at: &usize| *at == *near; // Fn(&usize,)",
    );
}

/// `x[i]` through references: a call takes what has the `Index`, as `&*x`, and an array or slice is a place.
#[test]
fn an_index_takes_what_has_it() {
    let head = "(shelf: Shelf, by: &Shelf, to: &mut Shelf, last: &mut Shelf, deep: &&Shelf, both: &&mut Shelf, boxed: Box<Shelf>, \
         near: &Case<Shelf>, room: &Room, hall: &mut Room, own: Room, few: &[Text; 2], many: &mut [Text], parts: &&[Text], id: &u8)";
    check(
        "2021",
        head,
        "\
let t01 = || &shelf[1]; // Fn(&Shelf,)
let t02 = || &by[1]; // Fn(&Shelf,)
let t03 = |at: u8| &by[at]; // Fn(&Shelf,)
let t04 = || { by[*id].len() }; // Fn(&Shelf, &u8)
let t05 = || to[1].len(); // Fn(&Shelf,)
let t06 = || to[1].push('x'); // FnMut(&mut Shelf,)
let t07 = || { to[1] = Text::new(); }; // FnMut(&mut Shelf,)
let t08 = || { let x = &mut to[1]; x.push('x') }; // FnMut(&mut Shelf,)
let t09 = || &deep[1]; // Fn(&Shelf,)
let t10 = || both[1].len(); // Fn(&Shelf,)
let t11 = || boxed[1].len(); // Fn(&Shelf,)
let t12 = || &near[1]; // Fn(&Case<Shelf>,)
let t13 = || &room.shelf[1]; // Fn(&Room,)
let t14 = || hall.shelf[1].len(); // Fn(&Shelf,)
let t15 = || hall.shelf[1].push('x'); // FnMut(&mut Shelf,)
let t16 = || own.shelf[1].len(); // Fn(&Shelf,)
let t17 = || room.lent[1].len(); // Fn(&Shelf,)
let t18 = || few[0].len(); // Fn(&[Text; 2],)
let t19 = || many[0].len(); // Fn(&[Text],)
let t20 = || many[0].push('x'); // FnMut(&mut [Text],)
let t21 = || parts[0].len(); // Fn(&[Text],)
let t22 = || room.few[0].len(); // Fn(&Room,)
let t23 = || matches!(by[*id], Text(1)); // Fn(&Shelf, &u8)
let t24 = || { let x = || &by[1]; x().len() }; // Fn(&Shelf,)
let t25 = || { let mut x = || to[1].push('x'); x() }; // FnMut(&mut Shelf,)
let t26 = || { let x = move || &by[1]; x().len() }; // Fn(&&Shelf,)
let t27 = move || by[1].len(); // Fn(&Shelf,)
let t28 = move || deep[1].len(); // Fn(&&Shelf,)
let t29 = move || room.shelf[1].len(); // Fn(&Room,)
let t30 = move || last[1].push('x'); // FnMut(&mut Shelf,)",
    );
    check(
        "2018",
        head,
        "\
let t01 = || &by[1]; // Fn(&&Shelf,)
let t02 = || to[1].len(); // Fn(&&mut Shelf,)
let t03 = || to[1].push('x'); // FnMut(&mut &mut Shelf,)
let t04 = || few[0].len(); // Fn(&&[Text; 2],)
let t05 = || &room.shelf[1]; // Fn(&&Room,)
let t06 = || { let x = || &by[1]; x().len() }; // Fn(&&Shelf,)
let t07 = move || by[1].len(); // Fn(&Shelf,)
let t08 = move || last[1].push('x'); // FnMut(&mut Shelf,)",
    );
}

/// The same for `*x`, fields and methods.
#[test]
fn a_step_through_a_reference_takes_what_is_behind_it() {
    let head = "(by: &Smart, to: &mut Smart, last: &mut Smart, deep: &&Text, near: &Case<Lamp>, lent: &mut Case<Lamp>, room: &Room, \
         hall: &mut Room, own: Room, cases: &Case<Case<Lamp>>, boxed: &Box<Lamp>)";
    check(
        "2021",
        head,
        "\
let t01 = || by.len(); // Fn(&Smart,)
let t02 = || (*by).len(); // Fn(&Smart,)
let t03 = || (**by).len(); // Fn(&Smart,)
let t04 = || to.len(); // Fn(&Smart,)
let t05 = || to.push('x'); // FnMut(&mut Smart,)
let t06 = || { **to = Text::new(); }; // FnMut(&mut Smart,)
let t07 = || deep.len(); // Fn(&Text,)
let t08 = || near.level; // Fn(&Case<Lamp>,)
let t09 = || near.name.len(); // Fn(&Case<Lamp>,)
let t10 = || lent.name.push('x'); // FnMut(&mut Case<Lamp>,)
let t11 = || room.smart.len(); // Fn(&Room,)
let t12 = || hall.smart.len(); // Fn(&Smart,)
let t13 = || hall.smart.push('x'); // FnMut(&mut Smart,)
let t14 = || own.smart.len(); // Fn(&Smart,)
let t15 = || cases.name.len(); // Fn(&Case<Case<Lamp>>,)
let t16 = || boxed.name.len(); // Fn(&Text,)
let t17 = || view(by); // Fn(&Smart,)
let t18 = || edit(to); // FnMut(&mut Smart,)
let t19 = || { let x = || by.len(); x() }; // Fn(&Smart,)
let t20 = move || by.len(); // Fn(&Smart,)
let t21 = move || deep.len(); // Fn(&&Text,)
let t22 = move || last.push('x'); // FnMut(&mut Smart,)
let t23 = move || near.name.len(); // Fn(&Case<Lamp>,)",
    );
}

/// Code that nobody has read can have an `Index` for `&Shelf`, and then that one is taken. What is certain without it stays.
#[test]
fn an_index_that_nobody_has_read_can_take_the_reference() {
    let none = "macro_rules! items { () => {} }";
    let index = "macro_rules! items { () => {
        impl std::ops::Index<u8> for &Shelf { type Output = Text; fn index(&self, _: u8) -> &Text { loop {} } }
        impl std::ops::Index<u8> for &mut Shelf { type Output = Text; fn index(&self, _: u8) -> &Text { loop {} } }
    } }";
    for (made, taken, other) in [(none, "Shelf", "Shelf"), (index, "&Shelf", "&mut Shelf")] {
        let other_mod = format!("pub mod other {{ {made} pub(crate) use items; }}");
        check_beside(
            "2021",
            &other_mod,
            "(own: Shelf, by: &Shelf, to: &mut Shelf, few: &[Text; 2], many: &[Text], id: &u8)",
            &format!(
                "other::items! {{}}
let t01 = || {{ &by[1u8]; }}; // ? doubt about a type = Fn(&{taken},)
let t02 = || {{ &by[*id]; }}; // ? doubt about a type = Fn(&{taken}, &u8)
let t03 = || {{ &to[1u8]; }}; // ? doubt about a type = Fn(&{other},)
let t04 = move || {{ &by[1u8]; }}; // ? doubt about a type = Fn(&Shelf,)
let t05 = || {{ &few[0usize]; }}; // Fn(&[Text; 2],)
let t06 = || {{ &many[0usize]; }}; // Fn(&[Text],)
let t07 = || {{ &own[1u8]; }}; // Fn(&Shelf,)"
            ),
        );
    }
}

/// How often `*` is added to become a `&Text`, a type that nobody has read does not say.
#[test]
fn a_conversion_through_a_type_that_nobody_has_read_is_open() {
    check_beside(
        "2021",
        "pub mod other { pub type Thing = super::Text; }",
        "<H: std::ops::Deref<Target = other::Thing>>(a: &&H, b: &&Smart, c: &&mut Case<Text>, d: &[Text; 2], e: &&Box<Text>)",
        "\
let t01 = || view(a); // ? doubt about a type = Fn(&H,)
let t02 = || view(b); // Fn(&Smart,)
let t03 = || view(c); // Fn(&Case<Text>,)
let t04 = || { let x: &[Text] = d; }; // Fn(&[Text; 2],)
let t05 = || view(e); // Fn(&Text,)",
    );
}

/// For ploke, which does not know `Ordering` here, `lamp` could come from there.
#[test]
fn a_name_that_may_be_an_imported_one_is_a_gap() {
    check(
        "2021",
        "(lamp: Lamp)",
        "\
let t01 = { use std::cmp::Ordering::*; || lamp.name.len() }; // ? several things = Fn(&Text,)
let t02 = { use std::cmp::Ordering::*; || { let lamp = 1; lamp } }; // Fn()",
    );
}

#[test]
fn patterns_take_what_they_bind() {
    check(
        "2021",
        "(mode: Mode, by: &Mode, to: &mut Mode, only: Only, pair: (Text, u8), few: [Text; 2], many: &[Text], \
         some: Maybe<u8>, name: &str, lamp: Lamp, two: &(Text, u8), edit: &mut (Text, u8))",
        "\
let t01 = || match &mode { Mode::Off => 1, Mode::Dim(x) => x.len() }; // Fn(&Mode,)
let t02 = || match by { Mode::Off => 1, Mode::Dim(x) => x.len() }; // Fn(&Mode,)
let t03 = || match to { Mode::Off => 1, Mode::Dim(x) => { x.push('x'); 2 } }; // FnMut(&mut Mode,)
let t04 = || match mode { Mode::Off => 1, Mode::Dim(_) => 2 }; // Fn(&Mode,)
let t05 = || { let Only::One(x, _) = &only; x.len() }; // Fn(&Only,)
let t06 = || { let Only::One(_, x) = only; x }; // Fn(&u8,)
let t07 = || { let (_, x) = pair; x }; // Fn(&u8,)
let t08 = || { let (ref x, _) = pair; x.len() }; // Fn(&Text,)
let t09 = || { let [x, _] = &few; x.len() }; // Fn(&[Text; 2],)
let t10 = || match many { [] => 1, [x, ..] => x.len() }; // Fn(&[Text],)
let t11 = || if let Maybe::Some(x) = some { x } else { 1 }; // Fn(&Maybe<u8>,)
let t12 = || match some { Maybe::Some(1) => 1, _ => 2 }; // Fn(&Maybe<u8>,)
let t13 = || match name { \"a\" => 1, _ => 2 }; // Fn(&&str,)
let t14 = || { let Lamp { level, name: ref x, .. } = lamp; level }; // Fn(&u8, &Text)
let t15 = || { let (x, y) = two; x.len() }; // Fn(&(Text, u8),)
let t16 = || { let (x, y) = edit; x.push('x') }; // FnMut(&mut Text, &mut u8)
let t17 = || match pair.1 { 0..=3 => 1, x if x > 7 => 2, _ => 3 }; // Fn(&u8,)
let t18 = || { let &(ref x, y) = two; y }; // Fn(&(Text, u8),)
let t19 = || matches!(by, Mode::Off); // Fn(&Mode,)
let t20 = || { let (x, _) = pair; x }; // FnOnce(Text,)
let t21 = || match mode { Mode::Off => Text::new(), Mode::Dim(x) => x }; // FnOnce(Mode,)
let t22 = || { let [x, _] = few; x }; // FnOnce([Text; 2],)",
    );
}

#[test]
fn closures_in_closures_and_calls_of_values() {
    check(
        "2021",
        "<F: Fn(u8) -> u8, G: FnMut(), H: FnOnce()>(f: F, mut g: G, h: H, by: &F, to: &mut G, point: fn(u8) -> u8, \
         boxed: Box<F>, mut a: Text, b: Text, c: u8)",
        "\
let t01 = || f(1); // Fn(&F,)
let t02 = || g(); // FnMut(&mut G,)
let t03 = || by(1); // Fn(&F,)
let t04 = || to(); // FnMut(&mut G,)
let t05 = || point(1); // Fn(&fn(u8) -> u8,)
let t06 = || boxed(1); // Fn(&Box<F>,)
let t07 = || { let x = || a.len(); x() }; // Fn(&Text,)
let t08 = || { let mut x = || a.push('x'); x(); }; // FnMut(&mut Text,)
let t09 = || { let x = move || c; x() }; // Fn(&u8,)
let t10 = move || { let x = || c; x() }; // Fn(u8,)
let t11 = || { let d = 1; let x = || d; x() }; // Fn()
let t12 = || { let y = async { a.len() }; }; // Fn(&Text,)
let t13 = || h(); // FnOnce(H,)
let t14 = || { let x = move || b.len(); x() }; // FnOnce(Text,)",
    );
}

/// Before 2021, each variable that is named is taken whole.
#[test]
fn older_editions_take_whole_variables() {
    check(
        "2018",
        "(lamp: Lamp, mut own: Lamp, to: &mut Lamp, name: Text, pair: (Text, u8))",
        "\
let t01 = || lamp.name.len(); // Fn(&Lamp,)
let t02 = || own.level = 1; // FnMut(&mut Lamp,)
let t03 = || to.level = 1; // FnMut(&mut &mut Lamp,)
let t04 = || to.level; // Fn(&&mut Lamp,)
let t05 = || { let _ = name; }; // Fn(&Text,)
let t06 = move || { let _ = pair.1; }; // Fn((Text, u8),)
let t07 = || { lamp.name; }; // FnOnce(Lamp,)",
    );
}

/// A `&T` that goes to a `&T` is a new reference, and then only `*x` is taken, unless both have the same lifetime where they are
/// declared (`coerce_to_ref`). It is that of `x` itself that counts, and not that of its value.
#[test]
fn a_reference_with_the_same_lifetime_is_taken_itself() {
    check(
        "2021",
        "<'a>(x: &'static Text, y: &Text, z: &'a Text, tag: Tag, any: Any<&'static Text>, all: &'static &'static Text, row: &'static [Text])",
        "\
let t01 = || { Tag { text: x }; }; // Fn(&&Text,)
let t02 = || { Mark(x); }; // Fn(&&Text,)
let t03 = || { Knot::Three(x); }; // Fn(&&Text,)
let t04 = || still(x); // Fn(&&Text,)
let t05 = || { let y: &'static Text = x; }; // Fn(&&Text,)
let t06 = || { let y: &'static Text = { { x } }; }; // Fn(&&Text,)
let t07 = || -> &'static Text { x }; // Fn(&&Text,)
let t08 = || -> &'static Text { return x; }; // Fn(&&Text,)
let t09 = || { x as &'static Text; }; // Fn(&&Text,)
let t10 = || { Tag { text: tag.text }; }; // Fn(&&Text,)
let t11 = || { Row { all: row }; }; // Fn(&&[Text],)
let t12 = || { let inner = || still(x); inner() }; // Fn(&&Text,)
let t13 = || { Link { text: x }; }; // Fn(&Text,)
let t14 = || { Loop(x); }; // Fn(&Text,)
let t15 = || { Knot::One(x); Knot::Two { text: x }; }; // Fn(&Text,)
let t16 = || named(x); // Fn(&Text,)
let t17 = || early(x); // Fn(&Text,)
let t18 = || { let y: &Text = x; }; // Fn(&Text,)
let t19 = || -> &Text { x }; // Fn(&Text,)
let t20 = || { x as &Text; }; // Fn(&Text,)
let t21 = || Hand.lend(x); // Fn(&Text,)
let t22 = || { fn own(x: &Text) {} own(x) }; // Fn(&Text,)
let t23 = || { fn own(x: &'static Text) {} own(x) }; // Fn(&&Text,)
let t24 = || named(z); // Fn(&Text,)
let t25 = || { Link { text: z }; }; // Fn(&Text,)
let t26 = || { still(x); eat(x) }; // Fn(&&Text,)
let t27 = || { still(x); named(x) }; // Fn(&&Text,)
let t28 = move || still(x); // Fn(&Text,)
let t29 = |own: &'static Text| { let t = || still(own); }; // Fn()
let t30 = || { view(x); x.len() }; // Fn(&Text,)
let t31 = || { [Text::new()]; if x.len() == 1 { x } else { x }; }; // Fn(&&Text,)",
    );
    check(
        "2018",
        "(x: &'static Text)",
        "\
let t01 = || { Tag { text: x }; }; // Fn(&&Text,)
let t02 = || { Link { text: x }; }; // Fn(&&Text,)
let t03 = || { Alias { text: x }; }; // Fn(&&Text,)",
    );
}

/// A `let` without a type has a lifetime of its own, and so has each name in an `async fn`.
#[test]
fn a_name_without_a_written_lifetime_has_a_new_one() {
    check(
        "2021",
        "(x: &'static Text, tag: Tag)",
        "\
let a = x; let b: &Text = x; let c: &'static Text = x; let d = tag.text;
let t01 = || still(a); // Fn(&Text,)
let t02 = || { let y: &'static Text = d; }; // Fn(&Text,)
let t03 = || still(c); // Fn(&&Text,)",
    );
}

/// What nobody has written, or only for a type parameter or an alias, can be either.
#[test]
fn a_lifetime_that_is_not_written_is_open() {
    const WHY: &str = "? whether two lifetimes are the same = ";
    let code = "\
let (own, _) = (x, 1); let c = x;
let t01 = || { Alias { text: x }; }; // Fn(&&Text,)
let t02 = || { Link::<'static> { text: x }; }; // Fn(&&Text,)
let t03 = || early::<'static>(x); // Fn(&&Text,)
let t04 = || still(own); // Fn(&Text,)
let t05 = || still(any.text); // Fn(&&Text,)
let t06 = || { Both { all }; }; // Fn(&&&Text,)
let t07 = || eat::<&Text>(x); // Fn(&Text,)
let t08 = || eat::<&'static Text>(x); // Fn(&&Text,)
let t09 = |at: &Text, mut z: &'static Text| { alike_to(&mut z, x); }; // Fn(&&Text,)
let t10 = || { let mut all = [Text::new().len(); 1]; let y: &'static Text; y = x; }; // Fn(&&Text,)
let t11 = || h.hold(y); // Fn(&H, &&Text)
let t12 = || Hand.keep(x); // Fn(&&Text,)
let t13 = |at: &&u8| *at <= id; // Fn(&u8,)";
    let code = code.replace("// ", &format!("// {WHY}"));
    // Here the method of the trait says it.
    let code = code.replace(&format!("keep(x); // {WHY}"), "keep(x); // ");
    check(
        "2021",
        "<'a, H: Hold<'a>>(x: &'static Text, y: &'a Text, any: Any<&'static Text>, all: &'static &'static Text, h: H, id: &'static u8)",
        &code,
    );
}

/// `Self` has the lifetimes of the impl, and the name of the struct new ones. That two of an impl are the same is not asked.
#[test]
fn the_lifetimes_of_an_impl_are_not_those_of_its_struct() {
    check_in(
        "2021",
        ("impl<'a> Link<'a> { pub fn", "", "}"),
        "(&self, x: &'a Text, y: &Text, z: &'static Text)",
        "\
let t01 = || { Link { text: x }; }; // Fn(&Text,)
let t02 = || { Self { text: x }; }; // ? whether two lifetimes are the same = Fn(&&Text,)
let t03 = || { let y: &'a Text = x; }; // ? whether two lifetimes are the same = Fn(&&Text,)
let t04 = || { Tag { text: z }; }; // Fn(&&Text,)",
    );
}

/// The code of an `async fn` starts with a `let` without a type for each parameter.
#[test]
fn the_parameters_of_an_async_function_have_new_lifetimes() {
    check_in(
        "2021",
        ("pub async fn", "", ""),
        "(x: &'static Text)",
        "\
let y: &'static Text = x;
let t01 = || { Tag { text: x }; }; // Fn(&Text,)
let t02 = || { Tag { text: y }; }; // Fn(&&Text,)",
    );
}

/// A `&mut` that is used as a value is moved.
#[test]
fn a_mutable_reference_is_moved_or_borrowed_again() {
    check(
        "2021",
        "(a: &mut Text, b: &mut Text, c: &mut Text, d: &mut Text)",
        "\
let t01 = || { let x: &Text = a; x.len() }; // Fn(&Text,)
let t02 = || edit(a); // FnMut(&mut Text,)
let t03 = || eat(a); // FnOnce(&mut Text,)
let t04 = move || b.push('x'); // FnMut(&mut Text,)
let t05 = || { let x = c; }; // FnOnce(&mut Text,)
let t06 = || { let x = &mut *d; x.push('x') }; // FnMut(&mut Text,)",
    );
}

/// If only later code says to what a `&mut` is converted, nobody knows whether rustc did know it there: then the `&mut` is a
/// new one, and else the old one is moved.
#[test]
fn what_a_reference_becomes_can_be_known_later() {
    let other = "pub mod other { use super::*; \
        pub fn all() -> Vec<&'static mut Text> { loop {} } pub fn read() -> Vec<&'static Text> { loop {} } }";
    check_beside(
        "2021",
        other,
        "<'a>(a: &'a mut Text, b: &'a mut Text, c: &'a mut Text, d: &'a mut Smart, e: &'a mut Text)",
        "\
let t01 = || { let mut x = listed(&other::read()); put(&mut x, a); alike(x, read()); }; // Fn(&Text,)
let t02 = || { let mut x = listed(&other::all()); put(&mut x, b); alike(x, all()); }; // ? not found = FnMut(&mut Text,)
let t03 = || { let mut x = empty(); put(&mut x, c); alike(x, all()); }; // FnOnce(&mut Text,)
let t04 = || { let mut x = listed(&other::all()); put(&mut x, d); alike(x, all()); }; // FnMut(&mut Smart,)
let t05 = || { let mut x = listed(&other::all()); put(&mut x, e); }; // ? not found = FnMut(&mut Text,)",
    );
}
