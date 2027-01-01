//! What a function of `std` runs of ours. The calls are run, and each method of ours that says so has to be in the answer.
//!
//! It needs the source of `std` of just this toolchain, `rust-src-<version>.tar.xz` of `static.rust-lang.org/dist`. The git
//! repository is not enough, as `vendor` is missing there:
//! `PLOKE_RUST_LIBRARY=<unpacked>/rust-src/lib/rustlib/src/rust/library cargo test -p syn_parser --lib -- --ignored what_`

use std::collections::HashMap;

use itertools::Itertools as _;

use super::super::super::{Method, StdCall};
use super::*;
use crate::parser::bodies::BodyOwnerId;

const LIBRARY: &str = r#"
use std::{any::Any, cell::RefCell, cmp::Ordering, collections::{BTreeMap, HashMap}, fmt::{self, Debug, Display, Formatter}, hash::{Hash, Hasher}, io::{self, Write}, mem::{forget, ManuallyDrop}, path::Path, rc::Rc, str::FromStr, sync::{Arc, mpsc::{channel, Receiver, RecvError}}, task::Waker, thread::{spawn, JoinHandle}};
fn ran(name: &str) { println!("{name}"); }
pub struct Lamp; pub struct Bad; pub struct Lights(u8); pub struct Shelf; pub struct Pipe; #[derive(Debug)] pub struct Fault;
impl Drop for Lamp { fn drop(&mut self) { ran("Drop::drop") } }
impl Clone for Lamp { fn clone(&self) -> Lamp { ran("Clone::clone"); Lamp } }
impl Default for Lamp { fn default() -> Lamp { ran("Default::default"); Lamp } }
impl PartialEq for Lamp { fn eq(&self, _: &Lamp) -> bool { ran("PartialEq::eq"); true } } impl Eq for Lamp {}
impl PartialOrd for Lamp { fn partial_cmp(&self, _: &Lamp) -> Option<Ordering> { ran("PartialOrd::partial_cmp"); Some(Ordering::Equal) } }
impl Ord for Lamp { fn cmp(&self, _: &Lamp) -> Ordering { ran("Ord::cmp"); Ordering::Equal } }
impl Hash for Lamp { fn hash<H: Hasher>(&self, _: &mut H) { ran("Hash::hash") } }
impl Display for Lamp { fn fmt(&self, _: &mut Formatter<'_>) -> fmt::Result { ran("Display::fmt"); Ok(()) } }
impl From<u8> for Lamp { fn from(_: u8) -> Lamp { ran("From::from"); Lamp } }
impl FromStr for Lamp { type Err = Bad; fn from_str(_: &str) -> std::result::Result<Lamp, Bad> { ran("FromStr::from_str"); Ok(Lamp) } }
impl AsRef<Path> for Lamp { fn as_ref(&self) -> &Path { ran("AsRef::as_ref"); Path::new("/none") } }
impl Iterator for Lights { type Item = Lamp; fn next(&mut self) -> Option<Lamp> { ran("Iterator::next"); self.0 += 1; (self.0 < 4).then_some(Lamp) } }
impl FromIterator<Lamp> for Shelf { fn from_iter<I: IntoIterator<Item = Lamp>>(all: I) -> Shelf { ran("FromIterator::from_iter"); forget(all); Shelf } }
impl Write for Pipe { fn write(&mut self, all: &[u8]) -> io::Result<usize> { ran("Write::write"); Ok(all.len()) } fn flush(&mut self) -> io::Result<()> { ran("Write::flush"); Ok(()) } }
impl Display for Fault { fn fmt(&self, _: &mut Formatter<'_>) -> fmt::Result { ran("Display::fmt"); Ok(()) } }
impl std::error::Error for Fault {}
"#;

/// Values for the parameters, for rustc only.
const VALUES: &str = r#"
trait New { fn new() -> Self; }
macro_rules! new { ($($ty:ty = $value:expr;)*) => { $(impl New for $ty { fn new() -> Self { $value } })* } }
new! {
    Lamp = Lamp; Lights = Lights(0); Pipe = Pipe; Fault = Fault; u8 = 1; usize = 1; *mut Lamp = Box::leak(Box::new(Lamp)); std::fs::File = std::fs::File::open("/").unwrap(); &str = "a"; &[u8] = b"a"; String = String::new();
    fn() = || ran("FnOnce::call_once"); fn(Lamp) -> u8 = |lamp| { forget(lamp); ran("FnOnce::call_once"); 1 };
    fn(&Lamp) -> bool = |_| { ran("FnOnce::call_once"); false };
    Box<dyn Fn(&std::panic::PanicHookInfo<'_>) + Send + Sync> = Box::new(|_| {});
}
impl<T: New> New for &mut T { fn new() -> Self { Box::leak(Box::new(T::new())) } }
impl New for &Lamp { fn new() -> Self { Box::leak(Box::new(Lamp)) } }
impl New for &[Lamp] { fn new() -> Self { Vec::leak(vec![Lamp, Lamp]) } }
impl New for &std::fs::File { fn new() -> Self { Box::leak(Box::new(New::new())) } }
impl New for std::hash::DefaultHasher { fn new() -> Self { Default::default() } }
impl New for std::iter::Skip<Lights> { fn new() -> Self { Lights(0).skip(1) } }
impl<T: New> New for &mut [T] { fn new() -> Self { Vec::leak(vec![T::new(), T::new(), T::new()]) } }
macro_rules! shared { ($($name:ident)*) => { $(impl<T: New> New for &$name<T> { fn new() -> Self { &*Box::leak(Box::new(<$name<T> as New>::new())) } })* } }
shared! { Vec RefCell Rc Arc Receiver Option }
impl<T: New> New for Vec<T> { fn new() -> Self { vec![T::new(), T::new()] } }
impl<T: New> New for std::vec::IntoIter<T> { fn new() -> Self { vec![T::new()].into_iter() } }
impl<T: New> New for RefCell<T> { fn new() -> Self { RefCell::new(T::new()) } }
impl<T: New> New for Rc<T> { fn new() -> Self { Rc::new(T::new()) } }
impl<T: New> New for Arc<T> { fn new() -> Self { Arc::new(T::new()) } }
impl<T, F: New> New for std::result::Result<T, F> { fn new() -> Self { Err(F::new()) } }
impl New for Box<dyn Any> { fn new() -> Self { Box::new(Lamp) } }
impl<T: New> New for ManuallyDrop<T> { fn new() -> Self { ManuallyDrop::new(T::new()) } }
impl<T: New> New for Option<T> { fn new() -> Self { Some(T::new()) } }
impl<K: New + Eq + Hash, V: New> New for HashMap<K, V> { fn new() -> Self { HashMap::from([(K::new(), V::new())]) } }
impl<K: New + Ord, V: New> New for BTreeMap<K, V> { fn new() -> Self { BTreeMap::from([(K::new(), V::new())]) } }
impl<T: New> New for Receiver<T> { fn new() -> Self { let (to, from) = channel(); let _ = to.send(T::new()); from } }
"#;

/// The function of `std`, one of ours that calls it with just its parameters, and what of ours can run.
const CALLS: &[(&str, &str, &str)] = &[
    (
        "std::mem::take",
        "(a: &mut Lamp) -> Lamp { std::mem::take(a) }",
        "Default::default, Drop::drop",
    ),
    (
        "std::iter::Iterator::nth",
        "(a: &mut Lights, b: usize) -> Option<Lamp> { a.nth(b) }",
        "Drop::drop, Iterator::next",
    ),
    (
        "str::parse",
        "(a: &str) -> std::result::Result<Lamp, Bad> { a.parse() }",
        "Drop::drop, FromStr::from_str",
    ),
    (
        "std::iter::Iterator::collect",
        "(a: std::vec::IntoIter<Lamp>) -> Shelf { a.collect() }",
        "Drop::drop, FromIterator::from_iter",
    ),
    (
        "std::convert::Into::into",
        "(a: u8) -> Lamp { a.into() }",
        "Drop::drop, From::from",
    ),
    (
        "std::string::ToString::to_string",
        "(a: &Lamp) -> String { a.to_string() }",
        "Display::fmt",
    ),
    (
        "std::vec::Vec::len",
        "(a: &Vec<Lamp>) -> usize { a.len() }",
        "",
    ),
    (
        "std::vec::Vec::clear",
        "(a: &mut Vec<Lamp>) { a.clear() }",
        "Drop::drop",
    ),
    (
        "std::vec::Vec::push",
        "(a: &mut Vec<u8>, b: u8) { a.push(b) }",
        "",
    ),
    (
        "std::string::String::push_str",
        "(a: &mut String, b: &str) { a.push_str(b) }",
        "",
    ),
    (
        "std::cell::RefCell::take",
        "(a: &RefCell<Lamp>) -> Lamp { a.take() }",
        "Default::default, Drop::drop",
    ),
    (
        "std::sync::mpsc::Receiver::recv",
        "(a: &Receiver<Lamp>) -> std::result::Result<Lamp, RecvError> { a.recv() }",
        "Drop::drop",
    ),
    (
        "std::mem::ManuallyDrop::drop",
        "(a: &mut ManuallyDrop<Lamp>) { unsafe { ManuallyDrop::drop(a) } }",
        "Drop::drop",
    ),
    (
        "slice::sort",
        "(a: &mut [Lamp]) { a.sort() }",
        "Drop::drop, Ord::cmp, PartialEq::eq, PartialOrd::partial_cmp",
    ),
    (
        "std::cmp::PartialOrd::lt",
        "(a: &Option<Lamp>, b: &Option<Lamp>) -> bool { a.lt(b) }",
        "PartialEq::eq, PartialOrd::partial_cmp",
    ),
    (
        "std::clone::Clone::clone",
        "(a: &Vec<Lamp>) -> Vec<Lamp> { a.clone() }",
        "Clone::clone, Drop::drop",
    ),
    (
        "std::clone::Clone::clone",
        "(a: &Rc<Lamp>) -> Rc<Lamp> { a.clone() }",
        "Drop::drop",
    ),
    (
        "std::iter::Extend::extend",
        "(a: &mut Vec<Lamp>, b: Lights) { a.extend(b) }",
        "Drop::drop, Iterator::next",
    ),
    (
        "std::option::Option::unwrap_or_default",
        "(a: Option<Lamp>) -> Lamp { a.unwrap_or_default() }",
        "Default::default, Drop::drop",
    ),
    (
        "std::option::Option::map",
        "(a: Option<Lamp>, b: fn(Lamp) -> u8) -> Option<u8> { a.map(b) }",
        "Drop::drop, any FnOnce::call_once",
    ),
    (
        "std::vec::Vec::retain",
        "(a: &mut Vec<Lamp>, b: fn(&Lamp) -> bool) { a.retain(b) }",
        "Drop::drop, any FnMut::call_mut, any FnOnce::call_once",
    ),
    (
        "std::io::Write::write_all",
        "(a: &mut Pipe, b: &[u8]) -> io::Result<()> { a.write_all(b) }",
        "Write::flush, Write::write",
    ),
    (
        "std::io::Error::other",
        "(a: Fault) -> io::Error { io::Error::other(a) }",
        "Debug::fmt, Display::fmt ? what is dropped is not in the type",
    ),
    (
        "std::fs::read_to_string",
        "(a: &Lamp) -> io::Result<String> { std::fs::read_to_string(a) }",
        "AsRef::as_ref",
    ),
    (
        "std::panic::set_hook",
        "(a: Box<dyn Fn(&std::panic::PanicHookInfo<'_>) + Send + Sync>) { std::panic::set_hook(a) }",
        " ? for every lifetime? ? what is dropped is not in the type",
    ),
    (
        "std::thread::spawn",
        "(a: fn()) -> JoinHandle<()> { let own = spawn(a); while !own.is_finished() {} own }",
        "any FnOnce::call_once",
    ),
    (
        "std::collections::HashMap::insert",
        "(a: &mut HashMap<Lamp, u8>, b: Lamp, c: u8) -> Option<u8> { a.insert(b, c) }",
        "Drop::drop, Hash::hash, PartialEq::eq",
    ),
    (
        "std::collections::BTreeMap::insert",
        "(a: &mut BTreeMap<Lamp, u8>, b: Lamp, c: u8) -> Option<u8> { a.insert(b, c) }",
        "Drop::drop, Ord::cmp, PartialEq::eq, PartialOrd::partial_cmp",
    ),
    (
        "std::ptr::drop_in_place",
        "(a: *mut Lamp) { unsafe { std::ptr::drop_in_place(a) } }",
        "Drop::drop",
    ),
    (
        "std::mem::replace",
        "(a: &mut Lamp, b: Lamp) -> Lamp { std::mem::replace(a, b) }",
        "Drop::drop",
    ),
    (
        "std::sync::Arc::make_mut",
        "(a: &mut Arc<Lamp>) -> &mut Lamp { let _other = ManuallyDrop::new(a.clone()); Arc::make_mut(a) }",
        "Clone::clone, Drop::drop",
    ),
    (
        "std::io::copy",
        "(a: &mut &[u8], b: &mut Pipe) -> io::Result<u64> { io::copy(a, b) }",
        "Write::flush, Write::write",
    ),
    (
        "std::vec::Vec::dedup",
        "(a: &mut Vec<Lamp>) { a.dedup() }",
        "Drop::drop, PartialEq::eq",
    ),
    (
        "std::vec::Vec::truncate",
        "(a: &mut Vec<Lamp>, b: usize) { a.truncate(b) }",
        "Drop::drop",
    ),
    (
        "std::vec::Vec::resize",
        "(a: &mut Vec<Lamp>, b: usize, c: Lamp) { a.resize(b, c) }",
        "Clone::clone, Drop::drop",
    ),
    (
        "std::iter::Iterator::max",
        "(a: Lights) -> Option<Lamp> { a.max() }",
        "Drop::drop, Iterator::next, Ord::cmp, PartialEq::eq, PartialOrd::partial_cmp",
    ),
    (
        "std::iter::Iterator::count",
        "(a: Lights) -> usize { a.count() }",
        "Drop::drop, Iterator::next",
    ),
    (
        "std::iter::Iterator::eq",
        "(a: Lights, b: Lights) -> bool { a.eq(b) }",
        "Drop::drop, Iterator::next, PartialEq::eq",
    ),
    (
        "std::option::Option::cloned",
        "(a: Option<&Lamp>) -> Option<Lamp> { a.cloned() }",
        "Clone::clone, Drop::drop",
    ),
    (
        "std::option::Option::is_some",
        "(a: &Option<Lamp>) -> bool { a.is_some() }",
        "",
    ),
    (
        "std::option::Option::insert",
        "(a: &mut Option<Lamp>, b: Lamp) -> &mut Lamp { a.insert(b) }",
        "Drop::drop",
    ),
    (
        "std::result::Result::unwrap_or",
        "(a: std::result::Result<u8, Lamp>, b: u8) -> u8 { a.unwrap_or(b) }",
        "Drop::drop",
    ),
    (
        "std::result::Result::unwrap",
        "(a: std::result::Result<u8, Fault>) -> u8 { std::panic::catch_unwind(|| a.unwrap()).unwrap_or(1) }",
        "Debug::fmt",
    ),
    (
        "slice::contains",
        "(a: &[Lamp], b: &Lamp) -> bool { a.contains(b) }",
        "PartialEq::eq",
    ),
    (
        "slice::to_vec",
        "(a: &[Lamp]) -> Vec<Lamp> { a.to_vec() }",
        "Clone::clone, Drop::drop",
    ),
    (
        "slice::fill",
        "(a: &mut [Lamp], b: Lamp) { a.fill(b) }",
        "Clone::clone, Drop::drop",
    ),
    (
        "std::hash::Hash::hash",
        "(a: &Option<Lamp>, b: &mut std::hash::DefaultHasher) { a.hash(b) }",
        "Hash::hash",
    ),
    (
        "std::boxed::Box::downcast",
        "(a: Box<dyn Any>) -> std::result::Result<Box<Lamp>, Box<dyn Any>> { a.downcast() }",
        "any Any::type_id ? what is dropped is not in the type",
    ),
    (
        "std::fs::File::metadata",
        "(a: &std::fs::File) -> io::Result<std::fs::Metadata> { a.metadata() }",
        "",
    ),
    (
        "std::convert::From::from",
        "(a: Vec<Lamp>) -> Rc<[Lamp]> { a.into() }",
        "Drop::drop",
    ),
    (
        "std::iter::Iterator::next",
        "(a: &mut std::iter::Skip<Lights>) -> Option<Lamp> { a.next() }",
        "Drop::drop, Iterator::next",
    ),
    (
        "std::cell::RefCell::borrow_mut",
        "(a: &RefCell<Lamp>) -> std::cell::RefMut<'_, Lamp> { a.borrow_mut() }",
        "Drop::drop",
    ),
    (
        "std::rc::Rc::downgrade",
        "(a: &Rc<Lamp>) -> std::rc::Weak<Lamp> { Rc::downgrade(a) }",
        "Drop::drop",
    ),
    // rustc only compiles these.
    (
        "std::fmt::Formatter::write_str",
        "(a: &mut Formatter<'_>, b: &str) -> fmt::Result { a.write_str(b) }",
        "any Write::write_char, any Write::write_fmt, any Write::write_str",
    ),
    (
        "std::task::Waker::wake_by_ref",
        "(a: &Waker) { a.wake_by_ref() }",
        "any FnOnce::call_once ? what is dropped is not in the type",
    ),
];

/// The methods of ours in it.
fn names_of(runs: &[Method]) -> Vec<String> {
    let names = runs.iter().filter_map(|run| {
        let Declared::Outside(path) = &run.declared else {
            return None;
        };
        let name = path[path.len() - 2..].join("::");
        match &run.runs {
            Runs::One(_) => Some(name),
            Runs::Open(_) => Some(format!("any {name}")),
            Runs::Code(code) => Some(format!("{:?}", code.of)),
            Runs::Outside | Runs::Nothing | Runs::Package(_) | Runs::Std(_) => None,
        }
    });
    let mut names: Vec<_> = names.collect();
    names.sort();
    names.dedup();
    names
}

fn shown(impls: &Impls<'_>, runs: &[Method], gaps: &[Doubt]) -> String {
    let gaps = gaps.iter().map(|gap| format!(" ? {}", impls.reason(gap)));
    let gaps: String = gaps.unique().collect();
    format!("{}{gaps}", names_of(runs).join(", "))
}

#[test]
#[ignore = "needs the component `rust-src` of the toolchain"]
fn what_std_runs_of_what_it_is_given() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut text = format!("#![allow(warnings)]\n{LIBRARY}{VALUES}");
    let mut main = String::new();
    let end = CALLS.len();
    for (at, (_, code, _)) in CALLS.iter().enumerate() {
        let (params, _) = code.split_once(") ").expect("parameters");
        text += &format!("fn ask{at}{code}\n");
        let is_run = !params.contains("Formatter") && !params.contains("Waker");
        if is_run {
            let count = params
                .replace("::", "")
                .replace("Fn(&", "")
                .matches(": ")
                .count();
            let names: Vec<_> = ["a", "b", "c"].into_iter().take(count).collect();
            let args = names
                .iter()
                .map(|name| format!("let {name} = New::new(); "));
            main += &format!(
                "{{ {} println!(\"= {at}\"); forget(ask{at}({})); println!(\"= {end}\"); }}\n",
                args.collect::<String>(),
                names.join(", ")
            );
        }
    }
    let file = folder.path().join("main.rs");
    std::fs::write(&file, format!("{text}fn main() {{\n{main}}}")).expect("a file");
    let done = Command::new("rustc")
        .arg("--edition=2021")
        .arg("--out-dir")
        .args([folder.path(), &file])
        .output();
    let done = done.expect("rustc runs");
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    let done = Command::new(folder.path().join("main"))
        .output()
        .expect("it runs");
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    let output = String::from_utf8(done.stdout).expect("text");
    let mut ran = vec![Vec::new(); end + 1];
    for part in output.split("= ").skip(1) {
        let mut lines = part.lines();
        let at: usize = lines.next().expect("a number").parse().expect("a number");
        ran[at].extend(lines);
    }

    let record = record_of(&whole());
    let mut library = LIBRARY.to_string();
    for (at, (_, code, _)) in CALLS.iter().enumerate() {
        library += &format!("fn call{at}{code}\n");
    }
    with_code(("2021", &record), &library, &[], |impls, _, each_body| {
        // The same is known at the calls in the code, where the types of the call itself say it.
        let mut in_code = HashMap::new();
        each_body(&mut |body| {
            let BodyOwnerId::Function(id) = body.owner else {
                return;
            };
            let handed = body.types.handed().iter().map(|(_, given)| {
                let (mut runs, mut gaps) = (Vec::new(), Vec::new());
                for part in std::iter::once(&given.runs).chain(&*given.drops) {
                    match &**part {
                        Answer::All(more) => runs.extend_from_slice(more),
                        Answer::AtLeast(more) => {
                            runs.extend_from_slice(&more.found);
                            gaps.extend_from_slice(more.gaps());
                        }
                    }
                }
                shown(impls, &runs, &gaps)
            });
            in_code.insert(id, handed.collect::<Vec<_>>());
        });
        let mut named = Vec::new();
        let mut open = Vec::new();
        let mut quiet = 0;
        let mut found = Vec::new();
        let mut by_code = Vec::new();
        for (at, (path, _, _)) in CALLS.iter().enumerate() {
            let node = impls
                .functions
                .values()
                .find(|node| node.name == format!("call{at}"));
            let node = node.expect("the question");
            let site = impls.site(CodeOwner::Function(node.id)).expect("a site");
            let type_at = |id| impls.type_at(&site, id).expect("a type");
            let inputs: Vec<_> = node
                .parameters
                .iter()
                .map(|own| type_at(own.type_id))
                .collect();
            let path: Vec<_> = path.split("::").collect();
            // `Option<&T>` and `Option<&mut T>` each have a `cloned`.
            let mut answers = record.0.items_at(&path).into_iter().map(|item| {
                let mut inputs = inputs.clone();
                let has_self = record.0.signature_of(item).receiver.is_some();
                let call = StdCall {
                    item,
                    of_trait: None,
                    args: Vec::new(),
                    receiver: has_self.then(|| inputs.remove(0)),
                    inputs,
                    output: node.return_type.map_or(Ty::Tuple(Vec::new()), type_at),
                };
                match impls.run_by_std(&site, &call).expect("an answer") {
                    Answer::All(runs) => (runs, Vec::new()),
                    Answer::AtLeast(more) => (more.found.clone(), more.gaps().to_vec()),
                }
            });
            let fitting = answers.find(|(_, gaps)| !gaps.contains(&Doubt::NothingFits));
            let (runs, gaps) = fitting.unwrap_or_else(|| panic!("{path:?}: nothing fits"));
            let names = names_of(&runs);
            let has = |start: &str, own: &str| {
                let name = format!("{start}{own}");
                names.contains(&name)
            };
            if ran[at].iter().all(|own| has("", own)) {
                let is_whole =
                    gaps.is_empty() && !names.iter().any(|name| name.starts_with("any "));
                match ran[at].is_empty() {
                    true => quiet += 1,
                    false => named.push((path.join("::"), is_whole)),
                }
            } else {
                let missed = |own: &&&str| !has("", own) && !has("any ", own);
                let missed: Vec<_> = ran[at].iter().filter(missed).collect();
                assert!(
                    missed.is_empty() || !gaps.is_empty(),
                    "{path:?}: {missed:?} ran"
                );
                open.push(path.join("::"));
            }
            let shown = shown(impls, &runs, &gaps);
            by_code.push((
                path.join("::"),
                in_code[&node.id].join(" | "),
                shown.clone(),
            ));
            found.push((path.join("::"), shown));
        }
        by_code.retain(|(_, code, by_types)| code != by_types);
        let others: Vec<_> = by_code.iter().map(|(path, ..)| &path[..]).collect();
        // Their code has more than this one call.
        let more_calls = [
            "std::thread::spawn",
            "std::sync::Arc::make_mut",
            "std::result::Result::unwrap",
        ];
        assert_eq!(others, more_calls, "{by_code:#?}");
        let expected: Vec<_> = CALLS
            .iter()
            .map(|(path, _, runs)| (path.to_string(), runs.to_string()))
            .collect();
        let differ: Vec<_> = found
            .iter()
            .zip(&expected)
            .filter(|(a, b)| a != b)
            .collect();
        assert!(differ.is_empty(), "{differ:#?}");
        // Named in the answer, with nothing open beside it or with more; and those of which only that is known that more can run.
        let (whole, more): (Vec<_>, Vec<_>) =
            named.into_iter().partition(|(_, is_whole)| *is_whole);
        println!("more: {more:?}, open: {open:?}");
        assert_eq!([whole.len(), more.len(), open.len(), quiet], [33, 0, 3, 19]);
    });
}
