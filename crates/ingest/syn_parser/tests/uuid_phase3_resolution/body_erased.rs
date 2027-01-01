//! Where code forgets a type: `Lamp` becomes `dyn Shape`, a function or closure becomes a `fn()`. rustc says how many of
//! these there are.

use std::{collections::HashMap, process::Command};

use ploke_core::Answer;
use syn_parser::GraphAccess;
use syn_parser::parser::bodies::BodyOwnerId;
use syn_parser::parser::nodes::{AnyNodeId, GraphNode};
use syn_parser::resolve::impls::{AssocId, CodeOwner, Declared, Method, Runs, Ty, impls_of_trees};

use super::body_names::{parse_in, reports, starts_of};
use super::body_types::short;

const ITEMS: &str = "\
#![allow(warnings)]
use std::{cell::RefCell, pin::Pin, rc::Rc, sync::Arc};
pub struct Lamp; pub struct Bell;
pub trait Shape { fn area(&self) -> u8 { 1 } }
pub trait Round: Shape {}
impl Shape for Lamp {} impl Shape for Bell {} impl Round for Lamp {}
impl<T: Shape> Shape for Cup<T> {}
pub struct Cup<T: ?Sized>(pub T);
impl<T> std::ops::Deref for Cup<T> { type Target = T; fn deref(&self) -> &T { &self.0 } }
pub struct Hook { pub run: fn(u8) -> u8 }
pub fn go(x: u8) -> u8 { x } pub fn stop(x: u8) -> u8 { x }
pub fn show(x: &dyn Shape) {} pub fn keep(x: Box<dyn Shape>) {} pub fn apply(by: fn(u8) -> u8) {}
pub fn take<T>(x: T) {} pub fn turn<T, U, F: Fn(T) -> U>(x: T, by: F) -> U { by(x) }
pub struct List<T>(T);
pub fn listed<T>(x: &Vec<T>) -> List<T> { loop {} } pub fn empty<T>() -> List<T> { loop {} }
pub fn put<T>(x: &mut List<T>, y: T) {} pub fn alike<T>(x: List<T>, y: (T,)) {} pub fn is_in<T>(x: &T, y: (T,)) {}
";

/// Each line of `body` says behind a `//` which types it forgets, and what is left of them: `Lamp => dyn Shape`.
#[track_caller]
fn check(head: &str, body: &str) {
    check_beside("", head, body);
}

/// The same with items that only rustc sees, such as a `mod other` that is a package for ploke, which nobody has read.
#[track_caller]
fn check_beside(unread: &str, head: &str, body: &str) {
    let code: Vec<_> = body
        .lines()
        .map(|line| line.split(" // ").next().unwrap_or(""))
        .collect();
    let text = format!("{ITEMS}{head} {{\n{}\n}}\n", code.join("\n"));
    let output = parse_in("2021", &text);
    let graph = output.merged_graph.as_ref().expect("a graph");
    let impls = impls_of_trees(graph, &output.module_trees).expect("impls");
    let starts = starts_of(&output);
    let line_of = |at: usize| text[..at].matches('\n').count();
    let first = ITEMS.lines().count() + 1;
    let all = reports(&output);
    let mut functions = graph.functions().iter();
    let own = functions.find(|node| node.name() == "asked");
    let own = own.expect("`fn asked`").id.into();
    let report = all.iter().find(|report| report.owner == own);
    let report = report.expect("the code of `asked`");
    let start = starts[&AnyNodeId::from(report.owner)];
    let (mut found, mut objects, mut pointers) = (vec![Vec::new(); code.len()], 0, 0);
    for (place, types) in report.types.erased() {
        let at = line_of(start + place.start as usize) - first;
        found[at].push(match types {
            Ok(own) => {
                let to = short(&impls[0].text(&own.to));
                match to.starts_with("dyn ") {
                    true => objects += 1,
                    false => pointers += 1,
                }
                let from = match own.from {
                    Ty::Param(_) => "T".to_string(),
                    from => short(&impls[0].text(&from)),
                };
                format!("{from} => {to}")
            }
            Err(gap) => format!("? {}", gap.label()),
        });
    }
    let found = code
        .iter()
        .zip(&found)
        .map(|(code, types)| match &types[..] {
            [] => code.to_string(),
            types => format!("{code} // {}", types.join(", ")),
        });
    let found: Vec<_> = found.collect();
    assert_eq!(found.join("\n"), body);
    assert_eq!(
        (objects, pointers),
        casts_of_rustc(&(text + unread)),
        "rustc has others"
    );
}

/// How often `asked` and the closures in it make a `dyn` and a pointer to a function, by the MIR.
fn casts_of_rustc(text: &str) -> (usize, usize) {
    let dir = tempfile::tempdir().expect("temporary folder");
    let (file, mir) = (dir.path().join("lib.rs"), dir.path().join("lib.mir"));
    std::fs::write(&file, text).expect("source");
    let output = Command::new("rustc")
        .args(["--edition=2021", "--crate-type=lib"])
        .arg(format!("--emit=mir={}", mir.display()))
        .arg(&file)
        .output()
        .expect("rustc runs");
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}");
    let mir = std::fs::read_to_string(&mir).expect("the MIR");
    let mut count = (0, 0);
    let mut is_asked = false;
    for line in mir.lines() {
        if line.starts_with("fn ") {
            is_asked = line.starts_with("fn asked");
        }
        let Some((cast, kind)) = line.split_once("(PointerCoercion(") else {
            continue;
        };
        if !is_asked {
            continue;
        }
        let (_, to) = cast.split_once(" as ").expect("a cast");
        match kind.starts_with("Unsize,") {
            true if to.contains("dyn ") => count.0 += 1,
            true => {}
            false => count.1 += 1,
        }
    }
    count
}

#[test]
fn a_value_becomes_an_object() {
    let body = "\
show(&lamp); // Lamp => dyn Shape
keep(lamps); // Lamp => dyn Shape
let x: Rc<dyn Shape> = bells; // Bell => dyn Shape
let x: &RefCell<dyn Shape> = cell; // Lamp => dyn Shape
let x: Rc<RefCell<dyn Shape>> = cells; // Lamp => dyn Shape
let x: &Cup<dyn Shape> = &Cup(Lamp); // Lamp => dyn Shape
let x: Pin<Box<dyn Shape>> = pinned; // Lamp => dyn Shape
let x: &dyn Shape = &Cup(Lamp); // Cup<Lamp> => dyn Shape
let x = &lamp as &dyn Shape; // Lamp => dyn Shape
let x = &raw const lamp as *const dyn Shape; // Lamp => dyn Shape
let x: &dyn Shape = turn(&lamp, |one: &Lamp| one as _); // Lamp => dyn Shape
let x: Option<fn(u8) -> u8> = Some(go as _); // {fn(u8) -> u8} => fn(u8) -> u8
let x: [&dyn Shape; 2] = [&Lamp, &Bell]; // Lamp => dyn Shape, Bell => dyn Shape
let x: (&dyn Shape, u8) = (&Lamp, 1); // Lamp => dyn Shape
let x = Hook { run: go }; // {fn(u8) -> u8} => fn(u8) -> u8
let x: &[u8] = &[1, 2];
let x: &Lamp = &lamp;
let y: &dyn Shape; y = &lamp; // Lamp => dyn Shape
let z: &dyn Shape; (z, _) = (&lamp, 1); // Lamp => dyn Shape
let x: &dyn std::fmt::Debug = b\"ab\"; // [u8; 2] => dyn Debug
take(&lamp);";
    let head = "pub fn asked(lamp: Lamp, lamps: Box<Lamp>, bells: Rc<Bell>, cell: &RefCell<Lamp>, \
         cells: Rc<RefCell<Lamp>>, pinned: Pin<Box<Lamp>>)";
    check(head, body);
}

#[test]
fn a_function_becomes_a_pointer() {
    let body = "\
apply(go); // {fn(u8) -> u8} => fn(u8) -> u8
let x = go as fn(u8) -> u8; // {fn(u8) -> u8} => fn(u8) -> u8
let x: unsafe fn(u8) -> u8 = x; // fn(u8) -> u8 => unsafe fn(u8) -> u8
let x = go;
take(go);";
    check("pub fn asked(n: u8)", body);
}

/// It is left without its name already, and something else is left of it now.
#[test]
fn an_object_becomes_another_one() {
    let body = "\
let x: Box<dyn Shape> = sent; // dyn Shape + Send => dyn Shape
let x: &dyn Shape = round; // dyn Round => dyn Shape
let x: &dyn Fn(u8) -> u8 = &by; // fn(u8) -> u8 => dyn Fn<(u8,)>
let x: &(dyn Shape + Send) = last;";
    let head = "pub fn asked(sent: Box<dyn Shape + Send>, round: &dyn Round, by: fn(u8) -> u8, \
         last: &(dyn Shape + Send))";
    check(head, body);
}

/// Nobody writes the type there: two different functions in the arms have only the pointer in common.
#[test]
fn arms_become_what_they_have_in_common() {
    let body = "\
let x = match n { 0 => go, _ => stop }; // {fn(u8) -> u8} => fn(u8) -> u8, {fn(u8) -> u8} => fn(u8) -> u8
let x = [go, stop, go]; // {fn(u8) -> u8} => fn(u8) -> u8, {fn(u8) -> u8} => fn(u8) -> u8, {fn(u8) -> u8} => fn(u8) -> u8
let x = match n { 0 => go, _ => go };
let x: &dyn Shape = match n { 0 => &Lamp, _ => &Bell }; // Lamp => dyn Shape, Bell => dyn Shape
let x = if n == 0 { &lamp as &dyn Shape } else { &Bell }; // Lamp => dyn Shape, Bell => dyn Shape";
    check("pub fn asked(n: u8, lamp: Lamp)", body);
}

/// Only later code says what it becomes, or what one of the others is.
#[test]
fn what_a_value_becomes_can_be_known_later() {
    let other = "pub mod other { use super::*; pub fn hook() -> fn(u8) -> u8 { loop {} } \
        pub fn shape() -> &'static dyn Shape { loop {} } pub fn lamp() -> &'static Lamp { loop {} } }";
    let body = "\
let mut a = List(other::shape());
put(&mut a, lamp); // Lamp => dyn Shape
put(&mut a, if n == 0 { lamp } else { &Bell }); // Lamp => dyn Shape, Bell => dyn Shape
alike(a, shapes);
let mut a = List(other::hook());
put(&mut a, go); // {fn(u8) -> u8} => fn(u8) -> u8
put(&mut a, |x| x); // {closure(u8) -> u8} => fn(u8) -> u8
alike(a, hooks);
let a = other::shape();
let b = match n { 0 => a, 1 => lamp, _ => &Bell }; // Lamp => dyn Shape, Bell => dyn Shape
let b = if n == 0 { lamp } else { a }; // Lamp => dyn Shape
is_in(&a, shapes);
let mut a = List(other::lamp()); put(&mut a, lamp); alike(a, lamps);
let mut a = List(other::lamp());
put(&mut a, lamp); // ? not found";
    let head = "pub fn asked(n: u8, lamp: &'static Lamp, lamps: (&'static Lamp,), shapes: (&'static dyn Shape,), hooks: (fn(u8) -> u8,))";
    check_beside(other, head, body);
}

/// Both can be the same type, and nobody can say it later. So nobody knows whether one of them is converted.
#[test]
fn values_that_can_be_of_one_type_can_be_converted() {
    let other = "pub mod other { pub struct Name; pub type Also = Name; }";
    let body = "let a = if n == 0 { x } else { y }; // ? doubt about a type, ? doubt about a type";
    check_beside(
        other,
        "pub fn asked(n: u8, x: &other::Name, y: &other::Also)",
        body,
    );
}

#[test]
fn closures_become_pointers_and_objects() {
    let body = "\
apply(|x| x + 1); // {closure(u8) -> u8} => fn(u8) -> u8
let x: &dyn Fn(u8) -> u8 = &|x| x + n; // {closure(u8) -> u8} => dyn Fn<(u8,)>
let by = |x: u8| x; apply(by); // {closure(u8) -> u8} => fn(u8) -> u8
let x = match n { 0 => |x: u8| x, _ => |x: u8| x + 1 }; // {closure(u8) -> u8} => fn(u8) -> u8, {closure(u8) -> u8} => fn(u8) -> u8
let all = || show(&Lamp); // Lamp => dyn Shape
let all = || -> &'static dyn Shape { return &Lamp; }; // Lamp => dyn Shape";
    check("pub fn asked(n: u8)", body);
}

/// What a parameter stands for, the caller says.
#[test]
fn a_parameter_becomes_an_object() {
    let body = "\
show(x); // T => dyn Shape
let y: Box<dyn Shape + 'a> = boxed; // T => dyn Shape";
    check(
        "pub fn asked<'a, T: Shape + 'a>(x: &T, boxed: Box<T>)",
        body,
    );
}

const WITH_TABLES: &str = "\
#![allow(warnings)]
use std::fmt::{Debug, Display, Error, Formatter};
struct Lamp; struct Bell; struct Cup<T>(T);
trait Base { fn base(&self) -> u8 { 2 } fn other(&self) {} }
trait Shape: Base {
    fn area(&self) -> u8 { 1 } fn edge(&self) -> u8; fn new() -> Self where Self: Sized;
    fn big(&self) where Self: Sized {} fn held(&self) where Self: Clone {} fn sent(&self) where Self: Send {}
}
struct Wire(*const u8);
impl Base for Wire {} impl Shape for Wire { fn edge(&self) -> u8 { 4 } fn new() -> Self { loop {} } }
trait Put<T> { fn put(&self, x: T) {} }
impl Base for Lamp { fn base(&self) -> u8 { 3 } }
impl Shape for Lamp { fn edge(&self) -> u8 { 4 } fn new() -> Self { Lamp } }
impl Drop for Lamp { fn drop(&mut self) {} }
impl Base for Bell {}
impl Shape for Bell { fn edge(&self) -> u8 { 4 } fn new() -> Self { Bell } fn big(&self) {} fn area(&self) -> u8 { 5 } }
impl Debug for Bell { fn fmt(&self, f: &mut Formatter) -> Result<(), Error> { Ok(()) } }
impl Display for Bell { fn fmt(&self, f: &mut Formatter) -> Result<(), Error> { Ok(()) } }
impl std::error::Error for Bell { fn source(&self) -> Option<&(dyn std::error::Error + 'static)> { None } }
impl Iterator for Bell { type Item = u8; fn next(&mut self) -> Option<u8> { None } fn size_hint(&self) -> (usize, Option<usize>) { (0, None) } }
impl Put<u8> for Bell { fn put(&self, x: u8) {} } impl Put<u16> for Bell {}
impl<T: Base> Base for Cup<T> { fn other(&self) {} }
fn lamps() -> Box<Lamp> { loop {} } fn cups() -> Box<Cup<Lamp>> { loop {} } fn objects() -> Box<dyn Shape> { loop {} }
fn go() {}
";

/// What stands in the tables of each `dyn` that `body` makes. `of the trait` says that the impl does not have the method.
fn in_tables(head: &str, body: &str) -> Vec<String> {
    let text = format!("{WITH_TABLES}{head} {{ {body} }}\n");
    let output = parse_in("2021", &text);
    let graph = output.merged_graph.as_ref().expect("a graph");
    let impls = impls_of_trees(graph, &output.module_trees).expect("impls");
    let impls = &impls[0];
    let of_impls = graph.impls().iter().flat_map(|node| &node.methods);
    let of_traits = graph.traits().iter().flat_map(|node| &node.methods);
    let of_impls = of_impls.map(|node| (AssocId::Method(node.id), node.name.clone()));
    let of_traits = of_traits.map(|node| {
        let text = format!("{} of the trait", node.name);
        (AssocId::Method(node.id), text)
    });
    let names: HashMap<_, _> = of_impls.chain(of_traits).collect();
    let name_of = |method: &Method| match &method.runs {
        Runs::One(id) => names[id].clone(),
        Runs::Open(_) => match &method.declared {
            Declared::Here(id) => format!("any {}", names[id]),
            other => format!("any {other:?}"),
        },
        Runs::Outside | Runs::Nothing | Runs::Package(_) => {
            format!("outside {:?}", method.declared)
        }
        Runs::Code(code) => format!("{code:?}"),
        Runs::Std(run) => panic!("only code of `std` has steps: {run:?}"),
    };
    let mut functions = graph.functions().iter();
    let own = functions.find(|node| node.name() == "asked");
    let own = own.expect("`fn asked`").id;
    let site = impls.site(CodeOwner::Function(own)).expect("a site");
    let all = reports(&output);
    let mut all = all.iter();
    let report = all.find(|report| report.owner == BodyOwnerId::from(own));
    let mut found = Vec::new();
    for (_, erased) in report.expect("the code of `asked`").types.erased() {
        let erased = erased.expect("both types are known");
        let methods = impls.in_table(&site, &erased).expect("no fault");
        let (methods, gaps) = match methods {
            Answer::All(methods) => (methods, Vec::new()),
            Answer::AtLeast(some) => (some.found.clone(), some.gaps().to_vec()),
        };
        found.extend(methods.iter().map(name_of));
        found.extend(gaps.iter().map(|gap| format!("? {}", impls.reason(gap))));
    }
    found.sort();
    found
}

/// The methods with code of ours that rustc compiles for a program that only makes these values. What a trait of `std` does by
/// itself, as `description` of `Error`, is not among them: ploke has it where somebody calls it.
fn compiled(body: &str) -> Vec<String> {
    let dir = tempfile::tempdir().expect("temporary folder");
    let file = dir.path().join("main.rs");
    let text = format!("{WITH_TABLES}fn main() {{ {body} }}\n");
    std::fs::write(&file, text).expect("source");
    let output = Command::new("rustc")
        .env("RUSTC_BOOTSTRAP", "1")
        .args(["--edition=2021", "-Zprint-mono-items=yes", "-o"])
        .arg(dir.path().join("main"))
        .arg(&file)
        .output()
        .expect("rustc runs");
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}");
    let text = String::from_utf8(output.stdout).expect("text");
    let found = text.lines().filter_map(|line| {
        let item = line.strip_prefix("MONO_ITEM fn <")?;
        let is_ours = ["Lamp as ", "Bell as ", "Wire as ", "Cup<"];
        let is_ours = is_ours.iter().any(|name| item.starts_with(name));
        let (path, _) = item.split_once(" @@ ")?;
        let (_, name) = path.rsplit_once(">::")?;
        let is_ours = is_ours && WITH_TABLES.contains(&format!("fn {name}("));
        is_ours.then(|| name.to_string())
    });
    let mut found: Vec<_> = found.collect();
    found.sort();
    found
}

#[test]
fn an_object_has_the_methods_of_its_table() {
    let all = [
        (
            "let x: Box<dyn Shape> = lamps();",
            "area of the trait, base, drop, edge, other of the trait, sent of the trait",
        ),
        (
            "let x: &dyn Shape = &Bell;",
            "area, base of the trait, edge, other of the trait, sent of the trait",
        ),
        // It has no `Send`.
        (
            "let x: &dyn Shape = &Wire(&1);",
            "area of the trait, base of the trait, edge, other of the trait",
        ),
        (
            "let x: &dyn Base = &Bell;",
            "base of the trait, other of the trait",
        ),
        (
            "let x: Box<dyn Base> = cups();",
            "base of the trait, drop, other",
        ),
        ("let x: &dyn Debug = &Bell;", "fmt"),
        ("let x: &dyn std::error::Error = &Bell;", "fmt, fmt, source"),
        (
            "let x: &dyn Iterator<Item = u8> = &Bell;",
            "next, size_hint",
        ),
        ("let x: &dyn Put<u8> = &Bell;", "put"),
        ("let x: &dyn Put<u16> = &Bell;", "put of the trait"),
        ("let x: Box<dyn Send> = lamps();", "drop"),
        // Who made the first one has them.
        ("let x: Box<dyn Base> = objects();", ""),
        ("let x: &dyn Fn() = &go; let y: fn() = go;", ""),
    ];
    for (body, wanted) in all {
        let found = in_tables("fn asked()", body);
        assert_eq!(found.join(", "), wanted, "{body}");
        let bare = found.iter().map(|name| name.split(' ').next());
        let bare: Vec<_> = bare.flatten().collect();
        assert_eq!(compiled(body), bare, "rustc has others for `{body}`");
    }
}

#[test]
fn an_object_of_a_parameter_has_what_the_caller_says() {
    let found = in_tables("fn asked<T: Shape>(x: &T)", "let y: &dyn Shape = x;");
    let wanted = [
        "any area of the trait",
        "any base of the trait",
        "any edge of the trait",
        "any other of the trait",
        "any sent of the trait",
    ];
    assert_eq!(found, wanted);
}

const WITH_CALLS: &str = "\
#![allow(warnings)]
use std::{cell::RefCell, pin::Pin, rc::Rc, sync::Arc};
pub trait Shape { fn area(&self) -> u8 { 1 } fn eat(self: Box<Self>) {} fn turn(self: Pin<&mut Self>) {} }
pub struct Lamp; impl Shape for Lamp {} impl dyn Shape { pub fn own(&self) {} }
pub struct Hook<F> { pub run: fn(u8) -> u8, pub by: Box<dyn Fn(u8) -> u8>, pub any: F }
pub struct Held<T>(pub T);
impl<T> std::ops::Deref for Held<T> { type Target = T; fn deref(&self) -> &T { &self.0 } }
pub static HOOK: fn(u8) -> u8 = go; pub const TURN: fn(u8) -> u8 = go;
pub fn go(x: u8) -> u8 { x } pub fn make() -> fn(u8) -> u8 { go } pub fn hidden() -> impl Fn(u8) -> u8 { go }
";

/// Each line of `body` says behind a `//` whose code it runs by a value that it has.
#[track_caller]
fn check_calls(head: &str, body: &str) {
    let code: Vec<_> = body
        .lines()
        .map(|line| line.split(" // ").next().unwrap_or(""))
        .collect();
    let text = format!("{WITH_CALLS}{head} {{\n{}\n}}\n", code.join("\n"));
    let output = parse_in("2021", &text);
    let graph = output.merged_graph.as_ref().expect("a graph");
    let impls = impls_of_trees(graph, &output.module_trees).expect("impls");
    let starts = starts_of(&output);
    let mut functions = graph.functions().iter();
    let own = functions.find(|node| node.name() == "asked");
    let own = own.expect("`fn asked`").id.into();
    let all = reports(&output);
    let report = all.iter().find(|report| report.owner == own);
    let report = report.expect("the code of `asked`");
    let start = starts[&AnyNodeId::from(report.owner)];
    let first = WITH_CALLS.lines().count() + 1;
    let mut found = vec![Vec::new(); code.len()];
    for (place, held) in report.types.value_calls() {
        let line = text[..start + place.start as usize].matches('\n').count();
        found[line - first].push(match held {
            Ok(held) => {
                let by = match held.by {
                    Ty::Param(_) => "the caller".to_string(),
                    by => short(&impls[0].text(&by)),
                };
                match held.method {
                    None => by,
                    Some(Declared::Here(AssocId::Method(id))) => {
                        let node = graph.find_node_unique(id.into()).expect("the method");
                        format!("{} of {by}", node.name())
                    }
                    Some(other) => format!("{other:?} of {by}"),
                }
            }
            Err(gap) => format!("? {}", gap.label()),
        });
    }
    let lines = code.iter().zip(&found);
    let lines = lines.map(|(code, held)| match &held[..] {
        [] => code.to_string(),
        held => format!("{code} // {}", held.join(", ")),
    });
    assert_eq!(lines.collect::<Vec<_>>().join("\n"), body);
}

#[test]
fn a_call_of_a_value_says_whose_code_it_is() {
    let body = "\
go(1);
make()(1); // fn(u8) -> u8
run(1); // fn(u8) -> u8
(&&run)(1); // fn(u8) -> u8
HOOK(1); // fn(u8) -> u8
TURN(1); // fn(u8) -> u8
(hook.run)(1); // fn(u8) -> u8
(hook.by)(1); // dyn Fn<(u8,)>
(hook.any)(1); // the caller
any(1); // the caller
by(1); // dyn Fn<(u8,)>
boxed(1); // dyn Fn<(u8,)>
twice(1); // dyn Fn<(u8,)>
shared(1); // dyn Fn<(u8,)>
Held(run)(1); // fn(u8) -> u8
let own = |x: u8| go(x); own(1); // {closure(u8) -> u8}
let own = go; own(1); // {fn(u8) -> u8}";
    let head = "pub fn asked<F: Fn(u8) -> u8>(run: fn(u8) -> u8, hook: Hook<F>, any: F, by: &dyn Fn(u8) -> u8, \
         boxed: Box<dyn Fn(u8) -> u8>, twice: Box<Box<dyn Fn(u8) -> u8>>, shared: Arc<dyn Fn(u8) -> u8>)";
    check_calls(head, body);
}

#[test]
fn a_method_of_an_object_is_that_of_some_type() {
    let body = "\
one.area(); // area of dyn Shape
boxed.area(); // area of dyn Shape
Lamp.area();
any.area();
one.own();
shared.area(); // area of dyn Shape
pinned.turn(); // turn of dyn Shape
boxed.eat(); // eat of dyn Shape";
    let head = "pub fn asked<T: Shape>(one: &dyn Shape, boxed: Box<dyn Shape>, any: T, \
         shared: Held<Rc<dyn Shape>>, pinned: Pin<&mut dyn Shape>)";
    check_calls(head, body);
}
