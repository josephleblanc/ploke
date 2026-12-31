//! What runs where a value is dropped, by `resolve::impls::drops`. rustc judges each answer: the program makes the value,
//! drops it, and says what ran. All of that has to be in the answer of ploke, or the answer has to have a gap.

use ploke_core::Answer;
use syn_parser::{
    parser::{graph::GraphAccess, nodes::TypeDefNode},
    resolve::impls::{CodeOwner, Impls, impls_of_trees, known_types},
};

use super::{
    impls_of_type::parse,
    operations::{name_of, output_of},
};

const PRELUDE: &str = "
thread_local! { static RAN: std::cell::RefCell<Vec<&'static str>> = const { std::cell::RefCell::new(Vec::new()) }; }
pub fn ran(name: &'static str) { RAN.with(|all| all.borrow_mut().push(name)); }
pub fn taken() -> String {
    let mut all = RAN.with(|all| all.take());
    all.sort();
    all.dedup();
    all.join(\", \")
}
";

/// Each line of `asked` is `type = value | what runs | why there can be more`. A name in `(..)` is one that ploke lists and
/// that does not run.
#[track_caller]
fn check(lib: &str, asked: &[&str]) {
    let rows: Vec<[&str; 4]> = asked
        .iter()
        .map(|line| {
            let (ty, rest) = line.split_once(" = ").expect("a type and a value");
            let mut parts = rest.split(" | ").map(str::trim);
            [Some(ty), parts.next(), parts.next(), parts.next()].map(Option::unwrap_or_default)
        })
        .collect();
    let mut own = format!("pub fn ran(_: &'static str) {{}}\npub fn ask() {{}}\n{lib}");
    for (at, [ty, ..]) in rows.iter().enumerate() {
        own += &format!("\npub struct PlokeAsk{at}({ty});");
    }
    let (graph, trees) = parse(&own);
    let impls: Impls<'_> = impls_of_trees(&graph, &trees).expect("impls").remove(0);
    let ask = graph.functions().iter().find(|node| node.name == "ask");
    let ask = CodeOwner::Function(ask.expect("`fn ask`").id);
    let site = impls.site(ask).expect("a site");

    let mut wrong = Vec::new();
    let mut judged = format!("#![allow(warnings)]\n{PRELUDE}\n{lib}\nfn main() {{\n");
    for (at, [ty, value, runs, open]) in rows.iter().enumerate() {
        let node = graph.defined_types().iter().find_map(|node| match node {
            TypeDefNode::Struct(node) if node.name == format!("PlokeAsk{at}") => Some(node),
            _ => None,
        });
        let field = node.expect("the question").fields[0].type_id;
        let field = impls.type_at(&site, field).expect("a type");
        let found = impls.drops(&site, &field).expect("an answer");
        let (methods, gaps) = match found {
            Answer::All(methods) => (methods, Vec::new()),
            Answer::AtLeast(more) => {
                let gaps = more.gaps().iter().map(|gap| impls.reason(gap));
                let gaps = gaps.collect();
                (more.found, gaps)
            }
        };
        let mut names: Vec<_> = methods
            .iter()
            .filter_map(|own| name_of(&graph, own))
            .collect();
        names.sort();
        let mut listed: Vec<_> = runs.split(", ").filter(|name| !name.is_empty()).collect();
        listed
            .iter_mut()
            .for_each(|name| *name = name.trim_matches(['(', ')']));
        listed.sort();
        if names != listed || gaps.join(", ") != **open {
            wrong.push(format!(
                "{}\n    ploke: {} | {}",
                asked[at],
                names.join(", "),
                gaps.join(", ")
            ));
        }
        judged += &format!(
            "{{ let x: {ty} = {value}; taken(); {{ let _x = x; }} println!(\"{{}}\", taken()); }}\n"
        );
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
    judged += "}\n";

    let text = output_of(&judged);
    assert_eq!(text.lines().count(), rows.len(), "{text}");
    let faults = text
        .lines()
        .zip(&rows)
        .zip(asked)
        .filter_map(|((ran, row), asked)| {
            let mut listed = row[2].split(", ").filter(|name| !name.is_empty());
            let said = listed.clone().filter(|name| !name.starts_with('('));
            let mut said: Vec<_> = said.collect();
            said.sort();
            let is_right = match row[3] {
                "" => said.join(", ") == ran,
                // What runs besides the listed names is in the gap.
                _ => listed
                    .all(|name| name.starts_with('(') || ran.split(", ").any(|own| own == name)),
            };
            (!is_right).then(|| format!("{asked}\n    ran: {ran}"))
        });
    let faults: Vec<_> = faults.collect();
    assert!(faults.is_empty(), "\n{}", faults.join("\n"));
}

const LAMP: &str = r#"
use std::{cell::{Cell, RefCell}, collections::{BTreeMap, HashMap, HashSet, VecDeque}, marker::PhantomData, mem::{ManuallyDrop, MaybeUninit}, rc::Rc, sync::{Arc, Mutex}};
pub struct Lamp; pub struct Bulb;
impl Drop for Lamp { fn drop(&mut self) { ran("Lamp") } }
impl Drop for Bulb { fn drop(&mut self) { ran("Bulb") } }
impl PartialEq for Lamp { fn eq(&self, _: &Lamp) -> bool { ran("Lamp==Lamp"); true } }
impl Eq for Lamp {}
impl std::hash::Hash for Lamp { fn hash<H: std::hash::Hasher>(&self, _: &mut H) { ran("hash Lamp") } }
pub trait Shape {}
impl Shape for Lamp {}
"#;

const DROPPED: &str = "what is dropped is not in the type";

#[test]
fn what_is_in_a_value() {
    check(
        &format!(
            "{LAMP}{}",
            r#"
pub struct Plain(u8, String);
pub struct Room { pub lamp: Lamp, pub count: u8 }
pub enum Either { Left(Lamp), Right { bulb: Bulb }, None }
pub struct Both(pub Bulb, pub Lamp);
impl Drop for Both { fn drop(&mut self) { ran("Both") } }
pub struct Of<T, const N: usize = 1>(pub [T; N]);
pub struct Marked<T>(pub PhantomData<T>);
impl<T> Drop for Marked<T> { fn drop(&mut self) { ran("Marked") } }
pub struct Tail<T: ?Sized> { pub count: u8, pub last: T }
pub union Bits { pub word: u32, pub lamp: ManuallyDrop<Lamp> }
impl Drop for Bits { fn drop(&mut self) { ran("Bits") } }
pub struct List { pub lamp: Lamp, pub next: Option<Box<List>> }
impl Drop for List { fn drop(&mut self) { ran("List") } }
pub struct Tree<T> { pub inner: Vec<Tree<T>>, pub value: Option<T> }
pub type Shared = Rc<RefCell<Lamp>>;
pub trait Has { type Unit; }
impl Has for u8 { type Unit = Lamp; }
impl Has for u16 { type Unit = u8; }
pub struct Through<T: Has>(pub T::Unit);
"#
        ),
        &[
            "u8 = 1",
            "&'static Lamp = Box::leak(Box::new(Lamp))",
            "*const Lamp = std::ptr::null()",
            "fn(Lamp) -> Bulb = |_| Bulb",
            "Lamp = Lamp | Lamp",
            "(u8, Lamp) = (1, Lamp) | Lamp",
            "[Lamp; 2] = [Lamp, Lamp] | Lamp",
            "[Lamp; 0] = []",
            "[Lamp; 0x0] = [] | (Lamp)",
            "Plain = Plain(1, String::new())",
            "Room = Room { lamp: Lamp, count: 1 } | Lamp",
            "Either = Either::Left(Lamp) | Lamp, (Bulb)",
            "Both = Both(Bulb, Lamp) | Both, Bulb, Lamp",
            "Of<Lamp> = Of([Lamp]) | Lamp",
            "Of<u8> = Of([1])",
            "Marked<Lamp> = Marked(PhantomData) | Marked",
            "Box<Tail<[Lamp]>> = Box::new(Tail { count: 1, last: [Lamp] }) | Lamp",
            "Bits = Bits { word: 1 } | Bits",
            "ManuallyDrop<Lamp> = ManuallyDrop::new(Lamp)",
            "MaybeUninit<Lamp> = MaybeUninit::new(Lamp)",
            // The walk has to go on after a type that holds itself.
            "List = List { lamp: Lamp, next: None } | Lamp, List",
            "Tree<Lamp> = Tree { inner: vec![], value: Some(Lamp) } | Lamp",
            "Shared = Rc::new(RefCell::new(Lamp)) | Lamp",
            "Through<u8> = Through(Lamp) | Lamp",
            "Through<u16> = Through(1)",
        ],
    );
}

#[test]
fn types_of_std() {
    check(
        LAMP,
        &[
            "Box<Lamp> = Box::new(Lamp) | Lamp",
            "Box<[Lamp]> = Box::new([Lamp]) | Lamp",
            "Rc<Lamp> = Rc::new(Lamp) | Lamp",
            "Arc<Mutex<Lamp>> = Arc::new(Mutex::new(Lamp)) | Lamp",
            "std::rc::Weak<Lamp> = std::rc::Weak::new()",
            "std::sync::Weak<Lamp> = std::sync::Weak::new()",
            "Vec<Lamp> = vec![Lamp] | Lamp",
            "Vec<&'static Lamp> = vec![Box::leak(Box::new(Lamp))]",
            "Option<Lamp> = Some(Lamp) | Lamp",
            "Result<u8, Lamp> = Err(Lamp) | Lamp",
            "Cell<Option<Lamp>> = Cell::new(Some(Lamp)) | Lamp",
            "VecDeque<Lamp> = VecDeque::from([Lamp]) | Lamp",
            "BTreeMap<u8, Lamp> = BTreeMap::from([(1, Lamp)]) | Lamp",
            // No `hash` or `==` runs then.
            "HashMap<Lamp, Bulb> = HashMap::from([(Lamp, Bulb)]) | Bulb, Lamp",
            "HashSet<Lamp> = HashSet::from([Lamp]) | Lamp",
            "std::vec::IntoIter<Lamp> = vec![Lamp].into_iter() | Lamp",
            "std::pin::Pin<Box<Lamp>> = Box::pin(Lamp) | Lamp",
            "std::slice::Iter<'static, Lamp> = [].iter()",
            "std::io::ErrorKind = std::io::ErrorKind::Other",
        ],
    );
}

/// Those types of `std` that drop something, by rustc, and of which ploke says that nothing of a package runs. Somebody has
/// looked at each: it frees memory or closes a file. `std_items.rs` has stand-ins for fields, so a wrong one shows here.
#[test]
fn types_of_std_that_run_nothing_of_ours() {
    let types: Vec<String> = known_types()
        .into_iter()
        .map(|(path, params)| {
            let args = params
                .iter()
                .map(|is_const| if *is_const { "1" } else { "Lamp" });
            let args = args.collect::<Vec<_>>().join(", ");
            format!("std::{path}<{args}>").replace("<>", "")
        })
        .collect();
    let mut own = format!("pub fn ran(_: &'static str) {{}}\npub fn ask() {{}}\n{LAMP}");
    let mut judged = format!("#![allow(warnings)]\n{PRELUDE}\n{LAMP}\nfn main() {{\n");
    for (at, ty) in types.iter().enumerate() {
        // `str` and the like stand only behind a pointer.
        own += &format!("\npub struct PlokeAsk{at}(Box<{ty}>);");
        judged += &format!("println!(\"{{}}\", std::mem::needs_drop::<{ty}>());\n");
    }
    judged += "}\n";
    let (graph, trees) = parse(&own);
    let impls: Impls<'_> = impls_of_trees(&graph, &trees).expect("impls").remove(0);
    let ask = graph.functions().iter().find(|node| node.name == "ask");
    let ask = CodeOwner::Function(ask.expect("`fn ask`").id);
    let site = impls.site(ask).expect("a site");
    let text = output_of(&judged);
    assert_eq!(text.lines().count(), types.len(), "{text}");
    let mut silent = Vec::new();
    let mut open = Vec::new();
    for (at, (ty, needs_drop)) in types.iter().zip(text.lines()).enumerate() {
        let node = graph.defined_types().iter().find_map(|node| match node {
            TypeDefNode::Struct(node) if node.name == format!("PlokeAsk{at}") => Some(node),
            _ => None,
        });
        let field = node.expect("the question").fields[0].type_id;
        let field = impls.type_at(&site, field).expect("a type");
        match impls.drops(&site, &field).expect("an answer") {
            Answer::All(methods) if methods.is_empty() => {
                if needs_drop == "true" {
                    silent.push(&ty[..]);
                }
            }
            Answer::All(_) => assert_eq!(needs_drop, "true", "{ty}"),
            Answer::AtLeast(_) => open.push(&ty[..]),
        }
    }
    assert_eq!(
        silent,
        [
            "std::string::String",
            "std::string::FromUtf8Error",
            "std::rc::Weak<Lamp>",
            "std::sync::Weak<Lamp>",
            "std::path::PathBuf",
            "std::ffi::OsString",
            "std::ffi::CString",
            "std::process::Child",
            "std::fs::File",
            "std::net::TcpStream",
            "std::net::TcpListener",
            "std::net::UdpSocket"
        ]
    );
    // They hold a `dyn`.
    assert_eq!(
        open,
        [
            "std::io::Error",
            "std::task::Waker",
            "std::process::Command"
        ]
    );
}

/// What the type does not show is a gap, also in the middle of what is known.
#[test]
fn what_the_type_hides() {
    let all = [
        "Box<dyn Shape> = Box::new(Lamp)",
        "(Bulb, Rc<dyn Shape>) = (Bulb, Rc::new(Lamp)) | Bulb",
        "Box<dyn FnOnce()> = { let lamp = Lamp; Box::new(move || { let lamp = &lamp; }) }",
        "std::io::Error = std::io::Error::other(Oops(Lamp))",
        "std::task::Waker = Arc::new(Woken(Lamp)).into()",
        "std::thread::JoinHandle<u8> = std::thread::spawn(|| 1)",
        "std::io::BufWriter<Pipe> = { use std::io::Write; let mut w = std::io::BufWriter::new(Pipe); w.write(b\"a\"); w }",
        "std::vec::Drain<'static, Lamp> = Box::leak(Box::new(vec![Lamp])).drain(..)",
    ];
    let all = all.map(|row| {
        let bars = if row.contains(" | ") { " | " } else { " |  | " };
        format!("{row}{bars}{DROPPED}")
    });
    check(
        &format!(
            "{LAMP}{}",
            r#"
#[derive(Debug)] pub struct Oops(Lamp);
impl std::fmt::Debug for Lamp { fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { Ok(()) } }
impl std::fmt::Display for Oops { fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { Ok(()) } }
impl std::error::Error for Oops {}
pub struct Woken(Lamp);
impl std::task::Wake for Woken { fn wake(self: Arc<Self>) {} }
pub struct Pipe;
impl std::io::Write for Pipe {
    fn write(&mut self, all: &[u8]) -> std::io::Result<usize> { ran("write"); Ok(all.len()) }
    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
}
"#
        ),
        &all.each_ref().map(String::as_str),
    );
}

/// The answer for the parameter of `fn ask(x: ..)`, which can have bounds.
fn answer(lib: &str) -> String {
    let (graph, trees) = parse(&format!("pub fn ran(_: &'static str) {{}}\n{lib}"));
    let impls: Impls<'_> = impls_of_trees(&graph, &trees).expect("impls").remove(0);
    let ask = graph.functions().iter().find(|node| node.name == "ask");
    let ask = ask.expect("`fn ask`");
    let site = impls.site(CodeOwner::Function(ask.id)).expect("a site");
    let ty = impls
        .type_at(&site, ask.parameters[0].type_id)
        .expect("a type");
    let (methods, gaps) = match impls.drops(&site, &ty).expect("an answer") {
        Answer::All(methods) => (methods, Vec::new()),
        Answer::AtLeast(more) => {
            let gaps = more.gaps().iter().map(|gap| impls.reason(gap)).collect();
            (more.found, gaps)
        }
    };
    let names = methods.iter().filter_map(|own| name_of(&graph, own));
    let names = names.collect::<Vec<_>>().join(", ");
    format!("{names} | {}", gaps.join(", "))
        .trim_end_matches(" | ")
        .to_string()
}

#[test]
fn what_the_caller_decides() {
    let lamp = "pub struct Lamp; impl Drop for Lamp { fn drop(&mut self) { ran(\"Lamp\") } }
        pub trait Has { type Unit; type Small: Copy; }\n";
    let hidden = format!(" | {DROPPED}");
    for (ask, expected) in [
        ("fn ask<T>(x: T) {}", &hidden[..]),
        ("fn ask<T: Copy>(x: (T, [T; 2])) {}", ""),
        ("fn ask<T: Clone>(x: Vec<T>) {}", &hidden),
        ("fn ask<T>(x: &T) {}", ""),
        ("fn ask<T: Has>(x: T::Unit) {}", &hidden),
        ("fn ask<T: Has>(x: T::Small) {}", ""),
        ("fn ask(x: impl Fn() -> Lamp) {}", &hidden),
        ("fn ask(x: impl Fn() + Copy) {}", ""),
        ("fn ask(x: (Lamp, impl Sized)) {}", &format!("Lamp{hidden}")),
    ] {
        assert_eq!(answer(&format!("{lamp}pub {ask}")), expected, "{ask}");
    }
}

#[test]
fn what_is_not_read() {
    let lamp = "impl Drop for Lamp { fn drop(&mut self) { ran(\"Lamp\") } }";
    let ask = "pub fn ask(x: Lamp) {}";
    let gas = "name other::Gas (not found)";
    for (code, expected) in [
        ("pub struct Lamp(other::Gas);", gas),
        ("pub struct Lamp(Vec<other::Gas>);", gas),
        (
            "pub struct Lamp(other::kind!());",
            "name other :: kind! (macro)",
        ),
        // It can make a `Drop`,
        ("pub struct Lamp; other::make!(Lamp);", "macro call"),
        ("#[derive(other::Make)] pub struct Lamp;", "macro call"),
        // and this one also a field.
        ("#[other::make] pub struct Lamp;", "macro call"),
    ] {
        assert_eq!(
            answer(&format!("{code}\n{ask}")),
            format!(" | {expected}"),
            "{code}"
        );
    }
    // rustc refuses `Copy` if a field has none.
    let copied = "#[derive(Clone, Copy)] pub struct Lamp<T>(other::Gas, T);";
    assert_eq!(
        answer(&format!("{copied} pub fn ask(x: Lamp<u8>) {{}}")),
        ""
    );
    assert_eq!(
        answer(&format!("{copied} pub fn ask(x: Lamp<String>) {{}}")),
        format!(" | {gas}")
    );
    let sure = lamp.replace("Drop for", "::std::ops::Drop for");
    let maybe = "trait without one path: Some((\"Drop\", \"macro?\", []))";
    for (code, expected, short) in [
        // There is only one `Drop`, so no macro call can make another. But it can make a trait that is called so.
        (
            "pub struct Lamp; other::make!(Lamp);",
            "Lamp",
            format!("Lamp | {maybe}, macro call"),
        ),
        (
            "#[other::make] pub struct Lamp;",
            "Lamp | macro call",
            format!("Lamp | {maybe}, macro call"),
        ),
    ] {
        assert_eq!(
            answer(&format!("{code}\n{sure}\n{ask}")),
            expected,
            "{code}"
        );
        assert_eq!(answer(&format!("{code}\n{lamp}\n{ask}")), short, "{code}");
    }
    // The same trait by a name of another package, which only the method shows.
    let renamed =
        "pub struct Lamp; impl other::Release for Lamp { fn drop(&mut self) { ran(\"Lamp\") } }";
    assert_eq!(
        answer(&format!("{renamed}\n{ask}")),
        "Lamp | trait without one path: Some((\"other::Release\", \"not found\", []))"
    );
    let renamed = "pub struct Lamp; impl other::Release for Lamp { fn release(&mut self) {} }";
    assert_eq!(answer(&format!("{renamed}\n{ask}")), "");
}

/// Each step leads to a larger type.
#[test]
fn a_type_without_an_end() {
    let code = "pub struct Lamp<T>(Option<Box<Lamp<(T, T)>>>, T);\npub fn ask(x: Lamp<u8>) {}";
    assert_eq!(answer(code), " | too deep");
}
