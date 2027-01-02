//! The types of expressions in code: `design-types-in-code.md`. rustc judges each line of these tests.

use std::process::Command;

use ploke_core::Answer;
use syn_parser::parser::bodies::UseKind;
use syn_parser::parser::nodes::GraphNode;
use syn_parser::resolve::impls::impls_of_trees;
use syn_parser::{GraphAccess, KnownPackages, ParserOutput, parse_crate_with_packages};

use super::body_names::{parse_in, parse_with, pin, reports, uses_of_parsed};
use super::dependency_macros::write_files;
use super::operations::is_accepted;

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
pub trait Give<T> { type Out; fn give(&self, by: T) -> Self::Out; }
impl Give<u8> for Lamp { type Out = Mode; fn give(&self, by: u8) -> Mode { Mode::Dim(by) } }
impl Give<u16> for Lamp { type Out = Pair<u8>; fn give(&self, by: u16) -> Pair<u8> { Pair(1, by) } }
pub fn glow() -> Lamp { Lamp::new() }
pub fn same<T>(x: T) -> T { x }
pub fn find(x: u8) -> Option<Lamp> { None }
pub fn pairs() -> Pairs { Vec::new() }
pub struct List<T>(Vec<T>);
impl<T> List<T> {
pub fn new() -> Self { List(Vec::new()) }
pub fn push(&mut self, x: T) {}
pub fn get(&self, at: usize) -> Option<&T> { self.0.get(at) }
pub fn each<U>(self, by: fn(T) -> U) -> List<U> { List::new() }
}
pub struct Map<K, V>(HashMap<K, V>);
impl<K, V> Map<K, V> {
pub fn new() -> Self { Map(HashMap::new()) }
pub fn insert(&mut self, x: K, y: V) {}
}
pub struct Reads { pub any: for<'a> fn(&'a u8) -> &'a u8, pub long: fn(&'static u8) -> &'static u8 }
pub fn stop() -> ! { loop {} }
pub fn both<T>(x: T, y: T) {}
pub fn apart(x: impl IntoIterator, y: impl IntoIterator) {}
macro_rules! seven { () => { 7u8 } }
";

/// `Vec<u8>` for `std::vec::Vec<u8>`.
pub(super) fn short(text: &str) -> String {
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
            Answer::All(ty) => short(&impls[0].text(&ty)),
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
    check_in(&format!("{ITEMS}pub fn go(lamp: Lamp, by: &Lamp)"), body);
}

/// The same for the function that `before` ends with.
#[track_caller]
fn check_in(before: &str, body: &str) {
    check_beside("", before, body);
}

/// The same with items that only rustc sees, such as a `mod other` that is a package for ploke, which nobody has read.
#[track_caller]
fn check_beside(unread: &str, before: &str, body: &str) {
    let text = format!("#![allow(warnings)]\n{before} {{\n{body}\n}}\n");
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
    judged += unread;
    assert!(count > 0, "nothing is asked");

    let dir = tempfile::tempdir().expect("temporary folder");
    let file = dir.path().join("lib.rs");
    std::fs::write(&file, &judged).expect("source");
    let output = Command::new("rustc")
        .args(["--edition=2021", "--crate-type=lib", "--emit=metadata"])
        .arg("--out-dir")
        .args([dir.path(), &file])
        .envs(
            judged
                .contains("#![feature")
                .then_some(("RUSTC_BOOTSTRAP", "1")),
        )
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

/// The type of an item in a block is written. Its names mean what they mean where it stands.
#[test]
fn an_item_in_a_block_says_its_type() {
    check(
        "\
let a = { static META: u8 = 1; META }; // a: u8
let b = { fn all(x: u8) -> Vec<Lamp> { Vec::new() } all(1) }; // b: Vec<Lamp>
let c = { use self::Mode as Kind; const X: Kind = Mode::Off; { use self::Pair as Kind; X } }; // c: Mode
let d = { fn none() {} none() }; // d: ()
let e = { fn own<Lamp>(x: Lamp) -> Lamp { x } own(1u8) }; // e: u8
let f = { struct Lamp; const X: &Lamp = &Lamp; { X; 1u8 } }; // f: u8
let g = { static META: Lamp = Lamp { on: true, level: 1, name: String::new() }; META.level() }; // g: u8",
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
let e = Vec::<u8>::new(); // e: ? type from std = Vec<u8>",
    );
}

/// What code says of a type that nobody wrote, also before and after the place where it is needed.
#[test]
fn types_that_other_code_says() {
    check(
        "\
let a = 1; // a: i32
let mut b = List::new(); // b: List<u8>
let e = same(1u8); // e: u8
let f = None; // f: ? type from std = Option<u8>
let mut g: List<_> = List::new(); // g: List<u8>
let text: String = String::new();
let h = if lamp.on { &text[..] } else { &text }; // h: &str
let i = 1 << a; // i: i32
let j = glow() + 1; // j: Mode
b.push(1u8); f.unwrap_or(1u8); g.push(1u8);
let k = 1; // k: usize
let l: usize = k; // l: usize
let m = 2.5; // m: f64
let n = Default::default(); // n: String
let o: &String = &n; // o: &String
let mut p = Map::new(); // p: Map<String, u16>
p.insert(text, 1u16);
let q = [1, 2][k]; // q: i32
let mut r = None; // r: Option<Lamp>
if lamp.on { r = find(1); }
let mut s = same(0); // s: u8
s = lamp.level;
let t = [1, 2, s]; // t: [u8; 3]
let u = Pair(None, 1); // u: Pair<Option<f32>>
let v: &Option<f32> = u.first(); // v: &Option<f32>",
    );
}

/// The arms, and what is made of the parts, when only one of them is written.
#[test]
fn an_open_part_is_said_by_the_others() {
    check(
        "\
let a = if lamp.on { same(1u8) } else { 2u8 }; // a: u8
let b = match lamp.level { 1 => 2u8, _ => same(1) }; // b: u8
let c = [1u8, same(2)]; // c: [u8; 2]
let d = (1u8, same(2u8)); // d: (u8, u8)
let e = d.0; // e: u8
let f = if lamp.on { None } else { find(1) }; // f: Option<Lamp>
let g = lamp.level as u32 + same(3); // g: u32",
    );
}

/// `&P<8, u8>` becomes a `&P<MAX, i32>` by its `Deref` if `MAX` is not 8, and nobody works that out. So the other argument is
/// not learned from it: rule 5 in section 12 of `design-outside-signatures.md`.
#[test]
fn a_constant_that_is_not_known_teaches_nothing() {
    check_in(
        &format!(
            "{ITEMS}pub struct P<const N: usize, T>(pub T); pub const MAX: usize = 9; pub const LEN: usize = 8;
static NINE: P<9, i32> = P(1);
impl std::ops::Deref for P<8, u8> {{ type Target = P<9, i32>; fn deref(&self) -> &P<9, i32> {{ &NINE }} }}
pub fn go(own: &P<8, u8>, len: &P<LEN, u8>, all: &[u8; LEN])"
        ),
        "\
let a: &P<MAX, _> = own; let b = a.0; // b: ? doubt about a type = i32
let c: &P<{ 4 + 5 }, _> = own; let d = c.0; // d: ? doubt about a type = i32
let e: &P<8, _> = own; let f = e.0; // f: u8
let g: &P<LEN, _> = len; let h = g.0; // h: u8
let i: &[_; LEN] = all; let j = i[0]; // j: u8",
    );
}

/// The constant of an alias whose arguments are left out is an unknown like a type.
#[test]
fn a_constant_that_is_left_out_follows_from_the_rest() {
    check_in(
        &format!(
            "{ITEMS}pub struct Of<I, X>(pub I, pub X); impl<I, X> Of<I, X> {{ pub fn new(i: I, x: X) -> Self {{ Of(i, x) }} }}
pub type Row<I, const K: usize> = Of<I, [usize; K]>;
pub type Many<I, X> = Of<I, [X; 1]>;
pub fn made<T, const N: usize>(x: T) -> [T; N] {{ loop {{}} }}
pub fn go<const K: usize>(own: [usize; 3], any: [usize; K])"
        ),
        "\
let a = Row::new(1u8, own); // a: Of<u8, [usize; 3]>
let b = Row::new(1u8, any); let g = b.1[0]; // g: usize
let c: Row<u8, 4> = Row::new(1u8, made(1)); // c: Of<u8, [usize; 4]>
let d = Row::new(1u8, made(1)); // d: Of<u8, [usize; 5]>
let e: &Of<u8, [usize; 5]> = &d;
let f = Many::new(1u8, [1u16]); // f: Of<u8, [u16; 1]>",
    );
}

/// A `!` that is pushed says nothing of the elements, whatever says it later: rule R2 of `design-inference.md`.
#[test]
fn a_value_that_never_comes_says_nothing() {
    check(
        "\
let names: List<&str> = List::new();
let mut w = List::new(); // w: List<&str>
if lamp.on { w.push(stop()); }
both(w, names);
let a = if lamp.on { stop() } else { 1u16 }; // a: u16",
    );
}

/// A type with a lifetime of its own is not another type for ploke, and must not make one.
#[test]
fn a_function_type_with_a_lifetime_is_the_same_type() {
    check(
        "\
let reads = Reads { any: |x| x, long: |x| x };
let (mut list, mut longs) = (List::new(), List::new()); // list: List<fn(&u8) -> &u8>
list.push(reads.any);
longs.push(reads.long);
both(longs, list);",
    );
}

/// The type of `n` is that of a parameter that ploke cannot see. It is not `i32`: rule R1.
#[test]
fn code_that_is_not_known_can_say_a_type() {
    let ask = |body: &str| {
        let code = format!("pub fn go(x: &other::A) {{\n{body}\n}}\n");
        locals(&parse_in("2021", &code))
    };
    for body in [
        "let n = 1; other::send(n);",
        "let n = 1; x.send(n);",
        "let n = 1; x.field = n;",
        "let n = 1; let m = n; other::send(m);",
        "let n = 1; other::send(Some(n));",
        "let n = 1; other::send!(n);",
        "let n = 1; let m = n + x.field;",
        "let n = 1; let m = x.field + n;",
        "let n = 1; if x.field == n {}",
        "let n = 1; match x.field { Some(m) => {} _ => {} }; let k = [x.field, n];",
        "let n = 1; let send = |m| other::send(m); send(n);",
    ] {
        let found = ask(body);
        let (name, ty) = &found[1];
        assert_eq!(name, "n");
        assert!(ty.starts_with("? "), "{body}: {ty}");
    }
}

/// What `give` gives depends on the argument.
#[test]
fn an_argument_decides_an_associated_type() {
    check(
        "\
let a = by.give(1u8); // a: Mode
if let Mode::Dim(b) = by.give(2u8) {
let c = b; // c: u8
}
let Pair(d, e) = by.give(3u16);
let f = (d, e); // f: (u8, u16)",
    );
}

/// The macro can make `Shine`, so nobody knows what this trait has. It is in scope in its impl, and the bound names it.
#[test]
fn a_trait_whose_name_leads_nowhere_is_a_doubt() {
    let code = "\
pub struct Lamp(u8);
other::make! {}
impl Shine for Lamp { fn go(&self) { self.0.glow(); } }
fn go<T: Shine>(x: T) { x.glow(); }
";
    let output = parse_in("2021", code);
    let found = uses_of_parsed(&output, code, |kind| kind == UseKind::MethodCall);
    assert_eq!(found, ["glow MethodCall ? doubt"; 2]);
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

/// Each way through glob imports can let other names through, and there are far more ways than modules.
#[test]
fn many_ways_through_glob_imports_come_to_an_end() {
    let has_shine = "pub trait Shine { fn shine(&self) {} } impl Shine for crate::Lamp {}";
    let kinds = |kind| matches!(kind, UseKind::MethodCall | UseKind::Call);
    // Each of the modules brings the names of all others.
    let numbers = 0..12;
    let modules = numbers.clone().map(|number| {
        let others = numbers.clone().filter(|other| *other != number);
        let globs: String = others
            .map(|other| format!("pub use super::m{other}::*; "))
            .collect();
        let own = if number == 11 { has_shine } else { "" };
        format!("pub mod m{number} {{ {globs} pub fn f{number}() {{}} {own} }}\n")
    });
    let modules: String = modules.collect();
    let code =
        format!("use m0::*;\nfn go() {{ f11(); Lamp.shine(); }} pub struct Lamp;\n{modules}");
    let found = uses_of_parsed(&parse_in("2021", &code), &code, kinds);
    assert_eq!(
        found,
        ["f11 Call Function@14", "shine MethodCall Method@14"]
    );

    // Each layer doubles the ways, and each way hides other names. Of so many, not all are followed.
    for (layers, wanted) in [(3, "Method@6"), (9, "Method@12, ? doubt")] {
        let layer = |number: usize| {
            let module = |name: &str| {
                let next = number + 1;
                let globs = match next == layers {
                    true => "pub use crate::last::*;".to_string(),
                    false => format!("pub use crate::a{next}::*; pub use crate::b{next}::*;"),
                };
                format!("pub mod {name}{number} {{ pub struct {name}{number}Own; {globs} }} ")
            };
            format!("{}{}\n", module("a"), module("b"))
        };
        let modules: String = (0..layers).map(layer).collect();
        let code = format!(
            "use a0::*; use b0::*;\nfn go() {{ Lamp.shine(); }} pub struct Lamp;\n{modules}pub mod last {{ {has_shine} }}\n"
        );
        let found = uses_of_parsed(&parse_in("2021", &code), &code, kinds);
        assert_eq!(found, [format!("shine MethodCall {wanted}")], "{layers}");
    }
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

/// Nobody knows what the derive writes: `lamp.glow()` can be a method that comes before the one of the trait, and so can
/// `cup.glow()`, since it can write an impl for any type.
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
        "glow MethodCall Method@3, ? doubt",
        "Lamp::new Call ? doubt",
    ];
    assert_eq!(found, wanted);
}

/// The same from inside of a function, where an impl counts for the whole package too. rustc runs the `glow` that is made there.
#[test]
fn a_macro_on_an_item_in_a_function_can_have_the_method() {
    for item in [
        "#[derive(other::Glow)] struct Z;",
        "#[other::glow] fn y() {}",
    ] {
        let code = format!(
            "pub struct Cup; pub trait Glow {{ fn glow(&self) {{}} }} impl Glow for Cup {{}}\n\
             fn z() {{ {item} }}\nfn go(cup: Cup) {{ cup.glow(); }}\n"
        );
        let output = parse_in("2021", &code);
        let found = uses_of_parsed(&output, &code, |kind| kind == UseKind::MethodCall);
        assert_eq!(found, ["glow MethodCall Method@1, ? doubt"], "{item}");
    }
}

/// Whether `cup.glow()` is certain beside this item with a macro of `clap_derive`, which is in `folder`.
fn is_certain_beside(item: &str, folder: &str, version: &str) -> bool {
    let macros = "#[proc_macro_derive(Parser, attributes(arg))] pub fn parser(_: T) -> T { panic!() }\n\
         #[proc_macro_derive(Other)] pub fn other(_: T) -> T { panic!() }\n";
    is_certain_with(("clap_derive", macros), item, folder, version)
}

/// The same with a package of these macros.
fn is_certain_with(
    (package, macros): (&str, &str),
    item: &str,
    folder: &str,
    version: &str,
) -> bool {
    let code = format!(
        "pub struct Cup; pub trait Glow {{ fn glow(&self) {{}} }} impl Glow for Cup {{}}\n\
         fn go(cup: Cup) {{ cup.glow(); }}\n{item}"
    );
    let dir = tempfile::tempdir().expect("a folder");
    let (source, uses) = match folder.starts_with("home/") {
        true => (
            "source = \"registry+https://github.com/rust-lang/crates.io-index\"\n",
            format!("\"{version}\""),
        ),
        false => ("", format!("{{ path = \"../{folder}\" }}")),
    };
    let lock = format!(
        "version = 4\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\"{package}\"]\n\
         [[package]]\nname = \"{package}\"\nversion = \"{version}\"\n{source}"
    );
    let files = [
        (
            "app/Cargo.toml",
            &*format!("app 2021\n[dependencies]\n{package} = {uses}\n"),
        ),
        ("app/Cargo.lock", &lock),
        ("app/src/lib.rs", &code),
        (
            &format!("{folder}/Cargo.toml"),
            &format!("{package}@{version} 2021\n[lib]\nproc-macro = true\n"),
        ),
        (&format!("{folder}/src/lib.rs"), macros),
        (&format!("{folder}/.cargo-ok"), "{\"v\":1}"),
    ];
    write_files(dir.path(), &files);
    pin("1.101.0")(&dir.path().join("app"));
    let known = KnownPackages::in_home(dir.path().join("home"));
    let output = parse_crate_with_packages(&dir.path().join("app"), &known).expect("parses");
    let found = uses_of_parsed(&output, &code, |kind| kind == UseKind::MethodCall);
    let is_certain = match &found[..] {
        [one] if one == "glow MethodCall Method@1" => true,
        [one] if one == "glow MethodCall Method@1, ? doubt" => false,
        other => panic!("{other:?}"),
    };
    // So is what the drop of `cup` runs.
    let reports = reports(&output);
    let mut uses = reports.iter().flat_map(|report| &report.uses);
    let is_open =
        uses.any(|one| one.kind == UseKind::Drop && matches!(one.leads, Answer::AtLeast(_)));
    assert_eq!(is_open, !is_certain, "{item}");
    is_certain
}

/// `KnownMacro` says that a derive makes impls for its own type only. That counts for the package that was compared, and not for
/// code that the user writes into the attributes.
#[test]
fn a_known_derive_leaves_other_types_alone() {
    let download = "home/registry/src/index.crates.io-1/clap_derive-4.5.49";
    let parser = "#[derive(clap_derive::Parser)] struct Lamp { #[arg(long)] size: u8 }";
    assert!(is_certain_beside(parser, download, "4.5.49"));
    // Another version, a package of the same name and version from elsewhere, and a macro without a line
    let other = "home/registry/src/index.crates.io-1/clap_derive-4.5.50";
    assert!(!is_certain_beside(parser, other, "4.5.50"));
    assert!(!is_certain_beside(parser, "mine", "4.5.49"));
    let other = "home/registry/src/my-own-registry-1/clap_derive-4.5.49";
    assert!(!is_certain_beside(parser, other, "4.5.49"));
    let unknown = "#[derive(clap_derive::Other)] struct Lamp;";
    assert!(!is_certain_beside(unknown, download, "4.5.49"));

    for (value, more, is_certain) in [
        ("{ let one = 1; one }", "", true),
        ("env!(\"ONE\")", "", true),
        ("{ impl Cup { fn glow(&self) {} } 1 }", "", false),
        ("include!(\"one.rs\")", "", false),
        (
            "env!()",
            "macro_rules! env { () => {{ impl Cup { fn glow(&self) {} } 1 }} }",
            false,
        ),
    ] {
        let item = format!(
            "{more} #[derive(clap_derive::Parser)] struct Lamp {{ #[arg(default_value_t = {value})] size: u8 }}"
        );
        assert_eq!(
            is_certain_beside(&item, download, "4.5.49"),
            is_certain,
            "{item}"
        );
    }
}

/// What a macro makes depends on the packages below it too. So each of these has to be from crates.io, and so has the one with
/// the macro. Rust has no word for it: a `[patch]` stands in the manifest only, and the lock file then has no source.
#[test]
fn a_known_derive_needs_the_packages_that_it_was_compared_with() {
    const CRATES_IO: &str = "registry+https://github.com/rust-lang/crates.io-index";
    let is_certain = |syn: &str, (path, text): (&str, &str)| {
        let dir = tempfile::tempdir().expect("a folder");
        let home = "home/registry/src/index.crates.io-1";
        let code = "pub struct Cup; pub trait Glow { fn glow(&self) {} } impl Glow for Cup {}\n\
             fn go(cup: Cup) { cup.glow(); }\n#[derive(clap_derive::Parser)] struct Lamp;";
        let lock = format!(
            "version = 4\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\"clap_derive\"]\n\
             [[package]]\nname = \"clap_derive\"\nversion = \"4.5.49\"\nsource = \"{CRATES_IO}\"\ndependencies = [\"quote\"]\n\
             [[package]]\nname = \"quote\"\nversion = \"1.0.40\"\nsource = \"{CRATES_IO}\"\ndependencies = [\"syn\"]\n\
             [[package]]\nname = \"syn\"\nversion = \"2.0.100\"\n{syn}\n"
        );
        let files = [
            (
                "app/Cargo.toml",
                "app 2021\n[dependencies]\nclap_derive = \"4\"\n",
            ),
            ("app/Cargo.lock", &*lock),
            ("app/src/lib.rs", code),
            (
                &*format!("{home}/clap_derive-4.5.49/Cargo.toml"),
                "clap_derive@4.5.49 2021\n[lib]\nproc-macro = true\n[dependencies]\nquote = \"1\"\n",
            ),
            (
                &*format!("{home}/clap_derive-4.5.49/src/lib.rs"),
                "#[proc_macro_derive(Parser, attributes(arg))] pub fn parser(_: T) -> T { panic!() }\n",
            ),
            (&*format!("{home}/clap_derive-4.5.49/.cargo-ok"), "{}"),
            // Their features count too, so they have to be there.
            (
                &*format!("{home}/quote-1.0.40/Cargo.toml"),
                "quote@1.0.40 2021\n[dependencies]\nsyn = \"2\"\n",
            ),
            (&*format!("{home}/quote-1.0.40/src/lib.rs"), ""),
            (&*format!("{home}/quote-1.0.40/.cargo-ok"), "{}"),
            (
                &*format!("{home}/syn-2.0.100/Cargo.toml"),
                "syn@2.0.100 2021\n",
            ),
            (&*format!("{home}/syn-2.0.100/src/lib.rs"), ""),
            (&*format!("{home}/syn-2.0.100/.cargo-ok"), "{}"),
            (path, text),
        ];
        write_files(dir.path(), &files);
        pin("1.101.0")(&dir.path().join("app"));
        let known = KnownPackages::in_home(dir.path().join("home"));
        let output = parse_crate_with_packages(&dir.path().join("app"), &known).expect("parses");
        let found = uses_of_parsed(&output, code, |kind| kind == UseKind::MethodCall);
        match &found[..] {
            [one] if one == "glow MethodCall Method@1" => true,
            [one] if one == "glow MethodCall Method@1, ? doubt" => false,
            other => panic!("{other:?}"),
        }
    };
    let nothing = ("app/notes.txt", "");
    let published = format!("source = \"{CRATES_IO}\"");
    assert!(is_certain(&published, nothing));
    // Of a folder, of a repository, of another registry, and one that `[replace]` puts away
    assert!(!is_certain("", nothing));
    for source in [
        "git+https://github.com/dtolnay/syn#abcdef0123",
        "registry+https://example.com/index",
    ] {
        assert!(
            !is_certain(&format!("source = \"{source}\""), nothing),
            "{source}"
        );
    }
    let replaced =
        format!("{published}\nreplace = \"syn 2.0.100 (git+https://example.com/syn#ab)\"");
    assert!(!is_certain(&replaced, nothing));

    // The settings of Cargo: a folder in the place of crates.io, and one that nobody can read
    for (text, is_same) in [
        ("[build]\njobs = 2\n", true),
        (
            "[source.crates-io]\nreplace-with = \"near\"\n[source.near]\nregistry = \"https://example.com\"\n",
            true,
        ),
        (
            "[source.crates-io]\nreplace-with = \"mine\"\n[source.mine]\ndirectory = \"vendor\"\n",
            false,
        ),
        ("source = 1\n", false),
        ("paths = [\"../clap\"]\n", false),
        ("[source", false),
    ] {
        for place in [
            "app/.cargo/config.toml",
            "app/.cargo/config",
            "home/config.toml",
        ] {
            assert_eq!(
                is_certain(&published, (place, text)),
                is_same,
                "{place}: {text}"
            );
        }
    }
}

/// The same in the code of a function, where each name can also come from an import beside it.
#[test]
fn a_known_macro_in_a_function_leaves_other_types_alone() {
    let home = "home/registry/src/index.crates.io-1";
    let clap = format!("{home}/clap_derive-4.5.49");
    let parser =
        "#[derive(clap_derive::Parser)] #[arg(long)] struct Lamp { #[arg(long)] size: u8 }";
    let in_function = |before: &str, item: &str| format!("fn z() {{ {before} {item} }}");
    let is_certain = |code: &str| is_certain_beside(code, &clap, "4.5.49");
    assert!(is_certain(&in_function("", parser)));
    let imported = "#[derive(Parser, Debug)] struct Lamp;";
    assert!(is_certain(&in_function(
        "use clap_derive::Parser;",
        imported
    )));
    assert!(is_certain(&format!(
        "mod far {{ use clap_derive::Parser as Other; {} }}",
        in_function("", "#[derive(Other, Debug)] struct Lamp;")
    )));
    let in_macro = format!("macro_rules! own {{ () => {{ {parser} }} }} fn z() {{ own!(); }}");
    assert!(is_certain(&in_macro));

    for item in [
        // One that is not known, also beside one that is
        "#[derive(clap_derive::Other)] struct Lamp;",
        "#[derive(clap_derive::Parser, clap_derive::Other)] struct Lamp;",
        "use clap_derive::Other as Debug; #[derive(Debug)] struct Lamp;",
        // `arg` belongs to `Parser` only
        "#[derive(Debug)] #[arg(long)] struct Lamp;",
        // What the user writes in the attributes
        "#[derive(clap_derive::Parser)] struct Lamp { #[arg(default_value_t = { impl Cup { fn glow(&self) {} } 1 })] size: u8 }",
        "#[derive(clap_derive::Parser)] #[arg(default_value_t = { impl Cup { fn glow(&self) {} } 1 })] struct Lamp;",
        "#[derive(clap_derive::Parser)] struct Lamp { #[arg(default_value_t = { #[derive(clap_derive::Other)] struct Z; 1 })] size: u8 }",
        "#[derive(clap_derive::Parser)] struct Lamp { #[arg(default_value_t = \"{ impl Cup { fn glow(&self) {} } 1 }\")] size: u8 }",
        "#[derive(clap_derive::Parser)] struct Lamp { #[arg(default_value_t = include!(\"one.rs\"))] size: u8 }",
    ] {
        assert!(!is_certain(&in_function("", item)), "{item}");
    }
    // Another version, and a package of the same name and version from elsewhere
    let code = in_function("", parser);
    let other = format!("{home}/clap_derive-4.5.50");
    assert!(!is_certain_beside(&code, &other, "4.5.50"));
    assert!(!is_certain_beside(&code, "mine", "4.5.49"));

    // An attribute, and a derive whose impls ploke makes itself on an item that has a node
    let tokio = "#[proc_macro_attribute] pub fn main(_: T, _: T) -> T { panic!() }\n\
         #[proc_macro_attribute] pub fn other(_: T, _: T) -> T { panic!() }\n";
    let serde = "#[proc_macro_derive(Serialize, attributes(serde))] pub fn serialize(_: T) -> T { panic!() }\n";
    for (package, macros, version, item, is_certain) in [
        (
            "tokio-macros",
            tokio,
            "2.7.0",
            "#[tokio_macros::main] async fn y() {}",
            true,
        ),
        (
            "tokio-macros",
            tokio,
            "2.7.0",
            "struct Z; impl Z { #[tokio_macros::main] async fn y() {} }",
            true,
        ),
        (
            "tokio-macros",
            tokio,
            "2.7.0",
            "#[tokio_macros::main(crate = \"a::<{ .. }>\")] async fn y() {}",
            false,
        ),
        (
            "tokio-macros",
            tokio,
            "2.7.0",
            "#[tokio_macros::other] async fn y() {}",
            false,
        ),
        (
            "serde_derive",
            serde,
            "1.0.228",
            "#[derive(serde_derive::Serialize)] #[serde(default)] struct Z { #[serde(skip)] a: u8 }",
            true,
        ),
        (
            "serde_derive",
            serde,
            "1.0.999",
            "#[derive(serde_derive::Serialize)] struct Z;",
            false,
        ),
    ] {
        let folder = format!("{home}/{package}-{version}");
        let found = is_certain_with((package, macros), &in_function("", item), &folder, version);
        assert_eq!(found, is_certain, "{item}");
    }
}

/// An attribute in the brackets of a macro or of another attribute is a call like `name!`, and a name of the standard library
/// says nothing if `use` has given it to `derive`.
#[test]
fn a_macro_in_what_a_known_macro_gets_can_have_the_method() {
    let download = "home/registry/src/index.crates.io-1/clap_derive-4.5.49";
    let item = |value: &str| {
        format!(
            "#[derive(clap_derive::Parser)] struct Lamp {{ #[arg(default_value_t = {value})] size: u8 }}"
        )
    };
    for (value, is_certain) in [
        ("{ #[allow(unused)] let one = 1; one }", true),
        ("{ #[derive(clap_derive::Other)] struct Z; 1 }", false),
        ("{ #[clap_derive::other] fn z() {} 1 }", false),
    ] {
        let found = is_certain_beside(&item(value), download, "4.5.49");
        assert_eq!(found, is_certain, "{value}");
    }
    let renamed =
        "use std::prelude::v1::derive as other; #[other(clap_derive::Other)] struct Lamp;";
    assert!(!is_certain_beside(renamed, download, "4.5.49"));
    let same = "#[std::prelude::v1::test] fn z() {}";
    assert!(is_certain_beside(same, download, "4.5.49"));
}

/// rustc takes any items from an attribute on an item of a trait. So wherever it looks into that trait, a `glow` that comes
/// before the one that is written can be there.
#[test]
fn a_macro_in_a_trait_can_have_the_method() {
    let code = "\
pub struct Lamp;
pub struct Cup;
impl Lamp { pub fn glow(&self) {} }
impl Cup { pub fn glow(&self) {} }
pub trait Shine { #[other::more] fn dim(&self) {} }
pub trait Low: Shine {}
pub trait Far { fn glow(&self) {} }
impl<T: ?Sized> Far for T {}
impl Shine for Lamp {}
fn own(x: Lamp, y: Cup) { x.glow(); y.glow(); }
fn bound<T: Low>(x: T) { x.glow(); }
fn object(x: &dyn Low) { x.glow(); }
fn boxed(x: Box<Lamp>) { x.glow(); }
fn inside(y: Cup) { #[other::more] trait Own {} y.glow(); }
fn deeper() { #[other::more] trait Own {} fn inner(y: Cup) { y.glow(); } }
fn beside(y: Cup) { fn inner() { #[other::more] trait Own {} } y.glow(); }
fn named() { <Lamp as Shine>::glow(); }
";
    let output = parse_in("2021", code);
    let kinds = |kind| matches!(kind, UseKind::MethodCall | UseKind::Call);
    let wanted = [
        "glow MethodCall Method@3, ? doubt",
        // The macro can have an impl for `Cup` in the code of `dim`.
        "glow MethodCall Method@4, ? doubt",
        "glow MethodCall Method@7, ? doubt",
        "glow MethodCall Method@7, ? doubt",
        // `Far` is there for `Box<Lamp>` too, and comes before what is in the box.
        "glow MethodCall Method@7, ? doubt",
        // The macro in the function besides: it can make a trait that is in scope here.
        "glow MethodCall Method@4, ? doubt, ? doubt",
        "glow MethodCall Method@4, ? doubt, ? doubt",
        // That one is not in scope, so only what the code of `dim` can have is left.
        "glow MethodCall Method@4, ? doubt",
        "<Lamp as Shine>::glow Call ? doubt",
    ];
    assert_eq!(uses_of_parsed(&output, code, kinds), wanted);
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
        "unit MethodCall Method@3, ? doubt about a type",
        "wide MethodCall Method@4, ? doubt about a type",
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
            // As it is written.
            "made: Option<Lamp>".to_string(),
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

/// The same function in the module and in the code.
#[test]
fn numbers_of_two_ranges_are_those_that_a_bound_names() {
    let chain = "struct Chain<A, B>(A, B);
impl<A, B> Iterator for Chain<A, B> where A: Iterator, B: Iterator<Item = A::Item> {
type Item = A::Item; fn next(&mut self) -> Option<A::Item> { None }
}
fn chain<A: Iterator, B: IntoIterator<Item = A::Item>>(a: A, b: B) -> Chain<A, B::IntoIter> { Chain(a, b.into_iter()) }
";
    let asks =
        "fn asks<'a, I: Iterator<Item = &'a i32>, J: Iterator<Item = i32>>(x: I, y: J) -> u8 { 1 }";
    let code = "let a = asks(all.iter(), chain(3..6, 0..3)); // a: u8";
    let go = "fn go(all: Vec<i32>)";
    check_in(&format!("{chain}{asks}\n{go}"), code);
    check_in(&format!("{chain}{go}"), &format!("{asks}\n{code}"));
}

#[test]
fn an_index_says_what_a_number_in_it_is() {
    check(
        "\
let bytes: &Vec<u8> = &Vec::new();
let a = 1; // a: usize
let b = bytes[a]; // b: u8
let c = 1; // c: usize
let d = &bytes[c..]; // d: &[u8]
let e = 0; // e: usize
let f = [1u8, 2][e]; // f: u8",
    );
    let found = locals(&parse_in(
        "2021",
        "pub fn go(x: other::A) { let n = 1; let m = x[n]; let k = 2; let l = x[k..]; }",
    ));
    for (name, ty) in &found[1..] {
        assert!(ty.starts_with("? "), "{name}: {ty}");
    }
}

#[test]
fn each_hidden_type_that_a_function_takes_is_its_own() {
    check(
        "\
let a = apart([1u8], [2u16, 3]); // a: ()
let b = 1; // b: u32
let c = apart([b], [2u16]); // c: ()
let d: u32 = b;",
    );
}

#[test]
fn only_the_last_expression_is_the_value_of_a_block() {
    check(
        "\
let a: u16 = if lamp.on { return } else { 1 };
let b = match find(1) { None => { if lamp.on { return } else { return } } Some(_) => 2u32 }; // b: u32
let c = { loop { break; } fn dark() {} }; // c: ()
let d = { if lamp.on {} 1u8 }; // d: u8",
    );
}

/// What ploke says about each expression in the code of `go` that is written as `wanted`.
fn types_of(output: &ParserOutput, text: &str, wanted: &str) -> Vec<String> {
    types_in(output, ("go", text), wanted)
}

/// The same for the function with this name.
fn types_in(output: &ParserOutput, (name, text): (&str, &str), wanted: &str) -> Vec<String> {
    let graph = output.merged_graph.as_ref().expect("a graph");
    let impls = impls_of_trees(graph, &output.module_trees).expect("impls");
    let mut functions = graph.functions().iter();
    let go = functions
        .find(|node| node.name() == name)
        .expect("the function");
    let all = reports(output);
    let report = all.iter().find(|one| one.owner == go.id.into());
    let report = report.expect("the code of `go`");
    let start = go.span.written().expect("written there").start;
    let exprs = report.code.exprs.iter().filter(|(id, _)| {
        let place = report.code.whole(*id);
        &text[start + place.start as usize..start + place.end as usize] == wanted
    });
    let types = exprs.map(|(id, _)| match report.types.expr(report.code, id) {
        Answer::All(ty) => short(&impls[0].text(&ty)),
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
    // The other arm says it
    assert_eq!(of("if on { return 6 } else { return 7 }"), ["u8"]);
    assert_eq!(of("{ if on { return 6 } else { return 7 } }"), ["u8"]);
    // An item stands after it, so it is not the value of the function
    assert_eq!(of("if on { return 8 } else { return 9 }"), ["()"]);
}

/// Of `x << 1`, the right side is another number: `i32` here.
#[test]
fn a_shift_does_not_say_what_the_other_number_is() {
    let text = "fn go(mut size: usize) { let a = size << 1; size <<= 2; let b = size + 3; }";
    let output = parse_in("2021", text);
    assert_eq!(types_of(&output, text, "1"), ["i32"]);
    assert_eq!(types_of(&output, text, "2"), ["i32"]);
    assert_eq!(types_of(&output, text, "3"), ["usize"]);
}

/// `make!` can hide `impl Index<Own> for &[u8]`. As that says nothing of ranges, `*all` has the index, and not `all`.
#[test]
fn an_impl_in_doubt_does_not_take_the_index() {
    let text = "\
fn other() { http::make!(); }
fn go(all: &[u8], text: &str, size: usize) { let a = &all[..size]; let b = &text[size..]; }";
    let output = parse_in("2021", text);
    assert_eq!(types_of(&output, text, "all[..size]"), ["[u8]"]);
    assert_eq!(types_of(&output, text, "text[size..]"), ["str"]);
}

/// `impl Iterator<Item = ..>` in the place of a parameter is one without a name.
#[test]
fn a_parameter_without_a_name_has_its_items() {
    let text = "\
fn go(mut a: impl Iterator<Item = Result<u8, String>>) { let c = a.next(); }";
    let output = parse_in("2021", text);
    assert_eq!(
        types_of(&output, text, "a.next()"),
        ["Option<Result<u8, String>>"]
    );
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
        ["Range<u8>"]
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
        ["Box<Job<{closure()}>>"]
    );
}

/// `<T as Give<_>>::Out` has one value for each bound of `T`, and only the code after it says which of them counts.
#[test]
fn a_bound_of_several_does_not_say_what_an_unknown_is() {
    let lib = "\
pub trait Give<A> { type Out; }
pub fn call<A, X: Give<A>>(x: &X, a: &Option<A>) -> X::Out { todo!() }
pub trait Both: Give<u8, Out = u8> + Give<u16, Out = String> {}
pub trait Low: Give<u8, Out = u8> {}";
    let by_function = "\
let mut a = None; // a: Option<u16>
let out = call(&x, &a); // out: String
a = Some(1u16);";
    for x in [
        "go<T: Give<u8, Out = u8> + Give<u16, Out = String>>(x: T)",
        "go<T: Both>(x: T)",
        "go(x: impl Give<u16, Out = String> + Low)",
    ] {
        check_in(&format!("{lib}\npub fn {x}"), by_function);
    }
    // The same value does not make them one.
    let x = "go<T: Give<u8, Out = bool> + Give<u16, Out = bool>>(x: T)";
    let body = "\
let mut a = None; // a: Option<u16>
let out = call(&x, &a); // out: bool
a = Some(1u16);";
    check_in(&format!("{lib}\npub fn {x}"), body);
    // A bound that says no value counts as much.
    let x = "go<T: Give<u8, Out = u8> + Give<u16>>(x: T)";
    let body = "\
let mut a = None; // a: Option<u16>
let out = call(&x, &a);
a = Some(1u16);";
    check_in(&format!("{lib}\npub fn {x}"), body);
    // One bound is enough, also where it is there twice.
    for x in [
        "go<T: Give<u8, Out = u8>>(x: T)",
        "go<T: Give<u8, Out = u8> + Low>(x: T)",
    ] {
        let body = "\
let a = None; // a: Option<u8>
let out = call(&x, &a); // out: u8";
        check_in(&format!("{lib}\npub fn {x}"), body);
    }
}

/// A method that several bounds of one trait have is one method, with new unknowns for the arguments of the trait, and the
/// code says what they are (`collapse_candidates_to_trait_pick` in `rustc_hir_typeck/src/method/probe.rs`). rustc takes
/// each of these programs, whichever form the bounds have.
#[test]
fn a_method_of_several_bounds_waits_for_its_argument() {
    let lib = "\
pub trait Give<A> { type Out; fn give(&self, a: A) -> Self::Out; }
pub trait Both: Give<u8, Out = u8> + Give<u16, Out = String> {}";
    let body = "\
let a = Default::default(); // a: u16
let out = x.give(a); // out: String
let b: u16 = a; // b: u16";
    for x in [
        "go<T: Give<u8, Out = u8> + Give<u16, Out = String>>(x: T)",
        "go<T: Give<u8, Out = u8>>(x: T) where T: Give<u16, Out = String>",
        "go<T>(x: T) where T: Give<u8, Out = u8> + Give<u16, Out = String>",
        "go(x: impl Give<u8, Out = u8> + Give<u16, Out = String>)",
        "go<T: Both>(x: T)",
        "go(x: &dyn Both)",
    ] {
        check_in(&format!("{lib}\npub fn {x}"), body);
    }
    // On an associated type.
    let lib = format!("{lib}\npub trait Has {{ type Item; }}");
    let x = "go<T: Has<Item: Give<u8, Out = u8> + Give<u16, Out = String>>>(item: T::Item)";
    let on_item = "\
let a = Default::default(); // a: u16
let out = item.give(a); // out: String
let b: u16 = a; // b: u16";
    check_in(&format!("{lib}\npub fn {x}"), on_item);
    // As a path.
    let x = "go<T: Give<u8, Out = u8> + Give<u16, Out = String>>(x: T)";
    for call in ["T::give(&x, a)", "<T as Give<_>>::give(&x, a)"] {
        let body = format!(
            "let a = Default::default(); // a: u16\nlet out = {call}; // out: String\nlet b: u16 = a; // b: u16"
        );
        check_in(&format!("{lib}\npub fn {x}"), &body);
    }
    // What the call gives says what `a` is.
    let by_out = "let a = Default::default(); // a: u16\nlet out: String = x.give(a); // out: String\nlet b: u16 = a; // b: u16";
    check_in(&format!("{lib}\npub fn {x}"), by_out);
    // Nothing says what `a` is (E0790), or the code says `u32`, which no bound has (E0277): rustc refuses both, so no
    // bound is taken.
    for body in [
        "let out = x.give(a);",
        "let out = x.give(a);\nlet b: u32 = a;",
    ] {
        let body = format!("let a = Default::default();\n{body}");
        let text = format!("{lib}\npub fn {x} {{\n{body}\n}}");
        let found = locals(&parse_in("2021", &text));
        assert!(
            found.iter().any(|(name, _)| name == "out"),
            "{text}: {found:?}"
        );
        for (name, ty) in &found {
            if ["a", "out", "b"].contains(&name.as_str()) {
                assert!(ty.starts_with("? "), "{name}: {ty} in {text}");
            }
        }
    }
}

/// The same where the method gives nothing, so only the code after the call says what `a` is. Before, the first bound was
/// taken as certain, and `a` was `u8`: a wrong type that counted as certain.
#[test]
fn a_method_of_several_bounds_lets_its_argument_be_decided_later() {
    let lib = "\
pub trait Give<A> { fn plain(&self, a: A); }
pub trait Both: Give<u8> + Give<u16> {}";
    let body = "\
let a = Default::default(); // a: u16
x.plain(a);
let b: u16 = a; // b: u16";
    for x in [
        "go<T: Give<u8> + Give<u16>>(x: T)",
        "go<T: Give<u8>>(x: T) where T: Give<u16>",
        "go<T>(x: T) where T: Give<u8> + Give<u16>",
        "go(x: impl Give<u8> + Give<u16>)",
        "go<T: Both>(x: T)",
        "go(x: &dyn Both)",
    ] {
        check_in(&format!("{lib}\npub fn {x}"), body);
    }
    let lib = format!("{lib}\npub trait Has {{ type Item; }}");
    let x = "go<T: Has<Item: Give<u8> + Give<u16>>>(item: T::Item)";
    let on_item = "\
let a = Default::default(); // a: u16
item.plain(a);
let b: u16 = a; // b: u16";
    check_in(&format!("{lib}\npub fn {x}"), on_item);
    for call in ["T::plain(&x, a)", "<T as Give<_>>::plain(&x, a)"] {
        let x = "go<T: Give<u8> + Give<u16>>(x: T)";
        let body =
            format!("let a = Default::default(); // a: u16\n{call};\nlet b: u16 = a; // b: u16");
        check_in(&format!("{lib}\npub fn {x}"), &body);
    }
    // Nothing says what `a` is: rustc refuses it (E0790), and `a` stays open.
    let x = "go<T: Give<u8> + Give<u16>>(x: T)";
    let text = format!("{lib}\npub fn {x} {{\nlet a = Default::default();\nx.plain(a);\n}}");
    let found = locals(&parse_in("2021", &text));
    let a = &found.iter().find(|(name, _)| name == "a").expect("`a`").1;
    assert!(a.starts_with("? "), "{text}: {found:?}");
    // With `u32`, which no bound has, rustc refuses it too (E0277). Nothing asks for the goal here, so ploke has only
    // what the code says: `u32`, and not the `u8` of the first bound.
    let text = format!(
        "{lib}\npub fn {x} {{\nlet a = Default::default();\nx.plain(a);\nlet b: u32 = a;\n}}"
    );
    let found = locals(&parse_in("2021", &text));
    let said = |name: &str| {
        found
            .iter()
            .find(|(own, _)| own == name)
            .expect(name)
            .1
            .clone()
    };
    assert_eq!(
        (said("a"), said("b")),
        ("u32".to_string(), "u32".to_string()),
        "{text}"
    );
}

/// The same where several impls of one trait have the method: rustc takes the method of the trait too, and the code says
/// which impl.
#[test]
fn a_method_of_several_impls_lets_its_argument_be_decided_later() {
    let lib = "\
pub trait Give<A> { type Out; fn give(&self, a: A) -> Self::Out; fn plain(&self, a: A); }
pub struct Cup;
impl Give<u8> for Cup { type Out = bool; fn give(&self, a: u8) -> bool { true } fn plain(&self, _: u8) {} }
impl Give<u16> for Cup { type Out = char; fn give(&self, _: u16) -> char { 'a' } fn plain(&self, _: u16) {} }";
    let x = "go(x: Cup)";
    let given = "\
let a = Default::default(); // a: u16
let out = x.give(a); // out: char
let b: u16 = a; // b: u16";
    check_in(&format!("{lib}\npub fn {x}"), given);
    let plain = "\
let a = Default::default(); // a: u16
x.plain(a);
let b: u16 = a; // b: u16";
    check_in(&format!("{lib}\npub fn {x}"), plain);
}

/// An associated `const` by path with several bounds of one trait is one item too: rustc takes it, and the code says what
/// `n` is. (`T::Out`, an associated type, rustc refuses: E0221.)
#[test]
fn a_const_of_several_bounds_lets_its_type_be_decided_later() {
    let lib = "pub trait HasN<A> { const N: A; }";
    let x = "go<T: HasN<u8> + HasN<u16>>()";
    let body = "let n = T::N; // n: u16\nlet b: u16 = n; // b: u16";
    check_in(&format!("{lib}\npub fn {x}"), body);
    let text = format!("{lib}\npub fn {x} {{\nlet n = T::N;\n}}");
    let found = locals(&parse_in("2021", &text));
    let n = &found.iter().find(|(name, _)| name == "n").expect("`n`").1;
    assert!(n.starts_with("? "), "{text}: {found:?}");
}

/// The same name in two traits is two methods, and rustc refuses the call (E0034, see the programs of the commit). So the
/// first bound is not taken either.
#[test]
fn the_same_name_in_two_traits_stays_ambiguous() {
    let lib = "\
pub trait Give<A> { fn give(&self, a: A) -> u8; fn plain(&self, a: A); }
pub trait Lend<A> { fn give(&self, a: A) -> u8; fn plain(&self, a: A); }";
    for body in ["x.give(a);", "x.plain(a);"] {
        let text = format!(
            "{lib}\npub fn go<T: Give<u8> + Lend<u16>>(x: T) {{\nlet a = Default::default();\n{body}\nlet b: u16 = a;\n}}"
        );
        let found = locals(&parse_in("2021", &text));
        let a = found.iter().find(|(name, _)| name == "a").expect("`a`");
        assert!(a.1.starts_with("? "), "{body}: {found:?}");
    }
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
        "cup: ? doubt about a type",
        "all: ? doubt about a type",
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

/// The methods of an impl without a trait can be those of another type of this package, but not of one from elsewhere (E0116).
#[test]
fn an_impl_for_a_name_that_another_own_type_can_have_gives_it_methods() {
    let text = "\
pub mod a { pub struct Plain(u8); pub struct Other(u8); }
#[cfg(by_script)] pub use a::Plain as Raw;
#[cfg(not(by_script))] pub struct Raw(u8);
impl Raw { pub fn go(&self) { self.go(); } }
fn own(raw: Raw, plain: a::Plain) { raw.go(); plain.go(); }
";
    let output = parse_with("2021", text, |folder| {
        super::body_names::pin("1.101.0")(folder);
        std::fs::write(folder.join("build.rs"), "fn main() {}").expect("file");
    });
    let uses = uses_of_parsed(&output, text, |kind| kind == UseKind::MethodCall);
    let known = "go MethodCall Method@4";
    let maybe = "go MethodCall Method@4, ? doubt";
    assert_eq!(uses, [known, "go MethodCall ? doubt about a type", maybe]);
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
fn with_types(text: &str) -> Vec<String> {
    let of = |(name, ty): (String, String)| format!("{name}: {ty}");
    let found = locals(&parse_in("2021", text));
    found.into_iter().map(of).collect()
}

#[test]
fn a_number_without_a_suffix_has_the_methods_of_traits() {
    let text = "\
trait Says { fn say<S>(&self, value: S) -> S; }
impl Says for i32 { fn say<S>(&self, value: S) -> S { value } }
impl Says for u8 { fn say<S>(&self, value: S) -> S { value } }
fn go() -> u8 { let one = 1; let own = one.say('a'); let next = 2; let more = next.say(true); next }";
    let wanted = ["one: i32", "own: char", "next: u8", "more: bool"];
    assert_eq!(with_types(text), wanted);
}

/// In rustc, `traits_in_scope` begins with the trait of the impl around the code.
#[test]
fn the_trait_of_an_impl_needs_no_use_inside_of_it() {
    let text = "\
mod far { pub trait Says { fn say(&self) -> u8; } }
struct Inner;
struct Outer(Inner);
impl far::Says for Inner { fn say(&self) -> u8 { 1 } }
impl far::Says for Outer { fn say(&self) -> u8 { self.0.say() } }";
    let uses = uses_of_parsed(&parse_in("2021", text), text, |kind| {
        kind == UseKind::MethodCall
    });
    assert_eq!(uses, ["say MethodCall Method@4"]);
}

/// An impl inside of a function could be one for `&[u8]`. If it takes no range, rustc does not stop there.
#[test]
fn an_impl_inside_of_code_does_not_hide_the_index_of_a_slice() {
    let text = "\
struct All(Vec<u8>);
impl std::ops::Index<usize> for All { type Output = u8; fn index(&self, at: usize) -> &u8 { &self.0[at] } }
fn other() { impl Clone for All { fn clone(&self) -> All { All(Vec::new()) } } }
fn go(all: &[u8], at: usize) { let rest = &all[at..]; let one = all[at]; }";
    assert_eq!(
        with_types(text),
        ["all: &[u8]", "at: usize", "rest: &[u8]", "one: u8"]
    );
}

#[test]
fn a_loop_over_numbers_takes_them_from_where_they_go() {
    let text = "\
fn word(at: usize) {}
fn go() { for step in 0..64 { let rest = step % 16; word(rest); } for own in 0..=3 { let next = own + 1; } }";
    let wanted = ["step: usize", "rest: usize", "own: i32", "next: i32"];
    assert_eq!(with_types(text), wanted);
}

/// The short list of `std` has `IntoIterator` for each iterator and `Iterator` for `&mut` of one, but not all of `HashMap`.
#[test]
fn an_impl_that_may_not_hold_does_not_say_a_type() {
    let text = "\
use std::collections::HashMap;
fn go(all: &mut HashMap<String, u8>) { for own in all { let next = own; } }";
    let wanted = ["own: ? doubt about a type", "next: ? doubt about a type"];
    assert_eq!(with_types(text)[1..], wanted);
}

/// What is in the array is open, but not that it is one, and an index by `..` gives a slice of it.
#[test]
fn a_part_of_an_array_waits_for_what_is_in_it() {
    let text = "fn go() { let one = []; let all = &one[..]; let own: &[u8] = all; }";
    let wanted = ["one: [u8; 0]", "all: &[u8]", "own: &[u8]"];
    assert_eq!(with_types(text), wanted);
}

/// Each program with a local and its type, of which rustc says here whether it is right. In `open` ones ploke must not say it.
#[test]
fn a_step_that_may_fit_is_the_one() {
    const WRAP: &str = "\
use std::ops::{Deref, Index};
pub struct Lamp;
pub struct Cup(Lamp);
impl Deref for Cup { type Target = Lamp; fn deref(&self) -> &Lamp { &self.0 } }
pub struct Wrap(Vec<String>);
impl Deref for Wrap { type Target = [String]; fn deref(&self) -> &[String] { &self.0 } }
macro_rules! by { ($at:ty) => {
    impl Index<$at> for Wrap { type Output = str; fn index(&self, _: $at) -> &str { \"\" } }
} }
fn new<T>() -> T { loop {} }
";
    const BOX: &str = "\
pub struct Inner;
impl Inner { fn say(&self) -> char { 'a' } }
pub struct Pack<T>(T, Inner);
impl<T> std::ops::Deref for Pack<T> { type Target = Inner; fn deref(&self) -> &Inner { &self.1 } }
impl<T: Copy> Pack<T> { fn say(&self) -> u8 { 1 } }
fn new<T>() -> T { loop {} }
";
    let u8_and_u16 = "\
impl Index<u8> for Wrap { type Output = str; fn index(&self, _: u8) -> &str { \"\" } }
impl Index<u16> for Wrap { type Output = str; fn index(&self, _: u16) -> &str { \"\" } }";
    let by_lamp = "impl Index<&Lamp> for Wrap { type Output = str; fn index(&self, _: &Lamp) -> &str { \"\" } }";
    let hidden = "fn other() { by!(u8); }";
    let both = format!("{u8_and_u16} fn other() {{ by!(u32); }}");
    for (start, items, code, local, ty, is_open) in [
        (
            WRAP,
            u8_and_u16,
            "let at = 1; &w[at]; let one: u8 = at;",
            "at",
            "u8",
            false,
        ),
        (WRAP, hidden, "let at = 1; &w[at];", "at", "u8", true),
        // `Wrap` has an index whatever is hidden, so `*w` does not count, and later code says which one.
        (
            WRAP,
            &both,
            "let at = new(); let x = &w[at]; let one: u8 = at;",
            "x",
            "&str",
            false,
        ),
        (WRAP, "", "let at = 1; &w[at];", "at", "usize", false),
        // One impl says what the index is before the index is converted to it.
        (
            WRAP,
            by_lamp,
            "let mut at = new(); &w[&at]; at = Lamp;",
            "at",
            "Lamp",
            false,
        ),
        (
            WRAP,
            by_lamp,
            "let mut at = new(); at = Cup(Lamp); &w[&at];",
            "at",
            "Cup",
            false,
        ),
        // `T: Copy` may hold when the method is chosen.
        (
            BOX,
            "",
            "let a = new(); let p = Pack(a, Inner); let own = p.say(); let b: u16 = a;",
            "own",
            "u8",
            false,
        ),
    ] {
        let program = |end: &str| {
            let given = if start == WRAP { "w: Wrap" } else { "" };
            format!("{start}{items}\npub fn go({given}) {{ {code} {end} }}")
        };
        let end = format!("fn same<T>(_: &T, _: fn(T)) {{}} same(&{local}, |_: {ty}| ());");
        assert!(is_accepted(&program(&end)), "{}", program(&end));
        let found = with_types(&program(""));
        let own = found
            .iter()
            .rfind(|own| own.starts_with(&format!("{local}: ")));
        let own = own.unwrap_or_else(|| panic!("no `{local}` in {found:?}"));
        match is_open {
            true => assert!(own.contains(": ?"), "{own}: {}", program("")),
            false => assert_eq!(own, &format!("{local}: {ty}"), "{}", program("")),
        }
    }
    let late = "let a = new(); let p = Pack(a, Inner); let own = p.say(); let b: String = a;";
    assert!(
        !is_accepted(&format!("{BOX} pub fn go() {{ {late} }}")),
        "rustc went on to `Inner`"
    );
}

/// `Own: http::Layer` is not known, and the function has another impl that nobody has read.
#[test]
fn the_only_impl_that_is_read_needs_a_whole_list() {
    let start = "\
struct Own; struct Lamp<T>(T);
trait Shape { type Unit; }
impl<T: http::Layer> Shape for Lamp<T> { type Unit = u8; }
fn unit<T: Shape>(of: T) -> T::Unit { loop {} }
fn new<T>() -> T { loop {} }
fn go() { let known = unit(Lamp(Own)); let open = new(); let late = unit(Lamp(open)); let own: Own = open; }";
    let types = |more: &str| with_types(&format!("{start}\n{more}"));
    // The impl says it. Without an unknown the question may be a trial, as whether `*x` is possible, so what the impl asks counts.
    let known = "known: ? doubt about a type";
    assert_eq!(types(""), [known, "open: Own", "late: u8", "own: Own"]);
    let hidden = types(
        "fn hide() { mod own { impl crate::Shape for crate::Lamp<crate::Own> { type Unit = String; } } }",
    );
    assert_eq!(hidden[0], known);
    assert!(hidden[2].starts_with("late: ?"), "{hidden:?}");
    // With both, the code compiles only if the first is not for `Own`.
    let both = types("fn hide() { impl Shape for Lamp<Own> { type Unit = String; } }");
    assert_eq!(both[0], "known: String");
}

/// `serde` can have a type with the name `usize`, so nobody knows what is written there. It is not a `_`, which takes the type
/// that it is given.
#[test]
fn a_name_that_can_be_of_another_package_is_no_unknown() {
    let text = "\
use serde::*;
mod inside { pub fn at() -> u32 { 1 } }
fn go() { let at = inside::at(); let own = at as usize; let new: usize = 1; let any: Vec<usize> = Vec::new(); let any = at as _; }";
    let open = |name: &str| format!("{name}: ? written type");
    let known = |name: &str| format!("{name}: u32");
    let wanted = [
        known("at"),
        open("own"),
        open("new"),
        open("any"),
        known("any"),
    ];
    assert_eq!(with_types(text), wanted);
}

/// A block whose value never comes gives what is asked for, or what the other arms give (`check_expr_block` in
/// `rustc_hir_typeck/src/fn_ctxt/checks.rs`). One that has no value is `!`.
#[test]
fn a_block_that_ends_with_a_way_out_has_the_type_of_its_place() {
    let text = "\
fn go(all: Option<u8>) -> Result<(), u8> {
    let own = match all { Some(at) => at, _ => { return Err(1) } };
    let new = if own > 1 { own } else { return Err(2); };
    Ok(())
}";
    let output = parse_in("2021", text);
    assert_eq!(types_of(&output, text, "{ return Err(1) }"), ["u8"]);
    assert_eq!(types_of(&output, text, "{ return Err(2); }"), ["!"]);
}

/// Where nobody knows what a call takes, its arguments can be converted inside of a `&` too.
#[test]
fn what_is_in_an_argument_of_an_unknown_call_is_open() {
    let text = "\
struct Table { name: String }
fn go(stored: serde::Stored, table: Table) { stored.add(&[&table.name]); let own = &[&table.name]; }";
    let output = parse_in("2021", text);
    let found = types_of(&output, text, "[&table.name]");
    let [open, own] = &found[..] else {
        panic!("{found:?}");
    };
    assert!(open.contains('?'), "{open}");
    assert_eq!(own, "[&String; 1]");
}

/// Only the build script decides what `Text` is, so the value beside it does not say it: a `&String` can be converted.
#[test]
fn a_type_that_the_build_script_decides_is_no_unknown() {
    let text = "\
#[cfg(by_script)] type Text<'a> = &'a str;
#[cfg(not(by_script))] type Text<'a> = &'a String;
fn go(all: String) { let own: Text = &all; }";
    let output = parse_with("2021", text, |folder| {
        super::body_names::pin("1.101.0")(folder);
        std::fs::write(folder.join("build.rs"), "fn main() {}").expect("file");
    });
    let found = locals(&output);
    assert_eq!(found[1], ("own".into(), "? written type".into()));
}

/// A module has the name of an optional dependency that is off.
#[test]
fn a_dependency_that_is_off_hides_no_module() {
    let text = "\
pub use tools::Lamp;
pub use tools::make as other;
pub mod tools { pub struct Lamp; pub fn make() -> Lamp { Lamp } }
pub mod user { pub fn all(a: crate::Lamp) {} }
fn go(a: Lamp, b: tools::Lamp) { let c = other(); let d = tools::make(); }";
    let output = parse_with("2021", text, |folder| {
        super::body_names::pin("1.101.0")(folder);
        let path = folder.join("Cargo.toml");
        let manifest = std::fs::read_to_string(&path).expect("the manifest");
        let line = "tools = { version = \"1\", optional = true }\n";
        std::fs::write(&path, manifest + line).expect("the manifest");
    });
    let of = |(name, ty): (String, String)| format!("{name}: {ty}");
    let found: Vec<_> = locals(&output).into_iter().map(of).collect();
    assert_eq!(found, ["a: Lamp", "b: Lamp", "c: Lamp", "d: Lamp"]);
}

/// What `all[at]` gives waits for the type of `at`.
#[test]
fn an_index_that_is_known_later_gives_its_part_later() {
    let text = "\
fn go(all: &[String], at: usize) {
    let mut last = None;
    loop {
        if let Some(last) = last { let before = &all[last]; }
        last = Some(at);
    }
}";
    let found = with_types(text);
    for own in ["before: &String", "last: usize"] {
        assert!(found.iter().any(|found| found == own), "{own}: {found:?}");
    }
}

/// So does what the other operators give: `!`, `-` and `*` of a type with a part that later code says.
#[test]
fn an_operator_gives_its_type_later() {
    let text = "\
pub struct Own<T>(T);
impl std::ops::Not for Own<u8> { type Output = bool; fn not(self) -> bool { true } }
impl std::ops::Not for Own<u16> { type Output = char; fn not(self) -> char { 'a' } }
impl std::ops::Neg for Own<u8> { type Output = bool; fn neg(self) -> bool { true } }
impl std::ops::Neg for Own<u16> { type Output = char; fn neg(self) -> char { 'a' } }
impl std::ops::Deref for Own<u8> { type Target = bool; fn deref(&self) -> &bool { &true } }
impl std::ops::Deref for Own<u16> { type Target = char; fn deref(&self) -> &char { &'a' } }
fn open<T>() -> Option<T> { None }
fn part<T>(_: &Option<T>) -> Own<T> { loop {} }
fn same<T>(_: &Option<T>, _: T) {}
fn go() {
    let (a, b, c) = (open(), open(), open());
    let (x, y, z) = (part(&a), part(&b), part(&c));
    let not = !x; let neg = -y; let part = *z;
    same(&a, 1u16); same(&b, 1u8); same(&c, 1u16);
}";
    let found = with_types(text);
    for own in ["not: char", "neg: bool", "part: char"] {
        assert!(found.iter().any(|found| found == own), "{own}: {found:?}");
    }
}

/// A macro call among the items of a `mod` in a body makes items and is no value.
#[test]
fn a_macro_among_the_items_of_an_inner_module_is_no_value() {
    let text = "\
macro_rules! lamp { () => { pub struct Lamp; } }
fn go() { mod inner { lamp!(); #[derive(Debug)] pub enum Out { One } } let own = inner::Out::One; }";
    let output = parse_in("2021", text);
    assert_eq!(types_of(&output, text, "lamp!()"), ["()"]);
}

/// The types of these pieces of functions in `text`, which rustc accepts.
#[track_caller]
fn check_types(text: &str, expected: &[(&str, &str, &str)]) {
    let text = format!("#![allow(warnings)]\n{text}");
    assert!(is_accepted(&text), "{text}");
    let output = parse_in("2021", &text);
    for (name, piece, ty) in expected {
        let found = types_in(&output, (name, &text), piece);
        assert_eq!(found.join(" and "), *ty, "{piece}");
    }
}

/// `{ stop() }` is converted to the type of the other arm, but not `{ stop(); }`.
#[test]
fn a_block_that_ends_in_a_never_is_converted() {
    let text = "\
fn stop() -> ! { loop {} }
fn go(on: bool) {
    let all = if on { 1usize } else { stop() };
    let more = match on { true => { stop() } false => 'a' };
    let last = if on { true } else { stop(); };
}";
    let expected = [
        ("go", "{ stop() }", "usize and char"),
        ("go", "{ stop(); }", "!"),
    ];
    check_types(text, &expected);
}

/// The one impl that fits a number says which one it is, also if the number gets to the goal later.
#[test]
fn an_impl_says_which_number_it_is() {
    let text = "\
struct Code; struct Wide(u64);
impl TryFrom<u16> for Code { type Error = u8; fn try_from(_: u16) -> Result<Code, u8> { Ok(Code) } }
impl<'a> TryFrom<&'a str> for Code { type Error = u8; fn try_from(_: &'a str) -> Result<Code, u8> { Ok(Code) } }
trait Made<T> { fn made(t: T) -> Self; }
impl Made<u64> for Wide { fn made(a: u64) -> Wide { Wide(a) } }
impl<T> Made<T> for T { fn made(t: T) -> T { t } }
fn status<T>(t: T) where T: TryInto<Code>, <T as TryInto<Code>>::Error: Into<u32> {}
fn go() { let n = 200; status(n); let m = 7; let w = Wide::made(m); }";
    check_types(text, &[("go", "200", "u16"), ("go", "7", "u64")]);
}

/// A bound of `T::Item` says nothing about a number.
#[test]
fn a_type_of_a_bound_is_no_number() {
    let text = "\
trait Shape { fn on(self) -> Self; }
impl Shape for u8 { fn on(self) -> u8 { self } }
impl Shape for u16 { fn on(self) -> u16 { self } }
fn same<T: Shape>(t: T) -> T { t }
fn go<I: Iterator>(all: I) -> u16 where I::Item: Shape { let one = same(5); one }";
    check_types(text, &[("go", "5", "u16"), ("go", "same(5)", "u16")]);
}

/// What is expected of an expression says nothing about a part that is converted later: each call keeps its own type.
#[test]
fn an_expected_type_without_a_size_is_only_a_hint() {
    let text = "\
use std::{cell::RefCell, future::Future, pin::Pin, rc::Rc};
trait Shape {} struct Lamp; impl Shape for Lamp {}
struct Own<A, T: ?Sized>(A, T);
impl<A, T> Own<A, T> { fn new(a: A, t: T) -> Self { Own(a, t) } }
fn boxed<T>(t: T) -> Box<T> { loop {} }
fn pinned<T>(t: T) -> Pin<Box<T>> { loop {} }
fn counted<T>(t: T) -> Rc<RefCell<T>> { loop {} }
fn one() -> Box<Own<u8, dyn Shape>> { boxed(Own::new(1, Lamp)) }
fn two() -> Rc<RefCell<dyn Shape>> { counted(Lamp) }
fn three() -> Box<Own<u16, dyn Shape>> { boxed(Own(2, Lamp)) }
fn four() -> Pin<Box<dyn Shape>> { pinned(Lamp) }
fn five() -> Pin<Box<dyn Future<Output = u8>>> { pinned(async { 1 }) }
fn six<'a>(own: Pin<&'a mut Lamp>) -> Pin<&'a mut dyn Shape> { own }";
    let expected = [
        ("one", "Own::new(1, Lamp)", "Own<u8, Lamp>"),
        ("two", "counted(Lamp)", "Rc<RefCell<Lamp>>"),
        ("three", "Own(2, Lamp)", "Own<u16, Lamp>"),
        ("four", "pinned(Lamp)", "Pin<Box<Lamp>>"),
        ("five", "pinned(async { 1 })", "Pin<Box<{async -> u8}>>"),
    ];
    check_types(text, &expected);
}

/// If one argument is written, the others have their defaults. If none is, each is open.
#[test]
fn a_missing_argument_has_its_default_after_a_written_one() {
    let text = "\
struct Own<A, B = u32>(A, B);
impl<A: Default, B: Default> Own<A, B> { fn new() -> Self { Own(A::default(), B::default()) } fn set(&mut self, b: B) {} }
fn go() { let mut own = Own::<_>::new(); own.0 = 'a'; own.set(7); }
fn other() { let mut own = Own::new(); own.0 = 'a'; own.set(9); }";
    let expected = [
        ("go", "7", "u32"),
        ("other", "9", "i32"),
        ("go", "Own::<_>::new()", "Own<char, u32>"),
    ];
    check_types(text, &expected);
}

/// The last field of a struct can lead to the struct itself.
#[test]
fn a_struct_that_has_itself_inside_has_an_end() {
    let text = "\
struct Node<T> { of: T, all: Vec<Node<T>> }
struct Leaf { all: Vec<Leaf> }
fn boxed<T>(t: T) -> Box<T> { loop {} }
fn new<T>() -> T { loop {} }
fn go() -> Box<Node<u8>> { let leaf: Box<Leaf> = boxed(new()); let own = boxed(new()); let more: Box<Node<u8>> = own; boxed(new()) }
fn other() -> Box<Node<u8>> { let all = Vec::new(); let own = boxed(Node { of: new(), all }); own }";
    let expected = [
        (
            "go",
            "boxed(new())",
            "Box<Leaf> and Box<Node<u8>> and Box<Node<u8>>",
        ),
        ("other", "new()", "u8"),
    ];
    check_types(text, &expected);
}

/// rustc gives the macro the tokens of the item and forgets them (`rustc_expand/src/expand.rs`). So what the item says is
/// known only without the attribute.
#[test]
fn what_an_item_under_an_attribute_macro_says_is_open() {
    let cases = [
        ("alias", "@ type L = Lamp;", "None::<L>", "Option<Lamp>"),
        (
            "around",
            "@ mod m { pub type L = crate::Lamp; }",
            "None::<m::L>",
            "Option<Lamp>",
        ),
        ("function", "@ fn f() -> Lamp { Lamp }", "f()", "Lamp"),
        ("no output", "@ fn f() {}", "f()", "()"),
        (
            "async",
            "@ async fn f() -> Lamp { Lamp }",
            "f().await",
            "Lamp",
        ),
        ("const", "@ const C: Lamp = Lamp;", "C", "Lamp"),
        ("static", "@ static C: &Lamp = &Lamp;", "C", "&Lamp"),
        ("field", "@ struct S { of: Lamp }", "any::<S>().of", "Lamp"),
        (
            "variant",
            "@ enum S { Of(Lamp) }",
            "match any::<S>() { S::Of(x) => x }",
            "Lamp",
        ),
        (
            "default",
            "struct G<T>(T); @ struct S<T = Lamp>(T);",
            "any::<S>().0",
            "Lamp",
        ),
        (
            "impl",
            "@ impl Lamp { fn f() -> Lamp { Lamp } }",
            "Lamp::f()",
            "Lamp",
        ),
        (
            "method",
            "impl Lamp { @ fn f(&self) -> Lamp { Lamp } }",
            "Lamp.f()",
            "Lamp",
        ),
        (
            "own const",
            "impl Lamp { @ const C: Lamp = Lamp; }",
            "Lamp::C",
            "Lamp",
        ),
        (
            "type of an impl",
            "trait Tr { type Out; } @ impl Tr for Lamp { type Out = Lamp; }",
            "None::<<Lamp as Tr>::Out>",
            "Option<Lamp>",
        ),
        (
            "own type",
            "trait Tr { type Out; } impl Tr for Lamp { @ type Out = Lamp; }",
            "None::<<Lamp as Tr>::Out>",
            "Option<Lamp>",
        ),
        (
            "trait",
            "@ trait Tr { fn f() -> Lamp { Lamp } } impl Tr for Lamp {}",
            "<Lamp as Tr>::f()",
            "Lamp",
        ),
    ];
    let mut wrong = Vec::new();
    for (name, items, value, known) in cases {
        for attribute in ["", "#[serde::other]"] {
            let items = items.replace('@', attribute);
            let text = format!(
                "#![allow(warnings)]\npub struct Lamp;\nfn any<T>() -> T {{ loop {{}} }}\n{items}\npub async fn go() {{ let a = {value}; }}"
            );
            let found = locals(&parse_in("2021", &text));
            let (_, ty) = found.iter().find(|(name, _)| name == "a").expect("`a`");
            let is_right = match attribute {
                "" => ty.replace("names::", "") == known,
                _ => ty.starts_with("? doubt"),
            };
            if !is_right {
                wrong.push(format!("{name} {attribute}: {ty}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// What `impl !Walk for Row<T>` asks of an unknown `T` is no reason to wait: `row.end()` is not that of `Walk`.
#[test]
fn a_negative_impl_does_not_count_for_an_open_type() {
    check_in(
        "\
#![feature(negative_impls)]
trait Walk { fn end(self) -> u8 where Self: Sized { 1 } }
struct Row<T>(Vec<T>);
impl<T> !Walk for Row<T> {}
impl<T> Row<T> { fn new() -> Self { Row(Vec::new()) } fn end(&self) -> Option<&T> { None } fn put(&mut self, t: T) {} }
trait Shine {} struct Few<T>(T); impl Shine for Few<u8> {} impl !Shine for Few<u16> {}
fn few<T>() -> Few<T> { loop {} }
fn lit<T>(_: &Few<T>) where Few<T>: Shine {}
fn go()",
        "\
let mut row = Row::new(); // row: Row<char>
let a = row.end(); // a: Option<&char>
row.put('a');
let few = few(); // few: Few<u8>
lit(&few);",
    );
}

/// Whoever takes the value of an `if` or `match` and has no type yet gets the joined type, not that of the first arm.
#[test]
fn an_open_type_waits_for_all_arms() {
    check(
        "\
let s: String = String::new();
let a = same(if lamp.on { &s } else { \"lit\" }); // a: &str
let b = same(match lamp.level { 1 => &s, 2 => stop(), _ => \"lit\" }); // b: &str
let c: _; c = if lamp.on { &s } else { \"lit\" }; // c: &str
let mut d = List::new(); // d: List<&str>
d.push(if lamp.on { &s } else { \"lit\" });
let e = same({ if lamp.on { &s } else { \"lit\" } }); // e: &str
let f: &str = if lamp.on { &s } else { \"lit\" }; // f: &str
let g = same(if lamp.on { 1 } else { lamp.level }); // g: u8
let h = same(if lamp.on { None } else if lamp.level == 1 { Some(1) } else { Some(2u16) }); // h: Option<u16>",
    );
}

/// The elements of an array and the values of a `loop` or block with a name have one place. The first one says its type,
/// and each part of the next ones is converted to that.
#[test]
fn the_first_of_several_values_says_what_the_next_ones_are() {
    check(
        "\
let s: String = String::new();
let a = [(\"a\", &*s), (\"b\", &s)]; // a: [(&str, &str); 2]
let b = [(1, &[1u8, 2][..]), (2, &[3])]; // b: [(i32, &[u8]); 2]
let c = same([(\"a\", &*s), (\"b\", &s)]); // c: [(&str, &str); 2]
let d = [&s, \"lit\", &s]; // d: [&str; 3]
let e = loop { if lamp.on { break (1, &*s); } break (2, &s); }; // e: (i32, &str)
let g = 'a: { if lamp.on { break 'a (1, &*s); } if lamp.level == 1 { break 'a (2, &s); } (3, \"lit\") }; // g: (i32, &str)
let h = same(loop { if lamp.on { break &*s; } break &s; }); // h: &str
let i = [stop(), 1u8]; // i: [u8; 2]
let j: [(&str, &[u8]); 2] = [(&s, &[1]), (\"b\", &[1, 2])]; // j: [(&str, &[u8]); 2]
let k: &[(&str, &[u8])] = &[(&s, &[1]), (\"b\", &[1, 2])]; // k: &[(&str, &[u8])]",
    );
}

/// `&mut` becomes `&`, and never the other way (`coerce_mutbls`, `rustc_hir_typeck/src/coercion.rs`).
#[test]
fn a_conversion_never_makes_a_mut() {
    check(
        "\
let (mut x, y) = (1u8, 2u8);
let a = if lamp.on { &mut x } else { &y }; // a: &u8
let b = if lamp.on { &y } else { &mut x }; // b: &u8
let c = same(if lamp.on { &mut x } else { &y }); // c: &u8
let d = [&mut x, &y]; // d: [&u8; 2]
let (p, q) = (&raw mut x, &raw const y);
let e = if lamp.on { p } else { q }; // e: *const u8
let f = if lamp.on { q } else { p }; // f: *const u8
let g = if lamp.on { &mut x } else { p }; // g: *mut u8
let h = if lamp.on { p } else { &mut x }; // h: *mut u8
let mut all = [1u8, 2];
let j: *const [u8] = &mut all; // j: *const [u8]",
    );
}

/// rustc reads the patterns of a `match`, and then of each arm the condition and the code (`check_expr_match`,
/// `rustc_hir_typeck/src/_match.rs`).
#[test]
fn the_condition_of_an_arm_comes_after_the_code_of_the_one_before() {
    check(
        "\
let s: String = String::new();
let mut a = List::new(); // a: List<&str>
match lamp.level { 0 => a.push(\"a\"), k if { a.push(&s); k > 1 } => {}, _ => {} }
let mut b = List::new(); // b: List<&String>
match lamp.level { k if { b.push(&s); k > 1 } => {}, _ => b.push(&s) }",
    );
}

/// `as u8` says what a number is, and not through an `if` or `match` (`Expectation::try_structurally_resolve_and_adjust_for_branches`).
#[test]
fn a_cast_says_nothing_to_the_arms() {
    let text = "\
fn go(on: bool) {
    let a = (if on { 300 } else { 301 }) as u8;
    let b = (match on { true => 302, false => 303 }) as u8;
    let c = 14 as u8;
    let d = { 15 } as u8;
    let e = -16 as i8;
}";
    let expected = ["300", "301", "302", "303"].map(|own| ("go", own, "i32"));
    let more = [("go", "14", "u8"), ("go", "15", "u8"), ("go", "16", "i8")];
    check_types(text, &[&expected[..], &more].concat());
}

/// What is expected and not known to ploke is known to rustc, which chooses by it.
#[test]
fn an_expected_type_that_is_not_known_decides_nothing() {
    let text = "\
fn wrap<T>(t: T) -> Option<T> { Some(t) }
fn go(s: String, on: bool) {
    let a = 1 as other::Size;
    let b: other::List = wrap(&s);
    let c: Option<other::Name> = wrap(&s);
    let d: other::Pair = (&s, 7);
    let e: other::Name = if on { &s } else { \"lit\" };
    let f = -2 as other::Size;
    let g: other::Many = [&s, &s];
}";
    let output = parse_in("2021", text);
    for piece in ["1", "wrap(&s)", "7", "2", "-2", "[&s, &s]"] {
        for ty in types_of(&output, text, piece) {
            assert!(ty.starts_with("? ") || ty.contains('_'), "{piece}: {ty}");
        }
    }
}

/// A macro can `break` out of a block with a name, as out of a `loop`.
#[test]
fn a_macro_can_give_the_value_of_a_block() {
    let text = "\
fn go(on: bool) {
    let a = 'a: { if on { other::leave!('a) } 5 };
    let b = 'b: { if on { break 'b 6u8; } 7 };
    let c = 'c: { let d = 'd: { other::leave!('c); }; 8 };
}";
    let found = with_types(text);
    for (own, is_known) in [("a: ", false), ("b: u8", true), ("c: ", false)] {
        let ty = found.iter().find(|found| found.starts_with(own));
        let ty = ty.unwrap_or_else(|| panic!("{own}: {found:?}"));
        assert_eq!(!ty.contains("? "), is_known, "{found:?}");
    }
}

/// A `fmt::Result` in a trait of the list is a `Result`, whatever stands first in the list.
#[test]
fn a_type_with_another_name_is_the_same_type() {
    check_in(
        "\
use std::fmt::{self, Write as _, Display, Error};
struct Lamp;
impl Display for Lamp { fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { Ok(()) } }
fn go(f: &mut fmt::Formatter<'_>, lamp: Lamp) -> fmt::Result",
        "\
let a = lamp.fmt(f); // a: Result<(), Error>
let b = Display::fmt(&lamp, f); // b: Result<(), Error>
let c: Result<(), fmt::Error> = lamp.fmt(f); // c: Result<(), Error>
a",
    );
}

/// A bound that names no parameter of the function does not go before the impls (`candidate_from_obligation_no_cache`,
/// `rustc_trait_selection/src/traits/select/mod.rs`).
#[test]
fn a_bound_without_a_parameter_says_nothing_new() {
    check_in(
        "\
struct Lamp; struct Room<T>(T);
trait Give<T> { fn give(&self) -> T; }
impl Give<u8> for Lamp { fn give(&self) -> u8 { 1 } }
impl Give<u16> for Lamp { fn give(&self) -> u16 { 1 } }
impl<T> Give<u8> for Room<T> { fn give(&self) -> u8 { 1 } }
impl<T> Give<u16> for Room<T> { fn give(&self) -> u16 { 1 } }
fn is_u16(x: u16) {}
fn go<S>(lamp: Lamp, room: Room<S>, bool: Room<u8>) where Lamp: Give<u8>, Room<u8>: Give<u8>, Room<S>: Give<u8>",
        "\
let a = lamp.give(); // a: u16
is_u16(a);
let b = room.give(); // b: u8
let c = bool.give(); // c: u16
is_u16(c);",
    );
}

/// What goes into a call that nobody knows can be decided by it, also as a part of another type.
#[test]
fn a_number_in_a_call_that_is_not_known_has_no_default() {
    let text = "\
struct Own<T>(T);
trait Give<T> { fn give(&self, by: T); }
fn wrap<T>(t: T) -> Own<T> { Own(t) }
fn go(all: other::List, own: &dyn Fn()) {
    let a = (true, 10);
    all.push(a);
    let b = Own((11, 'b'));
    all.push(b);
    let c = [12];
    all.push(c);
    let d = 13;
    let e = all.map(|| { let f = (d, 14); f });
    let g = || (15, 'g');
    all.push(g);
    all.at = wrap(16);
    let h = Own(17);
    all.push(&h);
    let i = 18;
    all.push(wrap((i, i)));
    let j = (19, 20);
    all.push(j.0);
    let k: (other::Name, _) = other::pair((21, 22));
}";
    let output = parse_in("2021", text);
    for number in (10..=22).filter(|number| *number != 20) {
        for ty in types_of(&output, text, &number.to_string()) {
            assert!(ty.starts_with("? ") || ty.contains('_'), "{number}: {ty}");
        }
    }
    assert_eq!(types_of(&output, text, "20"), ["i32"]);
}

/// `(a, b) = value` is `let (x, y) = value; a = x; b = y;` (`lower_expr_assign`, `rustc_ast_lowering/src/expr.rs`).
#[test]
fn what_an_assignment_takes_apart_is_not_what_the_value_has_to_be() {
    let text = "\
struct Pair<T>(T, u16);
struct Named<T> { a: T, b: u8 }
fn wrap<T>(t: T) -> Option<T> { Some(t) }
fn go(s: String) {
    let (mut a, mut b) = (\"\", 0u16);
    (a, b) = (&s, 1);
    [a, _] = [&s, &s];
    Pair(a, b) = Pair(&s, 2);
    Named { a, .. } = Named { a: &s, b: 3 };
    (.., (a, _), b) = ('c', (&s, 4), 5);
    (a, _) = (wrap(&s).unwrap(), 6);
    _ = 7;
    a = &s;
}";
    let expected = [
        ("go", "(&s, 1)", "(&String, u16)"),
        ("go", "[&s, &s]", "[&String; 2]"),
        ("go", "Pair(&s, 2)", "Pair<&String>"),
        ("go", "Named { a: &s, b: 3 }", "Named<&String>"),
        ("go", "('c', (&s, 4), 5)", "(char, (&String, i32), u16)"),
        ("go", "6", "i32"),
        ("go", "7", "i32"),
    ];
    check_types(text, &expected);
}

const TAKERS: &str = "\
pub struct Lamp { pub level: u8, pub name: String }
impl Lamp { pub fn level(&self) -> u8 { self.level } pub fn name(&self) -> &str { &self.name } }
pub trait Handler: Fn(u16) -> u8 {}
impl<T: Fn(u16) -> u8> Handler for T {}
pub struct Each<I, F>(I, F);
pub trait Steps { type Item; fn step(&mut self) -> Option<Self::Item>; }
impl Steps for Lamp { type Item = String; fn step(&mut self) -> Option<String> { None } }
impl<B, I: Steps, F: FnMut(I::Item) -> B> Steps for Each<I, F> { type Item = B; fn step(&mut self) -> Option<B> { None } }
pub fn with<A, B, F: FnOnce(A) -> B>(a: A, f: F) -> B { f(a) }
pub fn late<A, F>(f: F, a: A) where F: Fn(A) {}
pub fn all<A>(a: &[A], f: impl FnMut(&A) -> bool) {}
pub fn pointer(f: fn(i16) -> i8) {}
pub fn behind(f: &dyn Fn(u64)) {}
pub fn handled(f: impl Handler) {}
pub fn each<I: Steps, B, F: FnMut(I::Item) -> B>(i: I, f: F) -> Each<I, F> { Each(i, f) }
pub fn go(lamp: Lamp, by: &Lamp)";

/// D11: `design-closures.md`, rules C2 and C3.
#[test]
fn a_closure_takes_what_the_place_asks() {
    check_in(
        TAKERS,
        "\
with(by, |a| { // a: &Lamp
let b = a.level(); // b: u8
b });
late(|c| { // c: u64
}, 5u64);
all(&[lamp.level], |d| { // d: &u8
*d == 1 });
pointer(|g| { // g: i16
1 });
behind(&|h| { // h: u64
});
handled(|i| { // i: u16
1 });
let j: &dyn Fn(u8) -> u8 = &|k| { // k: u8
k };
with((by, 1u8), |(l, m)| { // l: &Lamp and m: u8
});
let n: fn(&Lamp) -> u8 = |o| { // o: &Lamp
o.level() };",
    );
}

#[test]
fn types_of_functions_are_read_in_code() {
    check_in(
        "pub struct Lamp { pub level: u8 }
pub trait Each { type Item; fn next(&mut self) -> Option<Self::Item>; }
macro_rules! small { () => { u16 } }
macro_rules! list { ($of:ty) => { Option<$of> } }
pub fn go<const N: usize, const IS: bool>(lamp: &Lamp, all: [u8; N])",
        "\
let a: &dyn Fn(&Lamp) -> u8 = &|p| { // p: &Lamp
p.level };
let b = a(lamp); // b: u8
let c: unsafe extern \"C\" fn(u8, char) = todo!(); // c: unsafe extern \"C\" fn(u8, char)
let d: fn(&Lamp) -> Option<&u8> = |y| Some(&y.level);
let e = d(lamp); // e: Option<&u8>
let f: &mut dyn Each<Item = char> = todo!();
let g = f.next(); // g: Option<char>
let h: small!() = 1; // h: u16
let i: Vec<small!()> = Vec::new(); // i: Vec<u16>
let j: list![u32] = None; // j: Option<u32>
let k = N; // k: usize
let l = if IS { [1; N] } else { all };
let q = l[0]; // q: u8
let m = b\"four\"; // m: &[u8; 4]
let n = |x: fn(u8)| x; // n: {closure(fn(u8)) -> fn(u8)} = _
let o: for<'a> fn(&'a u8) -> &'a u8 = |z| z; // o: fn(&u8) -> &u8",
    );
}

/// D12: C4 and C6.
#[test]
fn what_a_closure_returns_is_known_behind_it() {
    check_in(
        TAKERS,
        "\
let a = with(by, |x| x.name()); // a: &str
let b = with(1u8, |x| { if x == 1 { return 2u16; } 3 }); // b: u16
let c = |x: u8| x as u32 + 1;
let d = c(1); // d: u32
let e = |x| x;
let f: u8 = e(1); // f: u8
let g = each(lamp, |own| { // own: String
let len = own.len(); // len: ? several things = usize
1u16 }).step(); // g: Option<u16>
let h = |y: &Lamp| y.level();
let i = with(by, h); // i: u8
let j = |z| { // z: u64
z };
let k = with(7u64, j); // k: u64
let l = with(2u8, |x| -> u16 { x.into() }); // l: u16",
    );
}

/// rustc looks at the bounds of the place, and not at the impls that make them hold.
#[test]
fn an_impl_does_not_say_what_a_closure_takes() {
    check_in(
        "\
pub mod other { pub trait Unread { } impl<T> Unread for T {} pub fn take<F: Fn(u8)>(f: F) {} }
pub trait Own {}
impl<T: Fn(u8)> Own for T {}
pub fn only(f: impl Own) {}
pub fn go()",
        "\
other::take(|a| { // a: u8
});
only(|b: u8| { // b: u8
});",
    );
}

/// A function that is not called where its name stands has a type of its own, as a closure has.
#[test]
fn functions_as_values() {
    check_in(
        "\
pub struct Lamp { pub level: u8 }
pub struct Wrap<T>(pub T);
pub enum State { On(u8), Off }
pub trait Shape { fn size(&self) -> u16; }
impl Shape for Lamp { fn size(&self) -> u16 { 1 } }
impl Lamp { fn level(&self) -> u8 { 1 } fn made(level: u8) -> Lamp { Lamp { level } } }
pub fn same<T>(x: T) -> T { x }
pub fn name(lamp: &Lamp) -> char { 'a' }
pub fn other(lamp: &Lamp) -> char { 'b' }
pub unsafe fn risky(x: u8) -> u8 { x }
pub struct Row<T>(T);
impl<T> Row<T> { fn map<B, F: FnMut(T) -> B>(self, f: F) -> Row<B> { loop {} }
fn by<B, F: Fn(&T) -> B>(&self, f: F) -> B { loop {} }
fn first(self) -> T { loop {} } }
pub fn give<F>(f: F) -> F { f }
pub fn twice<F: Clone>(f: F) -> (F, F) { (f.clone(), f) }
pub trait Reads { type Output; fn read(self) -> Self::Output; }
impl<F: FnOnce(u8) -> Option<T>, T> Reads for F { type Output = T; fn read(self) -> T { loop {} } }
pub fn read<R: Reads>(by: R) -> Option<R::Output> { None }
pub trait Or { fn or(&self) -> u8; }
impl<F: Fn(u8) -> u8> Or for F { fn or(&self) -> u8 { 1 } }
pub fn go(row: Row<u8>, lamps: Row<Lamp>, flag: bool)",
        "\
let a = row.map(Lamp::made).first(); // a: Lamp
let b = lamps.by(Lamp::level); // b: u8
let c = lamps.by(name); // c: char
let d = lamps.by(Shape::size); // d: u16
let e = Row(1u8).map(Wrap).first(); // e: Wrap<u8>
let f = Row(1u8).map(State::On).first(); // f: State
let g = name; // g: {fn(&Lamp) -> char} = _
let h = if flag { name } else { other }; // h: fn(&Lamp) -> char
let i = [name, name]; // i: [{fn(&Lamp) -> char}; 2] = [_; 2]
let j = g(&Lamp { level: 1 }); // j: char
let k: fn(u8) -> Lamp = Lamp::made; // k: fn(u8) -> Lamp
let l = give(same)(1u16); // l: u16
let (m, n) = twice(Lamp::made); // m: {fn(u8) -> Lamp} = _
let o = n(1); // o: Lamp
let p = Lamp::made as fn(u8) -> Lamp; // p: fn(u8) -> Lamp
let u = read(|x| Some(1i8)); // u: Option<i8>
fn inner(x: u8) -> i64 { 1 }
let q = Row(1u8).map(inner).first(); // q: i64
let r = if flag { risky } else { risky }; // r: {fn(u8) -> u8} = _
let s = same::<u8>.or(); // s: u8
let t = Row(1u8).map(same).map(|x| x).first(); // t: u8",
    );
}

/// One closure behind another: what the first one returns is what the second one takes.
#[test]
fn closures_in_a_chain() {
    check_in(
        "\
pub struct Lamp { pub level: u8, pub name: String }
pub trait Steps { type Item; fn step(&mut self) -> Option<Self::Item>;
fn each<B, F: FnMut(Self::Item) -> B>(self, f: F) -> Each<Self, F> where Self: Sized { Each(self, f) }
fn keep<P: FnMut(&Self::Item) -> bool>(self, p: P) -> Keep<Self, P> where Self: Sized { Keep(self, p) }
fn most(self) -> Option<Self::Item> where Self: Sized, Self::Item: Order { None } }
pub trait Order { fn most(self, other: Self) -> Self where Self: Sized { self } }
impl Order for u16 {}
pub struct Each<I, F>(I, F);
pub struct Keep<I, P>(I, P);
impl Steps for Lamp { type Item = String; fn step(&mut self) -> Option<String> { None } }
impl<B, I: Steps, F: FnMut(I::Item) -> B> Steps for Each<I, F> { type Item = B; fn step(&mut self) -> Option<B> { None } }
impl<I: Steps, P: FnMut(&I::Item) -> bool> Steps for Keep<I, P> { type Item = I::Item; fn step(&mut self) -> Option<I::Item> { None } }
pub fn lamp() -> Lamp { loop {} }
pub struct Names<'a>(&'a [String]);
impl<'a> Steps for Names<'a> { type Item = &'a String; fn step(&mut self) -> Option<&'a String> { None } }
pub fn go(names: Names<'_>, others: Names<'_>)",
        "\
let g = names.each(|x| 1u16).keep(|x| true).step(); // g: Option<u16>
let h = others.keep(|x| true).each(|x| x).keep(|x| true).step(); // h: Option<&String>
let a = lamp().each(|x| 1u16).step(); // a: Option<u16>
let b = lamp().keep(|x| true).step(); // b: Option<String>
let c = lamp().each(|x| 1u16).keep(|x| true).step(); // c: Option<u16>
let d = lamp().each(|x| 1u16).each(|x| 'a').step(); // d: Option<char>
let e = lamp().each(|x| 1u16).most(); // e: Option<u16>
let f = lamp().keep(|x| true).each(|y| { // y: String
1u16 }).keep(|z| { // z: &u16
*z == 1 }).each(|own| { // own: u16
own == 1 }).step(); // f: Option<bool>",
    );
}

/// What the call of a type parameter, of a `dyn Fn()` or of a pointer to one gives.
#[test]
fn calls_of_values_by_their_traits() {
    check_in(
        "\
pub struct Lamp(u8);
pub trait Shape {}
pub type Handler = dyn Fn(Box<dyn Shape + Send>) -> u16 + Send + Sync;
pub fn lamp() -> Lamp { loop {} }
pub fn any<T>() -> T { loop {} }
pub fn go<F: Fn(u8) -> Lamp, G: FnMut(&Lamp) -> u16, H>(f: F, by: &F, mut g: G, h: H, boxed: Box<dyn Fn(u8, char) -> u32>,
to: &dyn Fn() -> Lamp, handler: Box<Handler>, shape: Box<dyn Shape + Send>, mut each: impl FnMut(&dyn Shape) -> bool,
one: &dyn Shape) where H: FnOnce() -> char",
        "\
let a = f(1); // a: Lamp
let b = by(1); // b: Lamp
let c = g(&a); // c: u16
let d = h(); // d: char
let e = boxed(1, 'a'); // e: u32
let i = to(); // i: Lamp
let j = handler(shape); // j: u16
let k = each(one); // k: bool
let l = any(); // l: u8
f(l);",
    );
}

/// `dyn FnMut(&dyn Shape)` has two that are not each other.
#[test]
fn a_dyn_inside_of_a_dyn_is_its_own() {
    check_in(
        "\
pub trait Shape { fn size(&self) -> u8; }
pub trait Each { fn each(&self, by: &mut dyn FnMut(&dyn Shape) -> u16) -> u32; }
pub fn go(each: &dyn Each, by: &mut dyn FnMut(&dyn Shape) -> u16, one: &dyn Shape)",
        "\
let a = by(one); // a: u16
let b = each.each(by); // b: u32
let c = each.each(&mut |own| own.size() as u16); // c: u32",
    );
}

/// What becomes a `dyn` learns from it.
#[test]
fn a_dyn_says_what_is_open_in_the_type_behind_it() {
    check_in(
        "\
pub struct Lamp;
pub trait Give { type Out; }
pub struct Own<T>(T);
impl<T> Give for Own<T> { type Out = T; }
pub fn take(x: &dyn Fn() -> u8) {}
pub fn wide(x: &dyn Give<Out = u16>) {}
pub fn any<T>() -> T { loop {} }
pub fn go()",
        "\
let a = || 1; // a: {closure() -> u8} = _
take(&a);
let c = a(); // c: u8
let d = || any(); // d: {closure() -> u8} = _
take(&d);
let e = d(); // e: u8
let x = 1; // x: u16
let f = Own(x); // f: Own<u16>
wide(&f);",
    );
}

/// An `async` block is never `Clone` or `Unpin`. What it keeps while it waits can be anything, so then `Send` is open.
#[test]
fn traits_of_async_blocks() {
    check_in(
        "\
pub trait Pinned { fn own(self) -> Self; }
impl<T: Unpin> Pinned for T { fn own(self) -> Self { self } }
pub trait Sent { fn sent(self) -> Self; }
impl<T: Send> Sent for T { fn sent(self) -> Self { self } }
pub async fn wait() {}
pub fn go(x: u8)",
        "\
let a = async move { x }; // a: {async -> u8} = _
let c = (&a).own(); // c: &{async -> u8} = _
let d = a.sent(); // d: {async -> u8} = _
let e = async { wait().await; 'a' }; // e: {async -> char} = _
let f = e.sent(); // f: ? doubt about a type = _",
    );
}

/// What an `async` block gives is what its code gives.
#[test]
fn async_blocks() {
    check_in(
        "\
pub struct Lamp(u8);
pub fn lamp() -> Lamp { loop {} }
pub struct Fault;
pub fn run<F: std::future::Future>(f: F) -> F::Output { loop {} }
pub async fn go(ok: bool, name: &str)",
        "\
let a = async { lamp() }.await; // a: Lamp
let b = async { let x = lamp(); if ok { return 1u8; } 2 }.await; // b: u8
let c = async { a.0 as u16 }; // c: {async -> u16} = _
let d = c.await; // d: u16
let e = run(async { async { name } }); // e: {async -> &str} = _
let f = e.await; // f: &str
let g = async { let x = 1; async { x }.await; 'a' }.await; // g: char
let h = run(async { if ok { Err(Fault)?; } Ok::<u8, Fault>(1) }); // h: Result<u8, Fault>",
    );
}

/// What `other` is for rustc. ploke takes each of these for a function of another package.
const OTHER: &str = "
pub mod other {
pub fn thing() -> &'static String { loop {} }
pub fn text() -> &'static str { \"\" }
pub fn level() -> u8 { 1 }
pub fn stop() -> ! { loop {} }
pub fn pair() -> (u8, bool) { (1, true) }
pub fn strs() -> Vec<&'static str> { Vec::new() }
pub fn lows() -> Vec<&'static dyn super::Low> { Vec::new() }
pub fn shapes() -> Vec<Box<dyn super::Shape>> { Vec::new() }
pub fn hooks() -> Vec<fn(u8) -> u8> { Vec::new() }
pub trait Turn<T> {}
impl Turn<u8> for u8 {}
/// A value of a type that only rustc sees.
pub fn any<T: super::Told>(_: T) -> T::By { loop {} }
}
impl Told for AsList { type By = List<String>; }
impl Told for AsPair { type By = Pair<Pair<Lamp>>; }
impl Told for AsBag { type By = Bag; }
impl Told for AsLamp { type By = &'static Lamp; }
impl Told for AsHook { type By = &'static dyn Fn(u8) -> char; }
impl Told for AsWhole { type By = Whole; }
impl Told for AsFew { type By = [u8; 2]; }
impl Told for AsPairs { type By = &'static Option<(u8, String)>; }
impl Told for AsTuple { type By = (&'static String, [u8; 2]); }
impl Told for AsMaybe { type By = Option<u8>; }
impl Told for AsU16 { type By = u16; }
";

/// Functions that say one type by another one. A tuple is never converted.
const SAID: &str = "
pub trait Low {}
impl<T> Low for Pair<T> {}
pub fn is_in<T>(x: &T, y: (T,)) {}
pub fn listed<T>(x: &Vec<T>) -> List<T> { List::new() }
pub fn alike<T>(x: List<T>, y: (T,)) {}
pub fn behind<T>(x: &T) -> Option<T> { None }
pub fn in_box<T>(x: Box<T>) -> Option<T> { None }
pub fn up(x: u8) -> u8 { x }
pub struct Said<'a> { pub to: &'a str }
pub trait Near<T> {}
impl Near<i32> for i32 {} impl Near<u8> for u8 {}
pub fn near<A: Near<B>, B: Near<A>>(x: A, y: B) {}
pub fn turned<A: other::Turn<B>, B: Near<B> + Clone>(x: A) -> B { loop {} }
pub fn put<T>(x: &mut List<T>, y: T) {}
pub fn of<T>() -> (T,) { loop {} }
pub fn by_two(x: u8, y: u16) -> Pair<u8> { Pair(x, y) }
pub trait Told { type By; }
pub struct AsList; pub struct AsPair; pub struct AsBag; pub struct AsLamp; pub struct AsHook; pub struct AsWhole; pub struct AsFew; pub struct AsPairs;
pub struct AsU16; pub struct AsMaybe; pub struct AsTuple;
pub struct Bag;
impl Bag {
pub fn gap(&self, x: u16) {}
pub fn any<T>(&self, x: T) -> T { x }
pub fn by<T>(&self, by: impl Fn(u8) -> T) -> T { loop {} }
pub fn cut(&self, x: &[u16], y: (i64, &u8)) {}
pub fn take(&self, x: Pair<u8>, y: &[Pair<i8>], z: (u64, Range<i16>), w: &[u32; 2]) {}
}
pub struct Whole;
impl std::ops::Deref for Whole { type Target = Lamp; fn deref(&self) -> &Lamp { loop {} } }
impl std::ops::Neg for Whole { type Output = Mode; fn neg(self) -> Mode { loop {} } }
impl std::ops::Not for Whole { type Output = Pair<u8>; fn not(self) -> Pair<u8> { loop {} } }
impl std::ops::Mul<char> for Whole { type Output = Lamp; fn mul(self, by: char) -> Lamp { loop {} } }
impl std::ops::Index<u16> for Whole { type Output = str; fn index(&self, by: u16) -> &str { loop {} } }
impl Iterator for Whole { type Item = i64; fn next(&mut self) -> Option<i64> { None } }
impl std::future::Future for Whole { type Output = char; fn poll(self: std::pin::Pin<&mut Self>, by: &mut std::task::Context<'_>) -> std::task::Poll<char> { loop {} } }
impl Clone for Whole { fn clone(&self) -> Self { Whole } }
";

#[track_caller]
fn check_late(body: &str) {
    let go = "pub fn go(lamp: Lamp, name: String, names: (&String,), strs: (&str,), level: u8, levels: (u8,), lows: (&dyn Low,), shapes: (Box<dyn Shape>,), hooks: (fn(u8) -> u8,), text: &'static str, boxed: Box<Lamp>)";
    check_beside(OTHER, &format!("{ITEMS}{SAID}{go}"), body);
}

/// A conversion waits until both types are known, whichever side is not (`Coerce::coerce`,
/// `rustc_hir_typeck/src/coercion.rs`): a `&` by its `Deref`, a `Box` to a trait, and a function to a pointer.
#[test]
fn a_conversion_waits_for_both_types() {
    check_late(
        "\
let a = other::thing(); // a: &String
let b: &str = a; // b: &str
is_in(&a, names);
let mut c = listed(&other::strs()); // c: List<&str>
put(&mut c, &name); alike(c, strs);
let mut d = listed(&other::shapes()); // d: List<Box<dyn Shape>>
put(&mut d, boxed); alike(d, shapes);
let mut e = listed(&other::hooks()); // e: List<fn(u8) -> u8>
put(&mut e, up); put(&mut e, |x| x); alike(e, hooks);",
    );
}

/// Into an open type nothing but a `!` is converted, so there the value alone says what it is.
#[test]
fn into_an_open_type_only_a_never_is_converted() {
    check_late(
        "\
let a = other::thing(); // a: &String
let mut b = List::new(); // b: List<&String>
put(&mut b, a); is_in(&a, names);
let mut c = List::new(); // c: List<&str>
if lamp.on { put(&mut c, other::stop()); }
alike(c, strs);
let d = other::level(); // d: u8
let mut e = 1; // e: u8
e = d; is_in(&d, levels);
let f = other::level(); // f: ? not found = u8
let mut g = List::new(); // g: ? not found = List<u8>
put(&mut g, f);",
    );
}

/// Behind a pointer an open type is that of the value, whatever that is (`coerce_unsized_old_solver`).
#[test]
fn behind_a_pointer_an_open_type_is_that_of_the_value() {
    check_late(
        "\
let a = other::level(); // a: u8
let b = behind(&a); // b: Option<u8>
is_in(&a, levels);
let c = [1u8, 2];
let d = behind(&c); // d: Option<[u8; 2]>
let e = in_box(boxed); // e: Option<Lamp>
let f = behind(&other::level()); // f: ? not found = Option<u8>",
    );
}

/// A method that is found late is the one that rustc has found, since rustc knew the type there. What it gives makes the next
/// one possible.
#[test]
fn a_late_method_gives_its_type() {
    check_late(
        "\
let a = other::any(AsPair); // a: Pair<Pair<Lamp>>
let b = a.first(); // b: &Pair<Lamp>
let c = b.first().name(); // c: &str
let d = b.first().level(); // d: u8
is_in(&a, of::<Pair<Pair<Lamp>>>());
let e = other::any(AsList); // e: ? not found = List<String>
let f = e.get(0); // f: ? not found = Option<&String>",
    );
}

/// What a late call takes says what its arguments are, and gives back what it says nothing of.
#[test]
fn a_late_method_takes_its_arguments() {
    check_late(
        "\
let a = other::any(AsBag); // a: Bag
let b = 1; // b: u16
a.gap(b);
let c = 1; // c: i32
let d = a.any(c); // d: i32
let e = a.any(1); // e: i32
let f = a.by(|x| {
let g = x; // g: u8
same(g) });
let r = a.by(|x| x); // r: u8
let h = a.by(|x| (x, 1)); // h: (u8, i32)
let i = (2, 3); // i: (i32, i32)
a.cut(&[i.0 as u16, 1], (4, &5));
let j: Pair<u8> = a.any(Pair(6, 7)); // j: Pair<u8>
let k: &str = a.any(&name); // k: &str
let l = 1; // l: ? not found = i32
other::any(AsBag).any(l);
is_in(&a, of::<Bag>());",
    );
}

/// What the code around an expression needs is a hint for its parts, also if that is known late.
#[test]
fn a_late_place_gives_a_hint() {
    check_late(
        "\
let g = other::any(AsBag); // g: Bag
let (h, i, j, k, l) = (1, 1, 1, 1, 1); // h: u8 and i: i8 and j: u64 and k: i16 and l: u32
g.take(Pair(h, 2), &[Pair(i, 2)], (j, k..3), &[l; 2]);
is_in(&g, of::<Bag>());
let mut a = other::any(AsLamp); // a: &Lamp
let b = by_two(1, 2); // b: Pair<u8>
let c = other::level(); // c: u8
let mut d = same(c); // d: u8
d = same(3);
let e = same(4); // e: u8
d = e;
is_in(&c, levels); is_in(&a, of::<&Lamp>());",
    );
}

/// The type of `x` is needed at `x.f`, `*x`, `-x`, `x * y`, `x[i]`, `x()`, `x?` and in `for`.
#[test]
fn each_late_place_gives_its_type() {
    check_late(
        "\
let a = other::any(AsLamp); // a: &Lamp
let b = a.level; // b: u8
let c = &a.name; // c: &String
is_in(&a, of::<&Lamp>());
let d = other::any(AsWhole); // d: Whole
let e = &*d; // e: &Lamp
let f = -d.clone(); // f: Mode
let g = d.clone() * 'a'; // g: Lamp
let h = &d[1]; // h: &str
let i = d.on; // i: bool
let z = !d.clone(); // z: Pair<u8>
for j in d.clone() {
let k = j; // j: i64 and k: i64
}
is_in(&d, of::<Whole>());
let l = other::any(AsHook); // l: &dyn Fn<(u8,)> = &dyn Fn(u8) -> char
let m = l(1); // m: char
is_in(&l, of::<&'static dyn Fn(u8) -> char>());
let r = async {
let s = d.await; // s: char
};
let t = |u: bool| {
let w = other::any(AsMaybe)?; // w: ? not found = u8
let x = other::any(AsMaybe); // x: Option<u8>
let y = x?; // y: u8
is_in(&x, of::<Option<u8>>());
Some(y) };
let n = other::any(AsFew); // n: [u8; 2]
let o = n[0]; // o: u8
for p in n {
let q = p; // p: u8 and q: u8
}
is_in(&n, of::<[u8; 2]>());",
    );
}

/// Both sides of an operator between numbers are one type, whichever of them is known late.
#[test]
fn late_numbers_are_the_same() {
    check_late(
        "\
let a = other::any(AsU16); // a: u16
let b = 1; // b: u16
let c = a + b; // c: u16
let d = 2; // d: u16
let e = d * a; // e: u16
let f = a == 3; // f: bool
let g = -1 + 1; // g: i32
let h = 1; // h: i32
let i = a << h; // i: u16
let mut j = a; // j: u16
let k = 4; // k: u16
j += k;
let l = 5; // l: u16
let m = l < a; // m: bool
is_in(&a, of::<u16>());",
    );
}

/// Whether a pattern looks through a `&` depends on the type of the value too.
#[test]
fn a_late_pattern_gives_types_to_its_names() {
    check_late(
        "\
let a = other::any(AsPairs); // a: &Option<(u8, String)>
match a { Some((b, c)) => {
let d = c; // b: &u8 and c: &String and d: &String
} None => {} }
if let Some((e @ 1..=3, _)) = a {
let _ = e; // e: &u8
}
let Some(f) = a else { return }; // f: &(u8, String)
is_in(&a, of::<&'static Option<(u8, String)>>());
let g = other::any(AsFew); // g: [u8; 2]
let [h, i] = g; // h: u8 and i: u8
let [j, ..] = &g; // j: &u8
let ([1, r] | [r, _]) = g;
let s = r; // s: u8
is_in(&g, of::<[u8; 2]>());
let k = other::any(AsLamp); // k: &Lamp
let Lamp { level: l, name: ref m, .. } = *k; // l: u8 and m: &String
let &Lamp { on: n, .. } = k; // n: bool
let o = |p| { same((p, k)).0 }; let Lamp { name: q, .. } = o(k); // q: &String
is_in(&k, of::<&Lamp>());",
    );
}

/// What the code shows is known also if the type never is. Behind a `&mut` there can be one more `&`.
#[test]
fn a_pattern_shows_that_its_names_are_references() {
    let text = "\
pub struct Pair<T>(pub T, pub u16);
pub fn go() {
let Pair(a, mut b) = &other::pair();
let Pair(c, ref d) = &mut other::pair();
let (ref e, ref mut f) = other::pair();
let &(g, _) = &other::pair();
}";
    let output = parse_in("2021", text);
    let graph = output.merged_graph.as_ref().expect("a graph");
    let impls = impls_of_trees(graph, &output.module_trees).expect("impls");
    let all = reports(&output);
    let [report] = &all[..] else {
        panic!("there is one function");
    };
    let locals = report.code.locals.iter().map(|(id, local)| {
        let Answer::AtLeast(more) = report.types.local(report.code, id) else {
            panic!("nobody has read `other`");
        };
        let name = report.code.text(local.name);
        format!("{name}: {}", impls[0].text(&more.found))
    });
    let locals: Vec<_> = locals.collect();
    let wanted = [
        "a: &_",
        "b: _",
        "c: _",
        "d: &_",
        "e: &_",
        "f: &mut _",
        "g: _",
    ];
    assert_eq!(locals, wanted);
}

/// `(a, b) = value` takes a late value apart too, and each part is converted to its place.
#[test]
fn a_late_value_is_taken_apart() {
    check_late(
        "\
let a = other::any(AsTuple); // a: (&String, [u8; 2])
let (mut b, mut c): (&str, _) = (text, 1); // b: &str and c: u8
(b, [c, _]) = a;
let mut d = List::new(); // d: List<&String>
let e;
(e, _) = a;
put(&mut d, e);
is_in(&a, of::<(&'static String, [u8; 2])>());",
    );
}

/// Several values of one place wait too, and go on in their order (`CoerceMany`).
#[test]
fn values_of_one_place_wait_for_each_other() {
    check_late(
        "\
let a = other::text(); // a: &str
let b = if lamp.on { a } else { &name }; // b: &str
let c = if lamp.on { &name } else { a }; // c: &str
let d = match level { 1 => &name, 2 => a, 3 => &name, _ => text }; // d: &str
let e = [&name, a, &name]; // e: [&str; 3]
let f = loop { if lamp.on { break a; } break &name; }; // f: &str
let g = 'a: { if lamp.on { break 'a a; } &name }; // g: &str
is_in(&a, strs);
let h = other::text(); // h: ? not found = &str
let i = if lamp.on { &name } else { h }; // i: ? not found = &str",
    );
}

/// A number, a `bool` or a tuple is never converted, and nothing but a `!` to it. So one such value says what the
/// place is, in every order. What is open in it, the others can say.
#[test]
fn a_type_without_conversions_says_what_all_values_are() {
    check_late(
        "\
let a = match level { 1 => other::level(), 2 => other::level(), _ => level }; // a: u8
let b = [level, other::level(), other::level()]; // b: [u8; 3]
let c = if lamp.on { (level, true) } else { other::pair() }; // c: (u8, bool)
let d = match level { 1 => other::pair(), 2 => other::pair(), _ => (1, true) }; // d: ? not found = (u8, bool)
let e = match level { 1 => other::stop(), 2 => other::stop(), _ => level }; // e: u8
let f = match level { 1 => other::pair(), 2 => other::pair(), _ => (level, true) }; // f: (u8, bool)
let g = [other::level(), other::level(), 1]; // g: ? not found = [u8; 3]
let h = [1, other::level(), other::level()]; // h: ? not found = [u8; 3]
let i = match level { 1 => other::text(), 2 => other::text(), _ => text }; // i: ? not found = &str",
    );
}

/// The same where a place is no argument: a local name with a type, an assignment, a field, a part of an array or a tuple, and
/// what a function gives.
#[test]
fn each_place_that_has_a_type_waits() {
    check_late(
        "\
let a = other::thing(); // a: &String
let b: &str = a; // b: &str
let mut c = text; // c: &str
c = a;
let d = Said { to: a }; // d: Said
let e: [&str; 2] = [a, text]; // e: [&str; 2]
let f: (&str, u8) = (a, 1); // f: (&str, u8)
let g: &str = if lamp.on { a } else { text }; // g: &str
let h: &str = { a }; // h: &str
let i: &str = loop { break a; }; // i: &str
let j = || -> &str { return a; }; j();
is_in(&a, names);",
    );
}

/// What a conversion can have decided is open again when it is known what it did. The number here is in no goal.
#[test]
fn an_answer_gives_back_what_it_had_touched() {
    check_late(
        "\
let a = Pair(1, 1); // a: Pair<i32>
let mut b = listed(&other::lows()); // b: List<&dyn Low>
put(&mut b, &a); alike(b, lows);
let c = Pair(1, 1); // c: ? not found = Pair<i32>
let mut d = listed(&other::lows()); // d: ? not found = List<&dyn Low>
put(&mut d, &c);",
    );
}

/// Two traits that name each other are no reason for each other: once the conversion is known, both numbers are open again.
#[test]
fn goals_in_a_circle_hold_nothing_back() {
    check_late(
        "\
let a = 1; // a: i32
let b = 2; // b: i32
let c = Pair(a, 1); // c: Pair<i32>
let mut d = listed(&other::lows()); // d: List<&dyn Low>
put(&mut d, &c); near(a, b); alike(d, lows);
let e = 1; // e: ? not found = i32
let f = 2; // f: ? not found = i32
let g = Pair(e, 1); // g: ? not found = Pair<i32>
let mut h = listed(&other::lows()); // h: ? not found = List<&dyn Low>
put(&mut h, &g); near(e, f);",
    );
}

/// If ploke has a doubt of its own about one of them, that is a reason for all, however often they are asked.
#[test]
fn a_doubt_in_a_circle_stays() {
    check_late(
        "\
let a = turned(level); // a: ? doubt about a type = u8",
    );
}
