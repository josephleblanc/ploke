//! The types of expressions in code: `design-types-in-code.md`. rustc judges each line of these tests.

use std::process::Command;

use ploke_core::Answer;
use syn_parser::parser::bodies::UseKind;
use syn_parser::parser::nodes::GraphNode;
use syn_parser::resolve::impls::impls_of_trees;
use syn_parser::{GraphAccess, ParserOutput};

use super::body_names::{parse_in, parse_with, reports, uses_of_parsed};

const ITEMS: &str = "\
use std::collections::HashMap;
use std::ops::{Range, RangeInclusive};
pub struct Lamp { pub on: bool, pub level: u8, pub name: String }
pub struct Pair<T>(pub T, pub u16);
pub enum Mode { Off, Dim(u8), Named { name: String, at: Pair<u32> } }
pub const TOP: u16 = 2;
pub static LEVEL: i64 = 3;
pub type Pairs = Vec<Pair<u8>>;
impl Lamp {
pub const SIZE: u64 = 4;
pub fn new() -> Self { Self { on: true, level: 1, name: String::new() } }
pub fn level(&self) -> u8 { self.level }
pub fn name(&self) -> &str { &self.name }
pub fn pair(self) -> Pair<Lamp> { Pair(self, 1) }
}
impl<T> Pair<T> {
pub fn first(&self) -> &T { &self.0 }
}
impl std::ops::Add<u8> for Lamp { type Output = Mode; fn add(self, by: u8) -> Mode { Mode::Dim(by) } }
pub trait Shape { fn area(&self) -> f32; }
impl Shape for Lamp { fn area(&self) -> f32 { 1.0 } }
pub fn glow() -> Lamp { Lamp::new() }
pub fn same<T>(x: T) -> T { x }
pub fn find(x: u8) -> Option<Lamp> { None }
pub fn pairs() -> Pairs { Vec::new() }
macro_rules! seven { () => { 7u8 } }
";

/// `Vec<u8>` for `std::vec::Vec<u8>`.
fn short(text: &str) -> String {
    let mut short = String::new();
    for part in text.split_inclusive("::") {
        let is_name = |own: char| own.is_alphanumeric() || own == '_' || own == ':';
        let start = part.rfind(|own| !is_name(own)).map_or(0, |at| at + 1);
        let is_module = part.ends_with("::") && part[start..].starts_with(char::is_lowercase);
        short.push_str(if is_module { &part[..start] } else { part });
    }
    short
}

/// The type of each local name of the function `go`, or `? cause` if ploke does not know it.
fn locals(output: &ParserOutput) -> Vec<(String, String)> {
    let graph = output.merged_graph.as_ref().expect("a graph");
    let impls = impls_of_trees(graph, &output.module_trees).expect("impls");
    let mut functions = graph.functions().iter();
    let go = functions.find(|node| node.name() == "go").expect("`fn go`");
    let all = reports(output);
    let report = all.iter().find(|one| one.owner == go.id.into());
    let report = report.expect("the code of `go`");
    let locals = report.code.locals.iter().map(|(id, local)| {
        let ty = match report.types.local(report.code, id) {
            Answer::All(ty) => short(&impls[0].text(ty)),
            Answer::AtLeast(more) => {
                let gaps = more.gaps().iter().map(|gap| gap.label());
                format!("? {}", gaps.collect::<Vec<_>>().join(", "))
            }
        };
        (report.code.text(local.name).to_string(), ty)
    });
    locals.collect()
}

/// `body` is the code of `fn go(lamp: Lamp, by: &Lamp)`. What stands behind `//` are the types of the names that the line
/// makes: `a: u8 and b: ? cause = i32`, where ploke has none for `b` because of `cause`. rustc has to agree with each type.
#[track_caller]
fn check(body: &str) {
    let text =
        format!("#![allow(warnings)]\n{ITEMS}pub fn go(lamp: Lamp, by: &Lamp) {{\n{body}\n}}\n");
    let found = locals(&parse_in("2021", &text));

    let (mut judged, mut wrong, mut count) = (String::new(), Vec::new(), 0);
    for line in text.lines() {
        judged += line;
        judged += "\n";
        let Some((_, said)) = line.split_once(" // ") else {
            continue;
        };
        for part in said.split(" and ") {
            let (name, said) = part.split_once(": ").expect("a name and its type");
            let (ploke, rustc) = said.split_once(" = ").unwrap_or((said, said));
            count += 1;
            let own: Vec<_> = found.iter().filter(|(own, _)| own == name).collect();
            match own[..] {
                [(_, ty)] if ty == ploke => {}
                _ => wrong.push(format!("{part}, ploke says {own:?}")),
            }
            judged += &format!("is::<{rustc}>(&raw const {name});\n");
        }
    }
    judged += "fn is<T: ?Sized>(_: *const T) {}\n";
    assert!(count > 0, "nothing is asked");

    let dir = tempfile::tempdir().expect("temporary folder");
    let file = dir.path().join("lib.rs");
    std::fs::write(&file, &judged).expect("source");
    let output = Command::new("rustc")
        .args(["--edition=2021", "--crate-type=lib", "--emit=metadata"])
        .arg("--out-dir")
        .args([dir.path(), &file])
        .output()
        .expect("rustc runs");
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}");
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn types_that_are_written_or_follow_from_parts() {
    check(
        "\
let a = lamp.level; // a: u8
let b = by; // b: &Lamp
let c = &b.name; // c: &String
let d: u64 = 5; // d: u64
let e = lamp.level(); // e: u8
let f = by.name(); // f: &str
let g = glow(); // g: Lamp
let h = Lamp::new(); // h: Lamp
let i = Lamp::SIZE; // i: u64
let j = (TOP, LEVEL); // j: (u16, i64)
let k = Mode::Off; // k: Mode
let l = Mode::Dim(3); // l: Mode
let m = Lamp { on: true, level: 2, name: String::new() }; // m: Lamp
let n = \"text\"; // n: &str
let o = b'a'; // o: u8
let p = 1.5f32; // p: f32
let q = d as usize; // q: usize
let r = [a, a]; // r: [u8; 2]
let s = seven!(); // s: u8
let t = &mut 1i16; // t: &mut i16
let u = *t; // u: i16
let v = m.pair(); // v: Pair<Lamp>
let w = v.first(); // w: &Lamp",
    );
}

#[test]
fn types_of_operators() {
    check(
        "\
let a = lamp.level + 1; // a: u8
let b = 2 * a; // b: u8
let c = a << 1; // c: u8
let d = a == 3; // d: bool
let e = !a; // e: u8
let f = -1.5f64; // f: f64
let g = a > 1 && d; // g: bool
let h = glow() + a; // h: Mode
let i = a as f32 + 1.0; // i: f32
let j = [a, a][0]; // j: u8
let k = &a; // k: &u8
let l = *k; // l: u8
let m = 0..a; // m: Range<u8>
let n = 1..=2u16; // n: RangeInclusive<u16>",
    );
}

/// The type of a name in a pattern is that of the part it stands for, also behind `&`.
#[test]
fn types_of_patterns() {
    check(
        "\
let (a, b) = (lamp.level, by); // a: u8 and b: &Lamp
let Lamp { on, level: ref c, name: d } = by; // on: &bool and c: &u8 and d: &String
let mut mode = Mode::Off; // mode: Mode
match &mut mode {
Mode::Dim(e) => { // e: &mut u8
}
Mode::Named { name, at: Pair(f, ..) } => { // name: &mut String and f: &mut u32
}
Mode::Off => {}
}
if let Some(g) = find(1) { // g: Lamp
}
if let Some(h) = &find(1) { // h: &Lamp
}
let &i = &lamp.level; // i: u8
let ref j @ Pair(.., ref k) = glow().pair(); // j: &Pair<Lamp> and k: &u16
let [l, .., m] = [1u8, 2, 3]; // l: u8 and m: u8
let [n, o @ ..] = &b\"abc\"[..] else { return }; // n: &u8 and o: &[u8]
for p in 0..3u8 { // p: u8
}
for q in pairs() { // q: Pair<u8>
}
for r in &pairs() { // r: &Pair<u8>
}
let (mut s, t) = &(1u8, 2u8); // s: u8 and t: &u8",
    );
}

/// rustc converts the value to the type of the place, so the value alone does not say what is there.
#[test]
fn the_place_decides_and_not_the_value() {
    check(
        "\
let text: String = String::new(); // text: String
let a: &str = &text; // a: &str
let b: Box<dyn Shape> = if lamp.on { Box::new(glow()) } else { Box::new(glow()) }; // b: Box<dyn Shape>
let c: Option<&str> = Some(&text); // c: Option<&str>
let d: (&str, u64) = (&text, 1); // d: (&str, u64)
let e: [u64; 2] = [1, 2]; // e: [u64; 2]
let f = if lamp.on { 1u8 } else { 2 }; // f: u8
let g = match find(1) { Some(own) => own, None => return }; // g: Lamp
let h = loop { break lamp.level; }; // h: u8
let i = 'out: { if lamp.on { break 'out 1u8; } 2 }; // i: u8
let j = { let own = lamp.level; own }; // j: u8
let k = { glow(); }; // k: ()
let l = if lamp.on { return } else { lamp.level }; // l: u8",
    );
}

/// What ploke cannot say yet, each with its cause and the type that rustc has. When it gets a type, its line fails.
#[test]
fn types_that_are_open() {
    check(
        "\
let a = 1; // a: ? number = i32
let mut b = Vec::new(); // b: ? type from std = Vec<u8>
let c = |own: u8| own + 1;
let d = c(1); // d: ? closure = u8
let e = same(1u8); // e: ? type from later code = u8
let f = None; // f: ? type from later code = Option<u8>
let mut g: Vec<_> = Vec::new(); // g: ? type from later code = Vec<u8>
let text: String = String::new();
let h = if lamp.on { &text[..] } else { &text }; // h: ? arms of different types = &str
let i = 1 << a; // i: ? number = i32
let j = glow() + 1; // j: ? number = Mode
b.push(1u8); f.unwrap_or(1u8); g.push(1u8);",
    );
}

/// Two arms of which one is open: the type of the other one is not that of the whole, although rustc has the same here.
#[test]
fn an_open_part_is_not_hidden_by_a_known_one() {
    check(
        "\
let a = if lamp.on { same(1u8) } else { 2u8 }; // a: ? type from later code = u8
let b = match lamp.level { 1 => 2u8, _ => same(1) }; // b: ? type from later code = u8
let c = [1u8, same(2)]; // c: ? type from later code = [u8; 2]
let d = (1u8, same(2u8)); // d: ? type from later code = (u8, u8)
let e = d.0; // e: u8",
    );
}

/// `x.name()` leads to the method of the type, and is open where the type is.
#[test]
fn a_method_call_leads_to_the_method_of_the_type() {
    let code = "\
pub struct Lamp;
pub struct Cup;
impl Lamp { pub fn fill(&self) -> Cup { Cup } }
impl Cup { pub fn fill(&self) -> Lamp { Lamp } }
fn go(lamp: &Lamp) {
lamp.fill().fill().fill();
let cups = [Cup];
cups[0].fill();
for cup in &cups { cup.fill(); }
Vec::new().fill();
}
";
    let output = parse_in("2021", code);
    let found = uses_of_parsed(&output, code, |kind| kind == UseKind::MethodCall);
    let wanted = [
        "fill MethodCall Method@3",
        "fill MethodCall Method@4",
        "fill MethodCall Method@3",
        "fill MethodCall Method@4",
        "fill MethodCall Method@4",
        // Of a type of which nothing is known, no list says more than the name.
        "fill MethodCall ? type from std",
    ];
    assert_eq!(found, wanted);
}

/// rustc has the trait of an impl in scope in all of it, also if no `use` brings it.
#[test]
fn the_trait_of_an_impl_is_in_scope_there() {
    let code = "\
pub mod far { pub trait Shape { fn name() -> u8; fn area(&self) {} fn edge(&self); } }
pub struct Lamp;
impl far::Shape for Lamp { fn name() -> u8 { 1 }
fn edge(&self) { Self::name(); Lamp::name(); self.area(); let _ = || Self::name(); } }
fn outside(lamp: Lamp) { lamp.area(); }
";
    let output = parse_in("2021", code);
    let kinds = |kind| matches!(kind, UseKind::MethodCall | UseKind::Call);
    let found = uses_of_parsed(&output, code, kinds);
    let wanted = [
        "Self::name Call Method@3",
        "Lamp::name Call Method@3",
        "area MethodCall Method@1",
        "Self::name Call Method@3",
        "area MethodCall ? no such item",
    ];
    assert_eq!(found, wanted);
}

/// It is known from the bound of `IntoIter` in `IntoIterator`, and then from that of `I`.
#[test]
fn the_items_of_a_bound_are_known() {
    let text = "\
pub struct Lamp;
fn go<I, J: IntoIterator<Item = Result<Lamp, u8>>>(all: I, tried: J) -> Result<(), u8> where I: IntoIterator<Item = Lamp> {
let all = all.into_iter();
for one in all { let a = &one; }
for one in tried.into_iter() { let b = one?; }
Ok(()) }";
    let output = parse_in("2021", text);
    assert_eq!(types_of(&output, text, "&one"), ["&Lamp"]);
    assert_eq!(types_of(&output, text, "one?"), ["Lamp"]);
}

/// Nobody knows what the derive writes: `lamp.glow()` can be a method that comes before the one of the trait.
#[test]
fn a_derive_that_is_not_expanded_can_have_the_method() {
    let code = "\
#[derive(other::Make)] pub struct Lamp;
pub struct Cup;
pub trait Glow { fn glow(&self) {} }
impl Glow for Lamp {}
impl Glow for Cup {}
fn go(lamp: Lamp, cup: Cup) { lamp.glow(); cup.glow(); Lamp::new(); }
";
    let output = parse_in("2021", code);
    let kinds = |kind| matches!(kind, UseKind::MethodCall | UseKind::Call);
    let found = uses_of_parsed(&output, code, kinds);
    let wanted = [
        "glow MethodCall Method@3, ? doubt",
        "glow MethodCall Method@3",
        "Lamp::new Call ? doubt",
    ];
    assert_eq!(found, wanted);
}

/// An answer with an unknown in its reason is kept for all of the package, but the unknown belongs to the question.
#[test]
fn a_kept_reason_names_no_unknown_of_another_question() {
    let code = "\
pub trait Shape { type Unit; fn unit(&self) -> Self::Unit; }
impl<A, B, C, D> Shape for (A, B, C) where A: Iterator<Item = D>, B: Clone, C: Clone, D: Copy {
type Unit = D; fn unit(&self) -> D { loop {} } }
pub trait Wide { fn wide(&self) {} }
impl<A: Shape> Wide for A where A::Unit: Clone {}
fn go(x: (other::A, u8, u8)) { x.unit(); x.wide(); }
";
    let output = parse_in("2021", code);
    let found = uses_of_parsed(&output, code, |kind| kind == UseKind::MethodCall);
    let wanted = [
        "unit MethodCall Method@3, ? doubt",
        "wide MethodCall Method@4, ? doubt",
    ];
    assert_eq!(found, wanted);
}

/// `x: impl Shape` is a parameter with a bound, which comes before the traits in scope: rustc takes the `glow` of `Shape`.
/// The result of `shape()` has only what is in scope: rustc takes `Glow`.
#[test]
fn a_bound_from_another_package_can_have_the_method() {
    let code = "\
pub trait Glow { fn glow(&self) {} }
impl<T: ?Sized> Glow for T {}
fn one(x: &impl serde::Shape) { x.glow(); x.area(); }
fn two<T: serde::Shape>(x: &T) { x.glow(); x.area(); }
fn three(x: &dyn serde::Shape) { x.glow(); x.area(); }
fn shape() -> impl serde::Shape { serde::shape() }
fn four() { shape().glow(); }
";
    let output = parse_in("2021", code);
    let found = uses_of_parsed(&output, code, |kind| kind == UseKind::MethodCall);
    let (glow, area) = (
        "glow MethodCall Method@1, ? doubt",
        "area MethodCall any serde::Shape::area, ? doubt",
    );
    let of_dyn = "area MethodCall serde::Shape::area, ? doubt";
    let sure = "glow MethodCall Method@1";
    assert_eq!(found, [glow, area, glow, area, glow, of_dyn, sure]);
}

/// Nobody can look into a trait whose path is not known, here because no dependency is called `other`. So it is a gap, and
/// no answer that names an unknown trait as the one place to look.
#[test]
fn a_trait_without_a_path_leaves_its_methods_open() {
    let code = "\
pub struct Lamp;
impl other::Shine for Lamp { fn glow(&self) -> u8 { self.level().max(1); let n = 3usize; n.level() } }
impl other::Shine for usize { fn glow(&self) -> u8 { let n = 3usize; n.glow() } }
fn bound<T: other::Shine>(x: T) { x.level().max(1); }
fn object(x: &dyn other::Shine) { x.level().max(1); }
";
    let output = parse_in("2021", code);
    let found = uses_of_parsed(&output, code, |kind| kind == UseKind::MethodCall);
    assert_eq!(
        found,
        [
            "level MethodCall ? doubt",
            "max MethodCall ? doubt about a type",
            "level MethodCall std::primitive::usize::level, ? doubt",
            "glow MethodCall Method@3, ? doubt",
            "level MethodCall ? doubt, ? doubt",
            "max MethodCall ? doubt about a type",
            "level MethodCall ? doubt, ? doubt",
            "max MethodCall ? doubt about a type",
        ]
    );
}

/// What ploke knows of `std` is for one release. What is written stays known, and what `std` has a part in is open.
#[test]
fn without_a_known_release_a_type_from_std_is_open() {
    let code = "let written: Vec<u8> = Vec::new(); let field = lamp.level; let made = find(1);
let taken = String::new(); if let Some(inner) = found {} let same = lamp;";
    let text = format!("{ITEMS}pub fn go(lamp: Lamp, found: Option<u8>) {{\n{code}\n}}\n");
    let unknown = "? doubt about a type";
    let of = |output: &ParserOutput| -> Vec<String> {
        let found = locals(output).into_iter();
        found.map(|(name, ty)| format!("{name}: {ty}")).collect()
    };
    assert_eq!(
        of(&parse_with("2021", &text, |_| {})),
        [
            "lamp: Lamp".to_string(),
            "found: Option<u8>".to_string(),
            "written: Vec<u8>".to_string(),
            format!("field: {unknown}"),
            format!("made: {unknown}"),
            format!("taken: {unknown}"),
            format!("inner: {unknown}"),
            "same: Lamp".to_string(),
        ]
    );
    assert_eq!(
        of(&parse_in("2021", &text)),
        [
            "lamp: Lamp",
            "found: Option<u8>",
            "written: Vec<u8>",
            "field: u8",
            "made: Option<Lamp>",
            "taken: ? type from std",
            "inner: u8",
            "same: Lamp",
        ]
    );
}

/// What ploke says about each expression in the code of `go` that is written as `wanted`.
fn types_of(output: &ParserOutput, text: &str, wanted: &str) -> Vec<String> {
    let graph = output.merged_graph.as_ref().expect("a graph");
    let impls = impls_of_trees(graph, &output.module_trees).expect("impls");
    let mut functions = graph.functions().iter();
    let go = functions.find(|node| node.name() == "go").expect("`fn go`");
    let all = reports(output);
    let report = all.iter().find(|one| one.owner == go.id.into());
    let report = report.expect("the code of `go`");
    let start = go.span.written().expect("written there").start;
    let exprs = report.code.exprs.iter().filter(|(id, _)| {
        let place = report.code.whole(*id);
        &text[start + place.start as usize..start + place.end as usize] == wanted
    });
    let types = exprs.map(|(id, _)| match report.types.expr(report.code, id) {
        Answer::All(ty) => short(&impls[0].text(ty)),
        Answer::AtLeast(more) => {
            let gaps = more.gaps().iter().map(|gap| gap.label());
            format!("? {}", gaps.collect::<Vec<_>>().join(", "))
        }
    });
    types.collect()
}

/// rustc takes only `()` where more code follows without a `;`, and what never ends is of any type that is needed there.
#[test]
fn code_that_does_not_go_on_has_the_type_that_is_needed() {
    let text = "\
fn go(on: bool, level: Option<u8>) -> u8 {
if on { return 1 } else { return 2 }
{ return 3; }
#[cfg(not(test))] { return 5; }
let a = match level { Some(own) => own, None => { if on { return 6 } else { return 7 } } };
if on { return 8 } else { return 9 }
fn more() {}
}";
    let output = parse_in("2021", text);
    let of = |wanted| types_of(&output, text, wanted);
    assert_eq!(of("if on { return 1 } else { return 2 }"), ["()"]);
    assert_eq!(of("{ return 3; }"), ["!"]);
    let open = "? value that never comes";
    assert_eq!(of("if on { return 6 } else { return 7 }"), [open]);
    assert_eq!(of("{ if on { return 6 } else { return 7 } }"), [open]);
    // An item stands after it, so it is not the value of the function
    assert_eq!(of("if on { return 8 } else { return 9 }"), ["()"]);
}

/// Of `x << 1`, the right side is another number: `i32` here.
#[test]
fn a_shift_does_not_say_what_the_other_number_is() {
    let text = "fn go(mut size: usize) { let a = size << 1; size <<= 2; let b = size + 3; }";
    let output = parse_in("2021", text);
    assert_eq!(types_of(&output, text, "1"), ["? number"]);
    assert_eq!(types_of(&output, text, "2"), ["? number"]);
    assert_eq!(types_of(&output, text, "3"), ["usize"]);
}

/// The caller sees `impl Iterator`, and the code itself gives the real type.
#[test]
fn a_function_knows_the_type_behind_its_own_impl_trait() {
    let text = "\
fn other() -> impl Iterator<Item = u8> { 0..3u8 }
fn go() -> impl Iterator<Item = u8> { let a = other(); 1..4u8 }";
    let output = parse_in("2021", text);
    assert_eq!(
        types_of(&output, text, "{ let a = other(); 1..4u8 }"),
        ["? type from later code"]
    );
    assert_eq!(
        types_of(&output, text, "other()"),
        ["impl Iterator<Item = u8>"]
    );
}

/// `F` is not the only type that can be called, although `F` is the only one with a bound here.
#[test]
fn a_bound_of_the_code_does_not_say_what_an_unknown_is() {
    let text = "\
pub struct Job<B: FnOnce() + Send>(B);
impl<B: FnOnce() + Send> Job<B> { pub fn new(b: B) -> Box<Self> { Box::new(Job(b)) } }
fn go<F: FnOnce() + Send>(f: F) { let made = Job::new(|| f()); }";
    let output = parse_in("2021", text);
    assert_eq!(
        types_of(&output, text, "Job::new(|| f())"),
        ["? type from later code"]
    );
}

/// The build script never ran, so nobody knows which of the two types is there.
#[test]
fn a_type_that_only_the_build_script_decides_is_open() {
    let text = "\
#[cfg(by_script)] pub use std::string::String as Cup;
#[cfg(not(by_script))] pub struct Cup;
#[cfg(any(by_script, not(windows)))] pub struct Lamp;
fn go(cup: Cup, all: Vec<Cup>, lamp: Lamp) { let made = Cup; }";
    let output = parse_with("2021", text, |folder| {
        super::body_names::pin("1.101.0")(folder);
        std::fs::write(folder.join("build.rs"), "fn main() {}").expect("file");
    });
    let of = |(name, ty): (String, String)| format!("{name}: {ty}");
    let found: Vec<_> = locals(&output).into_iter().map(of).collect();
    let wanted = [
        "cup: ? written type",
        "all: ? written type",
        "lamp: Lamp",
        "made: ? written type",
    ];
    assert_eq!(found, wanted);
}

/// The impl is there only if its type is, so its methods stay, and what is in the type can be something else.
#[test]
fn an_impl_for_a_type_that_only_the_build_script_decides_keeps_its_methods() {
    let text = "\
#[cfg(by_script)] pub struct Cup(u8);
#[cfg(not(by_script))] pub struct Cup(String);
impl Cup { fn fill(&self) {} fn go(self) { let own = &self; let inner = self.0; own.fill(); Self::fill(own); } }";
    let output = parse_with("2021", text, |folder| {
        super::body_names::pin("1.101.0")(folder);
        std::fs::write(folder.join("build.rs"), "fn main() {}").expect("file");
    });
    let uses = uses_of_parsed(&output, text, |kind| {
        matches!(kind, UseKind::MethodCall | UseKind::Call)
    });
    assert_eq!(
        uses,
        ["fill MethodCall Method@3", "Self::fill Call Method@3"]
    );
    let inner = reports(&output)
        .iter()
        .flat_map(|report| {
            report
                .code
                .locals
                .iter()
                .map(move |(id, own)| (report, id, own))
        })
        .filter(|(report, _, own)| report.code.text(own.name) == "inner")
        .map(|(report, id, _)| matches!(report.types.local(report.code, id), Answer::All(_)))
        .collect::<Vec<_>>();
    assert_eq!(inner, [false]);
}

/// The same for each type that the header names, wherever it does. With a type that is not the one of this package, the impl
/// can be there too: the name can be an import in another build.
#[test]
fn a_header_names_types_that_only_the_build_script_decides() {
    let text = "\
#[cfg(by_script)] pub use std::string::String as Cup;
#[cfg(not(by_script))] pub struct Cup;
pub struct Lamp; impl Lamp { fn on(&self) {} }
pub struct Pair<A, B>(A, B);
trait Shape: Sized { fn go(self) {} }
impl Shape for &Cup {}
impl Shape for Pair<u8, Vec<Cup>> {}
impl From<Cup> for Lamp { fn from(cup: Cup) -> Lamp { Lamp } }
impl Pair<Cup, u8> { fn fill(&self) {} }
impl Cup {
    fn own(self) { (&self).go(); }
    fn deep(all: Pair<u8, Vec<Cup>>) { all.go(); }
    fn into(self) { Lamp::from(self).on(); }
    fn full(all: Pair<Cup, u8>) { all.fill(); }
    fn with(other: Cup) { other.own(); }
}
fn other(a: String, b: Pair<String, u8>, c: Pair<u8, Vec<String>>, d: Lamp) { (&a).go(); b.fill(); c.go(); (&d).go(); }
";
    let output = parse_with("2021", text, |folder| {
        super::body_names::pin("1.101.0")(folder);
        std::fs::write(folder.join("build.rs"), "fn main() {}").expect("file");
    });
    let uses = uses_of_parsed(&output, text, |kind| kind == UseKind::MethodCall);
    let (known, open) = uses.split_at(5);
    let wanted = [("go", 5), ("go", 5), ("on", 3), ("fill", 9), ("own", 11)];
    let wanted = wanted.map(|(name, line)| format!("{name} MethodCall Method@{line}"));
    assert_eq!(known, wanted);
    // Open: what `Cup` is in the other build.
    assert_eq!(open.len(), 4);
    assert!(open.iter().all(|one| one.ends_with("? doubt")), "{open:?}");
}

/// A `use` with the name comes before each `*`, also if nobody knows where it leads: a derive can have made `LampInfo`.
#[test]
fn a_name_with_its_own_import_is_not_from_a_glob() {
    let code = "\
pub mod nodes { mod lamp { #[derive(other::Make)] pub struct Lamp; } pub(crate) use lamp::LampInfo; }
use nodes::LampInfo;
use serde::prelude::*;
fn go() { LampInfo { a: 1 }; Cup { a: 1 }; }
";
    let output = parse_in("2021", code);
    let found = uses_of_parsed(&output, code, |_| true);
    let wanted = [
        "LampInfo Literal ? through import",
        "Cup Literal serde::prelude::Cup",
    ];
    assert_eq!(found, wanted);
}

/// The macro can make an `impl Index<Lamp> for &[u8]`, and with that rustc would refuse `list[..TOP]`. So it does not.
#[test]
fn an_impl_that_breaks_the_code_is_not_there() {
    let text = "\
pub struct Lamp;
other::make! {}
pub const TOP: usize = 4;
fn go(list: &[u8], lamp: Lamp) { &list[..TOP]; &list[lamp]; }";
    let output = parse_in("2021", text);
    assert_eq!(types_of(&output, text, "&list[..TOP]"), ["&[u8]"]);
    assert_eq!(
        types_of(&output, text, "&list[lamp]"),
        ["? doubt about a type"]
    );
}
