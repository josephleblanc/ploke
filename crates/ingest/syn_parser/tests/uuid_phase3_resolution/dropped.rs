//! Which values code can drop, by `BodyReport::values`. rustc judges: each value has a type of its own that says when it is
//! dropped, and each one that says so has to be in the list.

use ploke_core::Answer;
use syn_parser::{
    GraphAccess,
    parser::code::{Code, ExprId},
    resolve::type_resolution_v2::bodies::{CodeValue, resolve_types_and_bodies},
};

use super::{body_names::parse_in, operations::output_of};

/// `new::<A>()` makes an `A`. `Many` gives `A`s, and turns into an iterator that is another type.
const LIB: &str = r#"
pub trait New { fn new() -> Self; }
pub fn new<T: New>() -> T { T::new() }
pub fn ran(name: &'static str) { println!("{name}"); }
macro_rules! types { ($($name:ident)*) => { $(
    #[derive(PartialEq)] pub struct $name;
    impl Drop for $name { fn drop(&mut self) { ran(stringify!($name)) } }
    impl New for $name { fn new() -> Self { $name } }
)* } }
types! { A B C D Iter Future Output }
pub struct Pair { pub a: A, pub b: B }
impl New for Pair { fn new() -> Self { Pair { a: A, b: B } } }
impl<T: New> New for Vec<T> { fn new() -> Self { vec![T::new()] } }
impl<T: New> New for &mut T { fn new() -> Self { Box::leak(Box::new(T::new())) } }
pub struct Many;
impl New for Many { fn new() -> Self { Many } }
impl IntoIterator for Many { type Item = C; type IntoIter = Steps; fn into_iter(self) -> Steps { Steps(Iter, 0) } }
pub struct Steps(Iter, u8);
impl Iterator for Steps { type Item = C; fn next(&mut self) -> Option<C> { self.1 += 1; (self.1 < 3).then_some(C) } }
pub struct Later;
impl New for Later { fn new() -> Self { Later } }
impl std::future::IntoFuture for Later { type Output = Output; type IntoFuture = Ready; fn into_future(self) -> Ready { Ready(Future) } }
pub struct Ready(Future);
impl std::future::Future for Ready { type Output = Output; fn poll(self: std::pin::Pin<&mut Self>, _: &mut std::task::Context<'_>) -> std::task::Poll<Output> { std::task::Poll::Ready(Output) } }
pub const GUARD: D = D;
pub static KEPT: Kept = Kept(None);
pub struct Kept(pub Option<D>);
pub fn wait<F: std::future::Future>(f: F) -> F::Output {
    match std::pin::pin!(f).poll(&mut std::task::Context::from_waker(std::task::Waker::noop())) { std::task::Poll::Ready(x) => x, _ => panic!() }
}
macro_rules! same { ($item:item) => { $item } }
pub fn take<T>(_: T) {}
pub fn see<T>(_: &T) {}
"#;

/// The types that say so when this value of a test is dropped.
fn dropped_by(value: &str) -> Vec<&str> {
    match value {
        "GUARD" => vec!["D"],
        "inner(A)" | "_: parameter" | "b: parameter" => vec!["B"],
        "a: parameter" | "c()" => vec!["A"],
        "new::<Later>().await" => vec!["Output"],
        "own!()" => vec!["D"],
        _ if value.starts_with("Pair {") || value == "new::<Pair>()" => vec!["A", "B"],
        _ => {
            let name = value.strip_prefix("new::<").unwrap_or(value);
            name.split(|letter: char| !letter.is_alphanumeric())
                .take(1)
                .collect()
        }
    }
}

/// Each line of `asked` is `a function = what it keeps | what it gives`. A type at the start of an entry says which `Drop`
/// that is: `C: element`.
#[track_caller]
fn check(asked: &[&str]) {
    let rows: Vec<(&str, &str)> = asked
        .iter()
        .map(|line| line.rsplit_once(" => ").expect("code and values"))
        .collect();
    let mut own = LIB.to_string();
    for (at, (code, _)) in rows.iter().enumerate() {
        own += &code
            .replacen("fn ask", &format!("\npub fn ask{at}"), 1)
            .replacen("async \npub fn", "\npub async fn", 1);
    }
    let output = parse_in("2021", &own);
    let graph = output.merged_graph.as_ref().expect("a graph");
    let bodies = resolve_types_and_bodies(graph, &output.module_trees);
    let bodies = bodies.expect("bodies").1.bodies;

    let mut wrong = Vec::new();
    let mut lists = Vec::new();
    for (at, (_, expected)) in rows.iter().enumerate() {
        let name = format!("ask{at}");
        let node = graph.functions().iter().find(|node| node.name == name);
        let node = node.expect("the function");
        let report = bodies.iter().find(|report| report.owner == node.id.into());
        let report = report.expect("its code");
        let start = node.span.written().expect("it is written").start;
        let text = |place: syn_parser::parser::bodies::BodyPlace| {
            own[start + place.start as usize..start + place.end as usize].to_string()
        };
        let code: &Code = report.code;
        let expr = |id: ExprId| text(code.whole(id));
        let values = report.values();
        let kept = values.kept.iter().map(|value| match *value {
            CodeValue::Expr(id) => expr(id),
            CodeValue::Param(id) => format!("{}: parameter", text(code.place_of(id))),
            CodeValue::Iterator(_) => "Iter: iterator".to_string(),
            CodeValue::Element(_) => "C: element".to_string(),
            CodeValue::Future(_) => "Future: future".to_string(),
        });
        // Types and functions hold nothing.
        let kept: Vec<_> = kept
            .filter(|text| {
                !["new::<", "take", "see", "wait", "Some"]
                    .iter()
                    .any(|name| {
                        text.strip_prefix(name)
                            .is_some_and(|rest| rest.is_empty() || rest.ends_with('>'))
                    })
            })
            .collect();
        let given: Vec<_> = values.given.iter().map(|id| expr(*id)).collect();
        let found = format!("{} | {}", kept.join("; "), given.join("; "));
        if found.trim_end_matches([' ', '|']) != *expected {
            wrong.push(format!("{}\n    ploke: {found}", asked[at]));
        }
        lists.push((kept, given));
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));

    let mut judged = format!("#![allow(warnings)]\n{own}\nfn main() {{\n");
    for (at, (code, _)) in rows.iter().enumerate() {
        let (_, params) = code.split_once("ask(").expect("a function");
        let count = params
            .split_once(") ")
            .expect("parameters")
            .0
            .matches(':')
            .count();
        let args = vec!["new()"; count].join(", ");
        let call = format!("ask{at}({args})");
        let call = if code.starts_with("async") {
            format!("wait({call})")
        } else {
            call
        };
        judged += &format!("println!(\"# {at}\"); std::mem::forget({call});\n");
    }
    judged += "}\n";
    let text = output_of(&judged);
    let mut faults = Vec::new();
    let mut ran_of = text.split("# ").skip(1);
    for (at, (kept, _)) in lists.iter().enumerate() {
        let ran = ran_of.next().expect("each function ran");
        for ran in ran.lines().skip(1).filter(|ran| !ran.is_empty()) {
            let is_listed = kept.iter().any(|value| dropped_by(value).contains(&ran));
            if !is_listed {
                faults.push(format!("{}\n    dropped: {ran}", asked[at]));
            }
        }
    }
    assert!(faults.is_empty(), "\n{}", faults.join("\n"));
}

#[test]
fn values_of_code() {
    check(&[
        "fn ask() { new::<A>(); } => new::<A>()",
        "fn ask() { let _ = new::<A>(); } => new::<A>()",
        "fn ask() { let _ = GUARD; } => GUARD",
        "fn ask() { see(&GUARD); } => GUARD; see(&GUARD)",
        "fn ask() { see(&KEPT); see(&KEPT.0); } => see(&KEPT); see(&KEPT.0)",
        "fn ask(a: A) {} => a: parameter",
        // A parameter without a name.
        "fn ask(a: A, _: B) {} => a: parameter; _: parameter",
        "fn ask() -> A { new::<A>() } =>  | new::<A>()",
        "fn ask() -> A { let a = new::<A>(); a } => new::<A>()",
        "fn ask() -> A { if true { return new::<A>(); } A } =>  | new::<A>(); A",
        "fn ask() -> A { match 1 { 1 => new::<A>(), _ => { new::<B>(); A } } } => new::<B>() | new::<A>(); A",
        "fn ask() -> u8 { (new::<A>(), 1).1 } => new::<A>(); (new::<A>(), 1)",
        "fn ask() { take(new::<A>()); } => new::<A>(); take(new::<A>())",
        "fn ask() { let c = || new::<A>(); c(); } => || new::<A>(); c() | new::<A>()",
        "fn ask() { let c = |b: B| {}; c(new::<B>()); } => b: parameter; |b: B| {}; new::<B>(); c(new::<B>())",
        "fn ask() { [new::<A>(), A]; } => new::<A>(); A; [new::<A>(), A]",
        "fn ask() { let x = loop { break new::<A>(); }; } => new::<A>(); { break new::<A>(); }; loop { break new::<A>(); }",
    ]);
}

/// From the review of the design: what a body drops without a local name for it.
#[test]
fn old_values_and_rests() {
    check(&[
        // The old value has the type of the new one.
        "fn ask(a: &mut A) { *a = new::<A>(); } => a: parameter; new::<A>()",
        "fn ask(a: &mut Vec<A>) { a[0] = new::<A>(); } => a: parameter; new::<A>()",
        "fn ask(p: &mut Pair) { p.a = new::<A>(); } => p: parameter; new::<A>()",
        "fn ask() { let x; if true { x = new::<A>(); } } => new::<A>()",
        "fn ask() -> Pair { Pair { a: A, ..new::<Pair>() } } => A; new::<Pair>() | Pair { a: A, ..new::<Pair>() }",
        "fn ask() -> A { new::<Pair>().a } => new::<Pair>()",
        "fn ask() { let Pair { a, .. } = new::<Pair>(); std::mem::forget(a); } => new::<Pair>(); std::mem::forget(a)",
    ]);
}

/// Their types are in no expression.
#[test]
fn values_that_nobody_wrote() {
    check(&[
        "fn ask() { for _ in new::<Many>() {} } => new::<Many>(); Iter: iterator; C: element; {}",
        "async fn ask() { new::<Later>().await; } => new::<Later>(); Future: future; new::<Later>().await",
    ]);
}

#[test]
fn items_in_code() {
    check(&[
        "fn ask() { fn inner(a: A) -> B { std::mem::forget(a); B } inner(A); } => A; inner(A)",
        // No node has this one.
        "fn ask() { same! { fn inner(a: A) -> B { new::<C>(); B } } inner(A); } => a: parameter; new::<C>(); A; inner(A) | B",
    ]);
}

/// What the closure in `fn ask` takes: `a` if it can be moved into it, and `&a` if not.
fn captured(code: &str) -> String {
    let output = parse_in("2021", code);
    let graph = output.merged_graph.as_ref().expect("a graph");
    let bodies = resolve_types_and_bodies(graph, &output.module_trees);
    let bodies = bodies.expect("bodies").1.bodies;
    let values = bodies[0].values();
    let all = values.captures.iter().map(|(_, taken)| {
        let (taken, end) = match taken {
            Answer::All(taken) => (taken, ""),
            Answer::AtLeast(more) => (&more.found, " ?"),
        };
        let names = taken.iter().map(|own| {
            let name = bodies[0].code.text(bodies[0].code[own.local].name);
            format!("{}{name}", if own.is_moved { "" } else { "&" })
        });
        format!("{}{end}", names.collect::<Vec<_>>().join(", "))
    });
    all.collect::<Vec<_>>().join(" | ")
}

#[test]
fn what_a_closure_takes() {
    for (code, expected) in [
        ("fn ask(a: String, b: u8) { let _ = || drop(a); }", "a"),
        ("fn ask(a: String) { let _ = || see(&a); }", "&a"),
        ("fn ask(a: (String, u8)) { let _ = || see(&a.0); }", "&a"),
        ("fn ask(a: String) { let _ = move || see(&a); }", "a"),
        ("fn ask(a: String) { let _ = || { see(&a); a }; }", "a"),
        // The receiver can be moved, which only the method says.
        ("fn ask(a: String) { let _ = || a.into_bytes(); }", "a"),
        ("fn ask(a: String) { let _ = |b: String| drop(b); }", ""),
        ("fn ask() { let _ = || KEPT; } const KEPT: u8 = 1;", ""),
        ("fn ask(self_: u8) { let f = async { self_ }; }", "self_"),
        // The inner one takes it from the outer one.
        (
            "fn ask(a: String) { let _ = move || { let _ = || see(&a); }; }",
            "&a | a",
        ),
        ("fn ask(a: String) { let _ = || { made!(a) }; }", " ?"),
        // The macro means the `a` before it.
        (
            "fn ask(a: String) { macro_rules! own { () => { drop(a) } } let _ = || { own!() }; }",
            "a",
        ),
        // It is another `a` in the closure. The scopes are not looked at, so this says too much.
        (
            "fn ask(a: String) { let _ = || { let a = 1; drop(a) }; }",
            "a",
        ),
    ] {
        assert_eq!(
            captured(&format!("{code}\nfn see<T>(_: &T) {{}}")),
            expected,
            "{code}"
        );
    }
}

#[test]
fn the_name_of_a_called_function_is_no_value() {
    // All that the macro makes has the place of its call, also `GUARD`.
    check(&["fn ask() { macro_rules! own { () => { take(GUARD) } } own!(); } => own!(); own!()"]);
}
