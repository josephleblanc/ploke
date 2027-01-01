//! What operators, `for`, `?` and `.await` run and give, by `resolve::impls::operation`. rustc judges each answer: each
//! method of a test says when it runs, and the program is run. What ran has to be in the answer of ploke.

use std::process::Command;

use syn_parser::{
    parser::{
        ParsedCodeGraph,
        code::{MathOp, OrderOp},
        graph::GraphAccess,
        nodes::TypeDefNode,
    },
    resolve::impls::{
        AssocId, CodeOwner, Impls, Method, Operation, Outcome, Runs, Ty, impls_of_trees,
    },
};

use super::impls_of_type::parse;

/// Makes a value of each type, and says what ran.
const PRELUDE: &str = r#"
use std::cell::RefCell;
thread_local! { static RAN: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) }; }
pub fn ran(name: &'static str) { RAN.with(|all| all.borrow_mut().push(name)); }
pub fn taken() -> String {
    let mut all = RAN.with(|all| all.take());
    all.sort();
    all.dedup();
    all.join(", ")
}
pub trait Make: Sized { fn make() -> Self; }
macro_rules! make { ($($ty:ty = $value:expr;)*) => { $(impl Make for $ty { fn make() -> Self { $value } })* } }
make! { u8 = 1; i32 = 1; u32 = 1; usize = 0; f64 = 1.0; bool = true; char = 'a'; String = "a".to_string(); &'static str = "a"; std::ops::RangeFull = ..; }
impl<T: Make> Make for &'static T { fn make() -> Self { Box::leak(Box::new(T::make())) } }
impl<T: Make> Make for &'static mut T { fn make() -> Self { Box::leak(Box::new(T::make())) } }
impl<T: Make> Make for Box<T> { fn make() -> Self { Box::new(T::make()) } }
impl<T: Make> Make for std::rc::Rc<T> { fn make() -> Self { std::rc::Rc::new(T::make()) } }
impl<T: Make> Make for Vec<T> { fn make() -> Self { vec![T::make()] } }
impl<T: Make> Make for Option<T> { fn make() -> Self { Some(T::make()) } }
impl<T: Make> Make for [T; 1] { fn make() -> Self { [T::make()] } }
impl<A: Make, B: Make> Make for (A, B) { fn make() -> Self { (A::make(), B::make()) } }
impl<T, E: Make> Make for Result<T, E> { fn make() -> Self { Err(E::make()) } }
impl<B: Make, C> Make for std::ops::ControlFlow<B, C> { fn make() -> Self { Self::Break(B::make()) } }
impl<T: Make> Make for std::task::Poll<T> { fn make() -> Self { Self::Ready(T::make()) } }
impl<K: Make + Eq + std::hash::Hash, V: Make> Make for std::collections::HashMap<K, V> { fn make() -> Self { [(K::make(), V::make())].into_iter().collect() } }
pub fn wait<F: std::future::Future>(f: F) -> F::Output {
    let mut f = Box::pin(f);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    loop { if let std::task::Poll::Ready(x) = f.as_mut().poll(&mut cx) { return x; } }
}
"#;

/// `a + b` for these types, or `a?` in a function that gives `C`.
fn operation<'t>(code: &str, b: &'t Ty, given: &'t Ty) -> Operation<'t> {
    let math = |sign: &str| {
        Some(match sign {
            "+" => MathOp::Add,
            "-" => MathOp::Sub,
            "*" => MathOp::Mul,
            "&" => MathOp::BitAnd,
            "<<" => MathOp::Shl,
            _ => return None,
        })
    };
    match code {
        "!a" => Operation::Not,
        "-a" => Operation::Neg,
        "&*a" => Operation::Deref { is_written: false },
        "&mut *a" => Operation::Deref { is_written: true },
        "&a[b]" => Operation::Index {
            at: b,
            is_written: false,
        },
        "&mut a[b]" => Operation::Index {
            at: b,
            is_written: true,
        },
        "a?" => Operation::Try { given },
        "a.await" => Operation::Await,
        "for a" => Operation::Each,
        _ => match code.split(' ').collect::<Vec<_>>()[..] {
            ["a", "==", "b"] => Operation::Equal(true, b),
            ["a", "!=", "b"] => Operation::Equal(false, b),
            ["a", "<", "b"] => Operation::Order(OrderOp::Less, b),
            ["a", ">=", "b"] => Operation::Order(OrderOp::GreaterEqual, b),
            ["a", sign, "b"] => match (math(sign), sign.strip_suffix('=').and_then(math)) {
                (Some(op), _) => Operation::Math(op, b),
                (_, Some(op)) => Operation::MathAssign(op, b),
                _ => panic!("no operation: {code}"),
            },
            _ => panic!("no operation: {code}"),
        },
    }
}

/// The text in `ran("..")` of a method.
pub(super) fn name_of(graph: &ParsedCodeGraph, method: &Method) -> Option<String> {
    let id = match &method.runs {
        Runs::One(AssocId::Method(id)) => id,
        Runs::One(AssocId::Const(_)) => panic!("a const does not run"),
        Runs::Outside | Runs::Nothing | Runs::Package(_) => return None,
        Runs::Open(_) => return Some("open".to_string()),
        Runs::Code(code) => return Some(format!("{:?}", code.of)),
        Runs::Std(run) => panic!("only code of `std` has steps: {run:?}"),
    };
    let mut methods = graph.impls().iter().flat_map(|node| &node.methods);
    let node = methods.find(|node| node.id == *id).expect("a method");
    let body = node.body.as_deref().expect("a body");
    let rest = body.split_once("ran (\"").or(body.split_once("ran(\""));
    let (_, rest) = rest.unwrap_or_else(|| panic!("no `ran` in {body}"));
    Some(rest.split_once('"').expect("a text").0.to_string())
}

/// Compiles and runs the program `code`.
#[track_caller]
pub(super) fn output_of(code: &str) -> String {
    let dir = tempfile::tempdir().expect("temporary folder");
    let file = dir.path().join("main.rs");
    std::fs::write(&file, code).expect("source");
    let output = Command::new("rustc")
        .args(["--edition=2021", "-o"])
        .args([&dir.path().join("judge"), &file])
        .output()
        .expect("rustc runs");
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}");
    let output = Command::new(dir.path().join("judge"))
        .output()
        .expect("it runs");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Each line of `asked` is `types | code | what runs | type`. The types are those of `a`, `b` and what the code around
/// gives. What runs is a list of names, with `?` if there can be more, and `(name)` for one that ploke lists and that
/// does not run. The type is `_` if ploke must not say it, with `/` and the right one after it.
#[track_caller]
fn check(lib: &str, asked: &[&str]) {
    let rows: Vec<[&str; 4]> = asked
        .iter()
        .map(|line| {
            let parts: Vec<_> = line.split('|').map(str::trim).collect();
            parts.try_into().expect("four parts")
        })
        .collect();
    let types_of = |row: &[&str; 4]| -> [String; 3] {
        let mut types: Vec<_> = row[0].split('~').map(|ty| ty.trim().to_string()).collect();
        types.resize(3, "()".to_string());
        types.try_into().expect("three types")
    };
    let mut own = format!(
        "pub fn ran(_: &'static str) {{}}\npub fn ask() {{}}\npub trait Make: Sized {{ fn make() -> Self; }}\n{lib}"
    );
    for (at, row) in rows.iter().enumerate() {
        let right = row[3].trim_start_matches("_/");
        own += &format!(
            "\npub struct PlokeAsk{at}({}, {right});",
            types_of(row).join(", ")
        );
    }
    let (graph, trees) = parse(&own);
    let impls: Impls<'_> = impls_of_trees(&graph, &trees).expect("impls").remove(0);
    let ask = graph.functions().iter().find(|node| node.name == "ask");
    let site = impls
        .site(CodeOwner::Function(ask.expect("`fn ask`").id))
        .expect("a site");

    let mut wrong = Vec::new();
    let mut judged = format!("#![allow(warnings)]\n{PRELUDE}\n{lib}\n");
    let mut calls = String::new();
    let mut allowed = Vec::new();
    for (at, row) in rows.iter().enumerate() {
        let node = graph.defined_types().iter().find_map(|node| match node {
            TypeDefNode::Struct(node) if node.name == format!("PlokeAsk{at}") => Some(node),
            _ => None,
        });
        let fields = &node.expect("the question").fields;
        let types: Vec<Ty> = fields
            .iter()
            .map(|field| impls.type_at(&site, field.type_id).expect("a type"))
            .collect();
        let Outcome { runs, dropped, ty } = impls
            .operation(&site, &types[0], operation(row[1], &types[1], &types[2]))
            .expect("an answer");
        // No code of `std` is read here.
        assert_eq!(dropped, []);
        let (methods, is_all) = match runs {
            ploke_core::Answer::All(methods) => (methods, true),
            ploke_core::Answer::AtLeast(more) => (more.found, false),
        };
        let mut names: Vec<_> = methods
            .iter()
            .filter_map(|own| name_of(&graph, own))
            .collect();
        names.sort();
        names.dedup();
        let ty = match ty {
            ploke_core::Answer::All(ty) if ty == types[3] => "right".to_string(),
            ploke_core::Answer::All(ty) => format!("{ty:?}"),
            ploke_core::Answer::AtLeast(_) => "_".to_string(),
        };
        let names_in = row[2].trim_end_matches('?').split(',').map(str::trim);
        let mut listed: Vec<_> = names_in.filter(|name| !name.is_empty()).collect();
        let expected_ran: Vec<_> = listed
            .iter()
            .filter(|name| !name.starts_with('('))
            .copied()
            .collect();
        listed
            .iter_mut()
            .for_each(|name| *name = name.trim_matches(['(', ')']));
        listed.sort();
        let (expected, right) = row[3].split_once('/').unwrap_or(("right", row[3]));
        if names != listed || is_all == row[2].contains('?') || ty != expected {
            wrong.push(format!(
                "{}\n    ploke: {} {} | {ty}",
                asked[at],
                names.join(", "),
                if is_all { "" } else { "?" }
            ));
        }
        let [a, b, given] = types_of(row);
        let is_open = !is_all || names.iter().any(|name| name == "open");
        allowed.push((expected_ran.join(", "), is_open));
        let make = format!("let mut a = <{a}>::make(); let b = <{b}>::make(); taken();");
        let make = match b.as_str() {
            "()" => make.replace("let b = <()>::make();", ""),
            _ => make,
        };
        let code = match row[1] {
            "for a" => format!("{make} for x in a {{ let x: {right} = x; break; }}"),
            "a?" => format!(
                "fn inner(a: {a}) -> {given} {{ let x: {right} = a?; loop {{}} }} {make} inner(a);"
            ),
            "a.await" => format!("{make} wait(async move {{ let x: {right} = a.await; }});"),
            code if code.starts_with("&mut ") => format!("{make} let x: &mut {right} = {code};"),
            code if code.starts_with('&') => format!("{make} let x: &{right} = {code};"),
            code => format!("{make} let x: {right} = {code};"),
        };
        judged += &format!("fn ask{at}() {{ {code} println!(\"{at} {{}}\", taken()); }}\n");
        calls += &format!("ask{at}(); ");
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
    judged += &format!("fn main() {{ {calls} }}\n");

    let text = output_of(&judged);
    let mut faults = Vec::new();
    assert_eq!(text.lines().count(), rows.len(), "{text}");
    for (at, line) in text.lines().enumerate() {
        let ran = line.split_once(' ').expect("a number").1;
        let (expected, is_open) = &allowed[at];
        let mut expected: Vec<_> = expected
            .split(", ")
            .filter(|name| *name != "open")
            .collect();
        expected.sort();
        if expected.join(", ") != ran && !*is_open {
            faults.push(format!("{}\n    ran: {ran}", asked[at]));
        }
    }
    assert!(faults.is_empty(), "\n{}", faults.join("\n"));
}

const LAMP: &str = r#"
use std::ops::{Add, AddAssign, Deref, DerefMut, Neg, Not, Shl};
#[derive(Clone, Copy)] pub struct Lamp; pub struct Bulb; pub struct Watt; pub struct Label(String);
impl Lamp { pub fn add(self, _: Lamp) -> u8 { ran("own add"); 0 } }
impl Add for Lamp { type Output = Bulb; fn add(self, _: Lamp) -> Bulb { ran("Lamp+Lamp"); Bulb } }
impl Add<Watt> for Lamp { type Output = Watt; fn add(self, _: Watt) -> Watt { ran("Lamp+Watt"); Watt } }
impl Add<Lamp> for i32 { type Output = Lamp; fn add(self, _: Lamp) -> Lamp { ran("i32+Lamp"); Lamp } }
impl Add<&str> for Bulb { type Output = u8; fn add(self, _: &str) -> u8 { ran("Bulb+str"); 0 } }
impl<'a> Add<&'a Lamp> for &'a Lamp { type Output = Watt; fn add(self, _: &Lamp) -> Watt { ran("&Lamp+&Lamp"); Watt } }
impl Not for Lamp { type Output = Bulb; fn not(self) -> Bulb { ran("!Lamp"); Bulb } }
impl Neg for Lamp { type Output = Watt; fn neg(self) -> Watt { ran("-Lamp"); Watt } }
impl AddAssign<u8> for Lamp { fn add_assign(&mut self, _: u8) { ran("Lamp+=u8") } }
impl Shl<u8> for Lamp { type Output = Lamp; fn shl(self, _: u8) -> Lamp { ran("Lamp<<u8"); self } }
impl Deref for Label { type Target = str; fn deref(&self) -> &str { ran("*Label"); &self.0 } }
impl DerefMut for Label { fn deref_mut(&mut self) -> &mut str { ran("*mut Label"); &mut self.0 } }
impl PartialEq for Lamp { fn eq(&self, _: &Lamp) -> bool { ran("Lamp==Lamp"); true } }
impl PartialEq<u8> for Lamp { fn eq(&self, _: &u8) -> bool { ran("Lamp==u8"); true } }
impl PartialOrd for Lamp { fn partial_cmp(&self, _: &Lamp) -> Option<std::cmp::Ordering> { ran("Lamp<Lamp"); None } }
"#;

#[test]
fn operators() {
    check(
        &format!(
            "{LAMP}{}",
            makes(&[
                "Lamp = Lamp",
                "Bulb = Bulb",
                "Watt = Watt",
                "Label = Label(String::new())"
            ])
        ),
        &[
            "u8 ~ u8 | a + b | | u8",
            "u8 ~ u32 | a << b | | u8",
            "f64 | -a | | f64",
            "bool | !a | | bool",
            "&'static u8 ~ u8 | a + b | | u8",
            "char ~ char | a < b | | bool",
            "String ~ &'static str | a + b | | String",
            "String ~ &'static String | a + b | | String",
            "String ~ &'static Label | a + b | *Label | String",
            "String ~ &'static Label | a += b | *Label | ()",
            "Lamp ~ Lamp | a + b | Lamp+Lamp | Bulb",
            "Lamp ~ Watt | a + b | Lamp+Watt | Watt",
            "&'static Lamp ~ &'static Lamp | a + b | &Lamp+&Lamp | Watt",
            "i32 ~ Lamp | a + b | i32+Lamp | Lamp",
            "Bulb ~ &'static String | a + b | Bulb+str | u8",
            "Bulb ~ &'static Label | a + b | *Label, Bulb+str | u8",
            "Lamp | !a | !Lamp | Bulb",
            "Lamp | -a | -Lamp | Watt",
            "Lamp ~ u8 | a += b | Lamp+=u8 | ()",
            "Lamp ~ u8 | a << b | Lamp<<u8 | Lamp",
            "Lamp ~ Lamp | a == b | Lamp==Lamp | bool",
            "Lamp ~ u8 | a == b | Lamp==u8 | bool",
            "Lamp ~ Lamp | a != b | Lamp==Lamp | bool",
            // The default of `>=` can call all that the traits of this impl promise.
            "Lamp ~ Lamp | a >= b | Lamp<Lamp, (Lamp==Lamp) | bool",
            "&'static Lamp ~ &'static Lamp | a == b | Lamp==Lamp | bool",
            "Option<Lamp> ~ Option<Lamp> | a == b | Lamp==Lamp | bool",
            "(Lamp, u8) ~ (Lamp, u8) | a != b | Lamp==Lamp | bool",
            "Vec<Lamp> ~ Vec<Lamp> | a == b | Lamp==Lamp | bool",
            "Vec<Lamp> ~ [Lamp; 1] | a == b | Lamp==Lamp | bool",
            "Vec<u8> ~ Vec<u8> | a == b | | bool",
        ],
    );
}

fn makes(all: &[&str]) -> String {
    let all = all.iter().map(|one| {
        let (ty, value) = one.split_once(" = ").expect("a value");
        format!("impl Make for {ty} {{ fn make() -> Self {{ {value} }} }}\n")
    });
    all.collect()
}

#[test]
fn steps_and_places() {
    let lib = r#"
use std::ops::{Deref, DerefMut, Index, IndexMut, RangeFull};
use std::collections::HashMap;
pub struct Lamp; pub struct Shelf(Vec<Lamp>); pub struct Room(Shelf); pub struct Bulb;
impl Deref for Shelf { type Target = Vec<Lamp>; fn deref(&self) -> &Vec<Lamp> { ran("*Shelf"); &self.0 } }
impl DerefMut for Shelf { fn deref_mut(&mut self) -> &mut Vec<Lamp> { ran("*mut Shelf"); &mut self.0 } }
impl Index<Bulb> for Room { type Output = Lamp; fn index(&self, _: Bulb) -> &Lamp { ran("Room[Bulb]"); &self.0.0[0] } }
impl IndexMut<Bulb> for Room { fn index_mut(&mut self, _: Bulb) -> &mut Lamp { ran("mut Room[Bulb]"); &mut self.0.0[0] } }
impl Index<Bulb> for Vec<Lamp> { type Output = Bulb; fn index(&self, _: Bulb) -> &Bulb { ran("Vec[Bulb]"); &Bulb } }
"#;
    let makes = makes(&[
        "Lamp = Lamp",
        "Bulb = Bulb",
        "Shelf = Shelf(vec![Lamp])",
        "Room = Room(Shelf(vec![Lamp]))",
    ]);
    check(
        &format!("{lib}{makes}"),
        &[
            "&'static Lamp | &*a | | Lamp",
            "Box<Lamp> | &*a | | Lamp",
            "std::rc::Rc<Lamp> | &*a | | Lamp",
            "Shelf | &*a | *Shelf | Vec<Lamp>",
            "Shelf | &mut *a | *mut Shelf | Vec<Lamp>",
            "Vec<Lamp> ~ usize | &a[b] | | Lamp",
            "[Lamp; 1] ~ usize | &a[b] | | Lamp",
            "[Lamp; 1] ~ RangeFull | &a[b] | | [Lamp]",
            "&'static [Lamp; 1] ~ usize | &a[b] | | Lamp",
            "Shelf ~ usize | &a[b] | *Shelf | Lamp",
            "Shelf ~ usize | &mut a[b] | *mut Shelf | Lamp",
            "Box<Shelf> ~ usize | &a[b] | *Shelf | Lamp",
            "Room ~ Bulb | &a[b] | Room[Bulb] | Lamp",
            "Room ~ Bulb | &mut a[b] | mut Room[Bulb] | Lamp",
            "Vec<Lamp> ~ Bulb | &a[b] | Vec[Bulb] | Bulb",
            "Shelf ~ Bulb | &a[b] | *Shelf, Vec[Bulb] | Bulb",
            // The list of `std` does not have it.
            "HashMap<u8, Lamp> ~ &'static u8 | &a[b] | ? | _/Lamp",
            "&'static HashMap<u8, Lamp> ~ &'static u8 | &a[b] | ? | _/Lamp",
        ],
    );
}

#[test]
fn question_marks_loops_and_futures() {
    let lib = r#"
use std::ops::ControlFlow; use std::task::Poll;
pub struct Lamp(u8); pub struct Shelf; pub struct Row(u8); pub struct Dark; pub struct Broken; pub struct Later; pub struct Soon;
impl From<Dark> for Broken { fn from(_: Dark) -> Broken { ran("Broken from Dark"); Broken } }
impl Iterator for Lamp { type Item = Dark; fn next(&mut self) -> Option<Dark> { ran("Lamp next"); Some(Dark) } }
impl IntoIterator for Shelf { type Item = Dark; type IntoIter = Lamp; fn into_iter(self) -> Lamp { ran("Shelf iter"); Lamp(0) } }
impl<'a> IntoIterator for &'a Shelf { type Item = u8; type IntoIter = Row; fn into_iter(self) -> Row { ran("&Shelf iter"); Row(0) } }
impl Iterator for Row { type Item = u8; fn next(&mut self) -> Option<u8> { ran("Row next"); Some(0) } }
impl std::future::Future for Later { type Output = Dark;
    fn poll(self: std::pin::Pin<&mut Self>, _: &mut std::task::Context<'_>) -> Poll<Dark> { ran("Later poll"); Poll::Ready(Dark) } }
impl std::future::IntoFuture for Soon { type Output = Dark; type IntoFuture = Later; fn into_future(self) -> Later { ran("Soon future"); Later } }
"#;
    let makes = makes(&[
        "Lamp = Lamp(0)",
        "Dark = Dark",
        "Broken = Broken",
        "Shelf = Shelf",
        "Later = Later",
        "Soon = Soon",
    ]);
    check(
        &format!("{lib}{makes}"),
        &[
            "Result<u8, Dark> ~ () ~ Result<(), Broken> | a? | Broken from Dark | u8",
            "Result<u8, Dark> ~ () ~ Result<(), Dark> | a? | | u8",
            "Result<u8, Dark> ~ () ~ Poll<Result<(), Broken>> | a? | Broken from Dark | u8",
            "Poll<Result<u8, Dark>> ~ () ~ Result<(), Broken> | a? | Broken from Dark | std::task::Poll<u8>",
            "ControlFlow<Dark, u8> ~ () ~ ControlFlow<Dark, ()> | a? | | u8",
            "Lamp | for a | Lamp next | Dark",
            "&'static mut Lamp | for a | Lamp next | Dark",
            "Shelf | for a | Lamp next, Shelf iter | Dark",
            "&'static Shelf | for a | &Shelf iter, Row next | u8",
            "Vec<Lamp> | for a | | Lamp",
            "&'static Vec<Lamp> | for a | | &'static Lamp",
            "Box<Lamp> | for a | Lamp next | Dark",
            "Later | a.await | Later poll | Dark",
            "Soon | a.await | Later poll, Soon future | Dark",
            "Box<Later> | a.await | Later poll | Dark",
        ],
    );
}

/// Reads the outcome of `code` in `fn ask(a: A, b: B, given: C)`, which can have bounds.
fn outcome<R>(
    lib: &str,
    code: &str,
    read: impl FnOnce(&ParsedCodeGraph, &Impls<'_>, Outcome) -> R,
) -> R {
    let (graph, trees) = parse(&format!("pub fn ran(_: &'static str) {{}}\n{lib}"));
    let impls: Impls<'_> = impls_of_trees(&graph, &trees).expect("impls").remove(0);
    let ask = graph.functions().iter().find(|node| node.name == "ask");
    let ask = ask.expect("`fn ask`");
    let site = impls.site(CodeOwner::Function(ask.id)).expect("a site");
    let types = ask.parameters.iter();
    let types = types.map(|own| impls.type_at(&site, own.type_id).expect("a type"));
    let mut types: Vec<Ty> = types.collect();
    types.resize(3, Ty::Tuple(Vec::new()));
    let operation = operation(code, &types[1], &types[2]);
    let found = impls
        .operation(&site, &types[0], operation)
        .expect("an answer");
    read(&graph, &impls, found)
}

/// The answer as `runs | type`.
fn answer(lib: &str, code: &str) -> String {
    outcome(lib, code, shown)
}

fn shown(graph: &ParsedCodeGraph, impls: &Impls<'_>, found: Outcome) -> String {
    let Outcome { runs, dropped, ty } = found;
    assert_eq!(dropped, []);
    let causes = |gaps: &[syn_parser::resolve::impls::Doubt]| {
        let gaps = gaps.iter().map(|gap| format!("? {}", impls.reason(gap)));
        gaps.collect::<Vec<_>>()
    };
    let (methods, gaps) = match runs {
        ploke_core::Answer::All(methods) => (methods, Vec::new()),
        ploke_core::Answer::AtLeast(more) => {
            let gaps = causes(more.gaps());
            (more.found, gaps)
        }
    };
    let mut names: Vec<_> = methods
        .iter()
        .filter_map(|own| name_of(graph, own))
        .collect();
    names.sort();
    names.dedup();
    names.extend(gaps);
    let ty = match ty {
        ploke_core::Answer::All(Ty::Assoc(of)) => format!("its {}", of.name),
        ploke_core::Answer::All(Ty::Builtin(name)) => name.to_string(),
        ploke_core::Answer::All(ty) => format!("{ty:?}"),
        ploke_core::Answer::AtLeast(more) => causes(more.gaps()).join(", "),
    };
    format!("{} | {ty}", names.join(", "))
}

/// What only the caller knows is open, and never "nothing runs".
#[test]
fn a_bound_leaves_the_impl_open() {
    let same =
        |lib: &str, code: &str, expected: &str| assert_eq!(answer(lib, code), expected, "{lib}");
    same(
        "pub fn ask<T: std::ops::Add<Output = u8>>(a: T, b: T) {}",
        "a + b",
        "open | u8",
    );
    same(
        "pub fn ask<T: std::ops::Add>(a: T, b: T) {}",
        "a + b",
        "open | its Output",
    );
    same(
        "pub fn ask<T: PartialEq>(a: Option<T>, b: Option<T>) {}",
        "a != b",
        "open | bool",
    );
    same("pub fn ask<T: Ord>(a: T, b: T) {}", "a < b", "open | bool");
    same(
        "pub fn ask<T: Iterator<Item = u8>>(a: T) {}",
        "for a",
        "open | u8",
    );
    same(
        "pub fn ask(a: Box<dyn Iterator<Item = u8>>) {}",
        "for a",
        "open | u8",
    );
    same(
        "pub fn ask<T: std::future::Future<Output = u8>>(a: T) {}",
        "a.await",
        "open | u8",
    );
    same(
        "pub fn ask(a: std::pin::Pin<Box<dyn std::future::Future<Output = u8>>>) {}",
        "a.await",
        "open | u8",
    );
    same(
        "pub fn ask<T: std::ops::Deref<Target = u8>>(a: T) {}",
        "&*a",
        "open | u8",
    );
    same(
        "pub fn ask<T: std::ops::Index<u8, Output = u8>>(a: T, b: u8) {}",
        "&a[b]",
        "open | u8",
    );
    same(
        "pub fn ask<E, F: From<E>>(a: Result<u8, E>, b: (), given: Result<(), F>) {}",
        "a?",
        "open | u8",
    );
    // The function pointer in it says nothing about what it runs, and comparing does not run it.
    same(
        "pub fn ask(a: fn() -> u8, b: fn() -> u8) {}",
        "a == b",
        " | bool",
    );
}

/// Where the source does not say something, the answer has a gap with the cause.
#[test]
fn what_is_not_read_is_a_gap() {
    let has = |lib: &str, code: &str, runs: &str, ty: &str| {
        let answer = answer(lib, code);
        let (own_runs, own_ty) = answer.split_once(" | ").expect("two parts");
        assert!(own_runs.contains(runs), "{lib}\n{answer}");
        assert!(own_ty.contains(ty), "{lib}\n{answer}");
    };
    let lamp = "pub struct Lamp;";
    // The macro can have the impl.
    has(
        &format!("{lamp} http::make!(Lamp); pub fn ask(a: Lamp, b: u8) {{}}"),
        "a + b",
        "? macro call",
        "? macro call",
    );
    has(
        &format!("{lamp} http::make!(Lamp); pub fn ask(a: u8, b: Lamp) {{}}"),
        "a + b",
        "? macro call",
        "? macro call",
    );
    has(
        &format!("{lamp} http::make!(Lamp); pub fn ask(a: Lamp) {{}}"),
        "&*a",
        "? macro call",
        "? macro call",
    );
    has(
        "#[derive(http::Make)] pub struct Lamp; pub fn ask(a: Lamp) {}",
        "for a",
        "? macro call",
        "? macro call",
    );
    let add = "impl std::ops::Add<&str> for Lamp { type Output = u8; fn add(self, _: &str) -> u8 { ran(\"Lamp+str\"); 0 } }";
    // The one impl that is known fits only if the macro has none.
    has(
        &format!("{lamp} {add} http::make!(Lamp); pub fn ask(a: Lamp, b: &'static String) {{}}"),
        "a + b",
        "Lamp+str, ? macro call",
        "? macro call",
    );
    // But a second impl for the same types is not possible.
    has(
        &format!("{lamp} {add} http::make!(Lamp); pub fn ask(a: Lamp, b: &'static str) {{}}"),
        "a + b",
        "Lamp+str",
        "u8",
    );
    // Types of another package.
    has(
        "pub fn ask(a: http::Uri, b: http::Uri) {}",
        "a == b",
        "? type http::Uri",
        "bool",
    );
    has(
        "pub fn ask(a: http::Result<u8>, b: (), given: Result<(), u8>) {}",
        "a?",
        "? type http::Result",
        "? type http::Result",
    );
    has(
        "pub fn ask(a: Result<u8, http::Error>, b: (), given: Result<(), Box<dyn std::error::Error>>) {}",
        "a?",
        "? type http::Error",
        "u8",
    );
    has(
        "pub fn ask(a: Result<u8, u8>, b: (), given: http::Result<()>) {}",
        "a?",
        "? type http::Result",
        "u8",
    );
    has(
        "pub fn ask(a: &'static http::Uri, b: &'static str) {}",
        "a == b",
        "http::Uri",
        "bool",
    );
    // Code that is not read can have an `Index<Lamp>` for a reference, but none for `..`: that goes on to the array.
    let hidden = "fn a() { http::make!(Lamp); }";
    has(
        &format!("{lamp} {hidden} pub fn ask(a: &'static [Lamp; 1], b: std::ops::RangeFull) {{}}"),
        "&a[b]",
        "",
        "Slice(Item(Own",
    );
    has(
        &format!("{lamp} {hidden} pub fn ask(a: &'static [u8; 1], b: Lamp) {{}}"),
        "&a[b]",
        "? an impl can be inside of code",
        "? an impl can be inside of code",
    );
    // The `&String` is made a `&str`, so this impl counts although it is not for a `&String`.
    let room = "impl std::ops::Index<&str> for Lamp { type Output = u8; fn index(&self, _: &str) -> &u8 { ran(\"Lamp[str]\"); &0 } }";
    has(
        &format!("{lamp} {room} {hidden} pub fn ask(a: Lamp, b: &'static String) {{}}"),
        "&a[b]",
        "Lamp[str]",
        "? an impl can be inside of code",
    );
    // Something that the code cannot do.
    has(
        &format!("{lamp} pub fn ask(a: Lamp, b: Lamp) {{}}"),
        "a + b",
        "? nothing fits",
        "? nothing fits",
    );
}

/// Whether rustc takes this library.
pub(super) fn is_accepted(code: &str) -> bool {
    let dir = tempfile::tempdir().expect("temporary folder");
    let file = dir.path().join("lib.rs");
    std::fs::write(&file, code).expect("source");
    let output = Command::new("rustc")
        .args(["--edition=2021", "--crate-type=lib", "--emit=metadata"])
        .args(["--cap-lints=allow", "-o"])
        .args([&dir.path().join("lib.rmeta"), &file])
        .output()
        .expect("rustc runs");
    output.status.success()
}

/// Rule I1 of `design-trait-resolution.md`. Each `hidden` is an impl in code that ploke does not read. If rustc takes the
/// program with it, ploke must leave the answer open. If not, the way goes on to the slice.
#[test]
fn an_index_that_nobody_has_read() {
    let lib = "use std::ops::{Index, RangeTo}; use std::rc::Rc; pub struct Lamp; pub trait Shape {} impl Shape for u8 {}";
    let slice = "&'static [u8]";
    for (hidden, a, b, is_right) in [
        (
            "Index<RangeTo<usize>> for Lamp",
            "Lamp",
            "RangeTo<usize>",
            true,
        ),
        ("Index<Lamp> for &'static [u8]", slice, "Lamp", true),
        // The index is converted to the type that the impl wants.
        (
            "Index<&'static Lamp> for &'static [u8]",
            slice,
            "&'static Rc<Lamp>",
            true,
        ),
        (
            "Index<Box<dyn Shape>> for &'static [u8]",
            slice,
            "Box<u8>",
            true,
        ),
        // rustc stops at this impl, and the index does not fit.
        (
            "Index<Lamp> for &'static [u8]",
            slice,
            "RangeTo<usize>",
            false,
        ),
        (
            "Index<&'static Lamp> for &'static [u8]",
            slice,
            "RangeTo<usize>",
            false,
        ),
        // The package has no right to it.
        (
            "Index<RangeTo<usize>> for &'static [u8]",
            slice,
            "RangeTo<usize>",
            false,
        ),
        (
            "Index<RangeTo<Lamp>> for &'static [u8]",
            slice,
            "RangeTo<Lamp>",
            false,
        ),
    ] {
        let given = "{ type Output = u8; fn index(&self, _: I) -> &u8 { &0 } }";
        let wanted = hidden.split_once("Index<").expect("an index").1;
        let wanted = wanted.rsplit_once("> for").expect("a type").0;
        let given = given.replace("I)", &format!("{wanted})"));
        let ask = format!("pub fn ask(a: {a}, b: {b})");
        let program = format!("{lib} fn hides() {{ impl {hidden} {given} }} {ask} {{ &a[b]; }}");
        assert_eq!(is_accepted(&program), is_right, "{program}");
        let unread = format!("{lib} fn hides() {{ http::make!(Lamp); }} {ask} {{}}");
        let found = answer(&unread, "&a[b]");
        let is_open = found.ends_with("? an impl can be inside of code");
        let is_wrong = is_right && !is_open;
        assert!(!is_wrong, "{hidden}, {b}: {found}");
        if b == "RangeTo<usize>" && !is_right {
            assert_eq!(found, " | Slice(Builtin(\"u8\"))", "{hidden}");
        }
    }
    // Nobody knows the type of the index, so it does not "not fit".
    let ask = "pub fn ask(a: &'static [u8], b: http::Uri) {}";
    let found = answer(
        &format!("{lib} fn hides() {{ http::make!(Lamp); }} {ask}"),
        "&a[b]",
    );
    assert!(
        found.contains("http::Uri") && !found.contains("nothing fits"),
        "{found}"
    );
}

/// An impl that is open can be each of ours, so `Impls::reach` has to list them for what `operation` gives.
#[test]
fn what_is_open_leads_to_our_impls() {
    let own = "
        pub struct Lamp; pub struct Dark;
        impl std::ops::Add for Lamp { type Output = u8; fn add(self, _: Lamp) -> u8 { 1 } }
        impl PartialEq for Lamp { fn eq(&self, _: &Lamp) -> bool { true } }
        impl PartialEq for Dark { fn eq(&self, _: &Dark) -> bool { true } fn ne(&self, _: &Dark) -> bool { true } }
        impl PartialOrd for Lamp { fn partial_cmp(&self, _: &Lamp) -> Option<std::cmp::Ordering> { None } }
        impl Iterator for Lamp { type Item = u8; fn next(&mut self) -> Option<u8> { None } }
        impl std::ops::Deref for Lamp { type Target = u8; fn deref(&self) -> &u8 { &1 } }
        impl std::future::Future for Lamp { type Output = u8; fn poll(self: std::pin::Pin<&mut Self>, _: &mut std::task::Context<'_>) -> std::task::Poll<u8> { std::task::Poll::Ready(1) } }
        impl From<Lamp> for Dark { fn from(_: Lamp) -> Dark { Dark } }
    ";
    let same = |ask: &str, code: &str, expected: &[&str]| {
        let lib = format!("{own}pub fn ask{ask} {{}}");
        let found = outcome(&lib, code, |graph, impls, found| {
            let methods = match found.runs {
                ploke_core::Answer::All(methods) => methods,
                ploke_core::Answer::AtLeast(more) => more.found,
            };
            let reached = methods.iter().flat_map(|method| match impls.reach(method) {
                ploke_core::Answer::All(own) => own,
                ploke_core::Answer::AtLeast(more) => more.found,
            });
            let reached: Vec<_> = reached.collect();
            let methods = graph.impls().iter().flat_map(|node| &node.methods);
            let methods = methods.filter(|own| reached.contains(&AssocId::Method(own.id)));
            let mut names: Vec<_> = methods.map(|own| own.name.clone()).collect();
            names.sort();
            names
        });
        assert_eq!(found, expected, "{ask} {code}");
    };
    same("<T: std::ops::Add>(a: T, b: T)", "a + b", &["add"]);
    // The operator runs `eq` alone, and the code of `Option` can also ask for `ne`.
    same("<T: PartialEq>(a: T, b: T)", "a == b", &["eq", "eq"]);
    same(
        "<T: PartialEq>(a: Option<T>, b: Option<T>)",
        "a == b",
        &["eq", "eq", "ne"],
    );
    // `Lamp` has no `lt`. The default can run what the trait and those above it have.
    same(
        "<T: PartialOrd>(a: T, b: T)",
        "a < b",
        &["eq", "eq", "ne", "partial_cmp"],
    );
    same("<T: Iterator>(a: T)", "for a", &["next"]);
    same("(a: Box<dyn Iterator<Item = u8>>)", "for a", &["next"]);
    same("<T: std::ops::Deref>(a: T)", "&*a", &["deref"]);
    same("<T: std::future::Future>(a: T)", "a.await", &["poll"]);
    same(
        "<E, F: From<E>>(a: Result<u8, E>, b: (), given: Result<(), F>)",
        "a?",
        &["from"],
    );
}
