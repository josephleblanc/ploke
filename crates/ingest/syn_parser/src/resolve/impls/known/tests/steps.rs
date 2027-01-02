//! Code of `std` asks for methods of the types that it is used with, and the types of a call answer. Judged by what rustc makes
//! for the same call: each function of ours in it has to be in the answer, and each one of `std` has to be one that was read.

use std::collections::{BTreeSet, HashMap};

use super::whole::WHOLE;
use super::*;
use crate::parser::bodies::{BodyOwnerId, UseKind};
use crate::parser::graph::GraphAccess;
use crate::resolve::type_resolution_v2::bodies::{
    BodyTargetId, How, LeadTo, resolve_types_and_bodies,
};

/// Each method has a name of its own, so that the name says what ran.
const OURS: &str = "#![allow(unused)]
    use std::{cmp::Ordering, collections::HashMap, hash::{Hash, Hasher}, ops::{Deref, DerefMut}};
    pub struct Own; pub struct Plain; #[derive(Clone, Copy)] pub struct Small; pub struct Part; pub struct Sum; pub struct Each;
    impl Clone for Own { fn clone(&self) -> Own { Own } }
    impl PartialEq for Own { fn eq(&self, _: &Own) -> bool { true } }
    impl Eq for Own {}
    impl PartialOrd for Own { fn partial_cmp(&self, _: &Own) -> Option<Ordering> { None } }
    impl Ord for Own { fn cmp(&self, _: &Own) -> Ordering { Ordering::Less } }
    impl PartialEq<Own> for u16 { fn eq(&self, _: &Own) -> bool { true } }
    impl Hash for Own { fn hash<H: Hasher>(&self, _: &mut H) {} }
    impl Hasher for Sum { fn finish(&self) -> u64 { 0 } fn write(&mut self, _: &[u8]) {} }
    impl Default for Own { fn default() -> Own { Own } }
    impl Drop for Own { fn drop(&mut self) {} }
    impl Deref for Own { type Target = Plain; fn deref(&self) -> &Plain { &Plain } }
    impl DerefMut for Own { fn deref_mut(&mut self) -> &mut Plain { loop {} } }
    impl From<u8> for Plain { fn from(_: u8) -> Plain { Plain } }
    impl Clone for Part { fn clone(&self) -> Part { Part } fn clone_from(&mut self, _: &Part) {} }
    impl PartialEq for Part { fn eq(&self, _: &Part) -> bool { true } fn ne(&self, _: &Part) -> bool { true } }
    impl Iterator for Each { type Item = Plain; fn next(&mut self) -> Option<Plain> { None } }
    pub trait Give<T> { fn give(&self, _: T) {} }
    impl Give<Own> for u16 { fn give(&self, _: Own) {} }
    impl<T> Give<Option<T>> for u16 { fn give(&self, _: Option<T>) {} }
    impl Give<u8> for u16 {}
    impl<T> Give<T> for Plain { fn give(&self, _: T) {} }
    pub fn named(_: Plain) -> u8 { 0 }
    pub fn given(_: &Plain) -> u8 { 0 }";

/// The methods in it by the type of the impl.
const WRITTEN: [(&str, &[&str]); 6] = [
    ("Each", &["next"]),
    (
        "Own",
        &[
            "clone",
            "eq",
            "partial_cmp",
            "cmp",
            "hash",
            "default",
            "drop",
            "deref",
            "deref_mut",
        ],
    ),
    ("Plain", &["from"]),
    ("Small", &["clone"]),
    ("Part", &["clone", "clone_from", "eq", "ne"]),
    ("Sum", &["finish", "write"]),
];

/// What one call of `std` runs.
#[derive(Debug)]
pub(super) struct Ran {
    /// The functions of ours by name.
    pub(super) ours: BTreeSet<String>,
    /// Those of `std` that were read.
    pub(super) of_std: BTreeSet<String>,
    /// What else can run.
    pub(super) open: Vec<String>,
}

fn ran_with_std(code: &str) -> Ran {
    ran_with(code, &WHOLE)
}

/// The same, read with `record`: the real `std` or one of a few items.
pub(super) fn ran_with(code: &str, record: &Arc<StdRecord>) -> Ran {
    let folder = tempfile::tempdir().expect("a folder");
    std::fs::create_dir(folder.path().join("src")).expect("a folder");
    let manifest = "[package]\nname = \"ask\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
    std::fs::write(folder.path().join("Cargo.toml"), manifest).expect("a file");
    std::fs::write(folder.path().join("src/lib.rs"), format!("{OURS}\n{code}")).expect("a file");
    let mut output = try_run_phases_and_merge(folder.path()).expect("a package");
    let mut graph = output.extract_merged_graph().expect("a graph");
    let trees = output.extract_module_trees();
    read_with(&mut graph, record);
    let (_, all) = resolve_types_and_bodies(&graph, &trees).expect("the code");
    let of_impls = graph.impls().iter().flat_map(|node| &node.methods);
    let mut names: HashMap<_, _> = of_impls.map(|own| (own.id, own.name.clone())).collect();
    // Which `give` it is: that of the trait, or one of the impls in the order of the text.
    let of_traits = graph.traits().iter().flat_map(|node| &node.methods);
    names.extend(of_traits.map(|own| (own.id, "give0".to_string())));
    let of_impls = graph.impls().iter().flat_map(|node| &node.methods);
    let gives = of_impls.filter(|own| own.name == "give");
    for (number, own) in gives.enumerate() {
        names.insert(own.id, format!("give{}", number + 1));
    }
    let asked = graph.functions().iter().find(|own| own.name == "a");
    let asked = BodyOwnerId::from(asked.expect("the function").id);
    let mut ran = Ran {
        ours: BTreeSet::new(),
        of_std: BTreeSet::new(),
        open: Vec::new(),
    };
    let mut bodies = all.bodies.iter();
    let body = bodies.find(|body| body.owner == asked).expect("its code");
    for one in &body.uses {
        let runs = [
            UseKind::Call,
            UseKind::MethodCall,
            UseKind::Value,
            UseKind::Operator,
            UseKind::Deref,
            UseKind::Drop,
        ];
        if !runs.contains(&one.kind) {
            continue;
        }
        let leads = match &one.leads {
            Answer::All(leads) => leads,
            Answer::AtLeast(some) => {
                ran.open.push(format!("{:?}: {:?}", one.kind, some.gaps()));
                &some.found
            }
        };
        for lead in leads {
            match (&lead.to, lead.how) {
                (LeadTo::Item(BodyTargetId::Method(id)), _) => {
                    ran.ours.insert(names[id].clone());
                }
                (LeadTo::Item(BodyTargetId::Function(_)), _) => {
                    ran.ours.insert("function".to_string());
                }
                (LeadTo::Item(BodyTargetId::Struct(_)), _) => {}
                (LeadTo::Outside(path), How::Quiet) => {
                    ran.of_std.insert(path.last().expect("a name").clone());
                }
                (LeadTo::Outside(path), _)
                    if path.last().is_some_and(|name| {
                        ["Some", "None", "Ok", "Err", "Less"].contains(&name.as_str())
                    }) => {}
                (to, how) => ran.open.push(format!("{how:?} {to:?}")),
            }
        }
    }
    ran
}

/// What rustc makes for `a`: the functions of ours, and those of `std`, each by its name.
fn made_by_rustc(code: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let folder = tempfile::tempdir().expect("a folder");
    let file = folder.path().join("main.rs");
    // Of a program only what `a` needs is made.
    let asked = code.replace("fn a", "#[unsafe(no_mangle)] pub fn a");
    std::fs::write(&file, format!("#![no_main]\n{OURS}\n{asked}")).expect("source");
    let output = std::process::Command::new("rustc")
        .args(["--edition=2024", "--crate-type=bin", "--crate-name=ask"])
        .args(["--emit=obj", "-Zprint-mono-items=yes"])
        .args(["-Zinline-mir=no", "-Copt-level=0"])
        .env("RUSTC_BOOTSTRAP", "1")
        .current_dir(folder.path())
        .arg(&file)
        .output()
        .expect("rustc runs");
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{code}\n{errors}");
    let text = String::from_utf8_lossy(&output.stdout);
    let (mut ours, mut of_std) = (BTreeSet::new(), BTreeSet::new());
    for line in text.lines() {
        let Some(item) = line.strip_prefix("MONO_ITEM fn ") else {
            continue;
        };
        let item = item.split(" @@ ").next().unwrap_or(item);
        // `std::ptr::drop_glue::<T> - shim(Some(T))`: what it calls has lines of its own.
        if item.contains(" - shim(") && !item.contains(" as std::clone::Clone>::clone - ") {
            continue;
        }
        // The name after the last `::` that is outside of `<..>` and `{..}`.
        let (mut depth, mut name, mut is_open) = (0, String::new(), true);
        let mut before = ' ';
        for letter in item.chars() {
            match letter {
                '<' | '{' | '(' => depth += 1,
                '>' if before == '-' => {}
                '>' | '}' | ')' => depth -= 1,
                ':' if depth == 0 => is_open = true,
                letter if depth == 0 => {
                    if std::mem::take(&mut is_open) {
                        name.clear();
                    }
                    name.push(letter);
                }
                _ => {}
            }
            before = letter;
        }
        let name = name.split(' ').next().unwrap_or_default().to_string();
        // `<Own as std::cmp::PartialEq>::ne` is that of the trait, as `Own` has none.
        let is_ours = WRITTEN.iter().any(|(of, names)| {
            item.starts_with(&format!("<{of} as ")) && names.contains(&&name[..])
        });
        // That one is of every type.
        let is_ours = is_ours && item != "<Plain as std::convert::From<Plain>>::from";
        // As rustc writes the impl of a trait of another package for a type of another one.
        let is_ours = is_ours || item == "<impl std::cmp::PartialEq<Own> for u16>::eq";
        let give = [
            " as Give<u8>",
            " as Give<Own>",
            " as Give<std::option::Option<",
        ];
        let give = match name == "give" {
            true if item.starts_with("<Plain") => Some(3),
            true => give.iter().position(|of| item.contains(of)),
            false => None,
        };
        if let Some(number) = give {
            ours.insert(format!("give{number}"));
            continue;
        }
        // ploke has what a `?` does with an `Option` or `Result` as a part of the language.
        let is_named = !(code.contains('?') && ["branch", "from_residual"].contains(&&name[..]));
        match () {
            _ if item == "a" || item.starts_with("a::") || name.is_empty() => {}
            _ if item == "named" || item == "given" => {
                ours.insert("function".to_string());
            }
            _ if is_ours => {
                ours.insert(name);
            }
            _ if !is_named => {}
            _ => {
                of_std.insert(name);
            }
        }
    }
    (ours, of_std)
}

/// A call of `std`, and the functions of ours that it can run if that is known. Of a value that the function moves away, the
/// `drop` counts too, as in code of our own.
#[rustfmt::skip]
const ANSWERED: &[(&str, &str)] = &[
    ("fn a(x: &Own) -> Own { x.clone() }", "clone"),
    // The argument says which impl for a type of `std` it is, of a trait of `std` or of ours. `std` can have none of these
    // (E0117), and no other package one that overlaps (E0119).
    ("fn a(x: u16, o: &Own) -> bool { x.eq(o) }", "eq"),
    ("fn a(x: u16, o: &&Own) -> bool { x.eq(*o) }", "eq"),
    ("fn a(x: &u16, o: &Own) -> bool { PartialEq::eq(x, o) }", "eq"),
    ("fn a(x: u16) { x.give(8u8) }", "give0"),
    ("fn a(x: &(u16, u8)) { x.0.give(8u8) }", "give0"),
    ("fn a(x: u16) { Give::give(&x, 8u8) }", "give0"),
    ("fn a(x: u16, o: Own) { x.give(o) }", "drop give1"),
    ("fn a(x: u16, o: Option<u8>) { x.give(o) }", "give2"),
    ("fn a(x: Plain) { x.give(8u8) }", "give3"),
    // `Some(x.clone())` can drop the value as far as ploke knows, in code of our own and in that of `std`.
    (
        "fn a(x: &Option<Own>) -> Option<Own> { match x { Some(x) => Some(x.clone()), None => None } }",
        "clone drop",
    ),
    (
        "fn a(x: &Option<Own>) -> Option<Own> { x.clone() }",
        "clone drop",
    ),
    (
        "fn a(x: &Result<u8, Own>) -> Result<u8, Own> { x.clone() }",
        "clone drop",
    ),
    // A method by the bound of a parameter: through one layer or more, of one parameter or of two.
    (
        "fn a(x: &Option<Part>) -> Option<Part> { x.clone() }",
        "clone",
    ),
    (
        "fn a(x: &Option<Option<Own>>) -> Option<Option<Own>> { x.clone() }",
        "clone drop",
    ),
    (
        "fn a(x: &Result<u8, Part>) -> Result<u8, Part> { x.clone() }",
        "clone",
    ),
    (
        "fn a(x: &Result<Small, Part>) -> Result<Small, Part> { x.clone() }",
        "clone",
    ),
    (
        "fn a(x: &Option<(u8, Part)>) -> Option<(u8, Part)> { x.clone() }",
        "clone",
    ),
    ("fn a(x: &Option<u8>) -> Option<u8> { x.clone() }", ""),
    // That of `&T`, and not ours.
    (
        "fn a<'x>(x: &Option<&'x Own>) -> Option<&'x Own> { x.clone() }",
        "",
    ),
    // By each way to call it: as a method, by the trait, by the type, as a value, by an operator.
    (
        "fn a(x: &Option<Part>) -> Option<Part> { Clone::clone(x) }",
        "clone",
    ),
    (
        "fn a(x: &Option<Part>) -> Option<Part> { Option::clone(x) }",
        "clone",
    ),
    (
        "fn a(x: &Option<Part>) -> Option<Part> { <Option<Part> as Clone>::clone(x) }",
        "clone",
    ),
    (
        "fn a(x: &Option<Part>) -> Option<Part> { Some(x).map(Option::<Part>::clone).and(None) }",
        "clone",
    ),
    (
        "fn a(x: &Option<Part>, y: &Option<Part>) -> bool { x == y }",
        "eq",
    ),
    (
        "fn a(x: &Option<Part>, y: &Option<Part>) -> bool { x.eq(y) }",
        "eq",
    ),
    (
        "fn a(x: &Option<Own>, y: &Option<Own>) -> Ordering { x.cmp(y) }",
        "cmp",
    ),
    (
        "fn a(x: &Option<Own>, y: &Option<Own>) -> Option<Ordering> { x.partial_cmp(y) }",
        "partial_cmp",
    ),
    ("fn a() -> Option<Own> { Default::default() }", ""),
    ("fn a() -> Option<Own> { Option::default() }", ""),
    // A method that only the trait has, which calls one of ours, and one that our impl has itself.
    (
        "fn a(x: &Option<Part>, y: &Option<Part>) -> bool { x != y }",
        "eq",
    ),
    ("fn a(x: &Own, y: &Own) -> bool { x != y }", "eq"),
    ("fn a(x: &Part, y: &Part) -> bool { x != y }", "ne"),
    ("fn a(x: &&Part, y: &&Part) -> bool { x != y }", "ne"),
    ("fn a(x: &&Own, y: &&Own) -> bool { x == y }", "eq"),
    ("fn a(x: &Own) -> bool { PartialEq::eq(&x, &x) }", "eq"),
    (
        "fn a(x: &mut Option<Part>, y: &Option<Part>) { x.clone_from(y) }",
        "clone clone_from",
    ),
    // The drop of a parameter.
    (
        "fn a(x: Option<Own>, y: Option<u8>) -> Option<u8> { x.and(y) }",
        "drop",
    ),
    ("fn a(x: Result<u8, Own>) -> Option<u8> { x.ok() }", "drop"),
    (
        "fn a(x: Option<Plain>, y: Option<u8>) -> Option<u8> { x.and(y) }",
        "",
    ),
    // A call of a parameter: a closure, whose code is in `a`, and a function by its name.
    (
        "fn a(x: Option<Plain>) -> Option<u8> { x.map(|own| named(own)) }",
        "function",
    ),
    (
        "fn a(x: Option<Plain>) -> Option<u8> { x.map(named) }",
        "function",
    ),
    (
        "fn a(x: Option<Plain>) -> u8 { x.map_or(1, named) }",
        "function",
    ),
    (
        "fn a(x: Option<&Plain>) -> bool { x.is_some_and(|own| given(own) == 0) }",
        "function",
    ),
    (
        "fn a(x: Result<u8, Plain>) -> Result<u8, u8> { x.map_err(named) }",
        "function",
    ),
    (
        "fn a(x: Option<u8>) -> Option<Plain> { x.map(Plain::from) }",
        "from",
    ),
    // A function that `std` names as a value, and a closure of `std` is not read.
    (
        "fn a(x: Option<&Part>) -> Option<Part> { x.cloned() }",
        "clone",
    ),
    (
        "fn a(x: Option<&Small>) -> Option<Small> { x.copied() }",
        "",
    ),
    (
        "fn a(x: &Option<Own>) -> Option<&Plain> { x.as_deref() }",
        "deref",
    ),
    (
        "fn a(x: &mut Option<Own>) -> Option<&mut Plain> { x.as_deref_mut() }",
        "deref_mut",
    ),
    // A function without a receiver, and one that is chosen by what comes out.
    (
        "fn a(x: Option<Own>) -> Own { x.unwrap_or_default() }",
        "default drop",
    ),
    ("fn a(x: u8) -> Plain { x.into() }", "from"),
    // By the path of the trait, where the types come from all around: the cases of
    // `a_call_by_the_path_of_a_trait_of_std_is_that_of_our_impl`.
    ("fn a(x: u8) -> Plain { Into::into(x) }", "from"),
    ("fn a() -> Plain { From::from(Plain) }", ""),
    ("fn a(x: &Own) -> bool { PartialEq::ne(x, x) }", "eq"),
    ("fn a() -> bool { PartialEq::eq(&Some(Part), &None) }", "eq"),
    ("fn a() { Some(Plain).map(Plain::from); }", ""),
    // What asks nothing of the type.
    ("fn a(x: &Option<Own>) -> bool { x.is_some() }", ""),
    ("fn a(x: &Option<Own>) -> bool { x.is_none() }", ""),
    ("fn a(x: &Option<Own>) -> Option<&Own> { x.as_ref() }", ""),
    ("fn a(x: &Result<Own, u8>) -> bool { x.is_ok() }", ""),
    // The type comes later than the call.
    (
        "fn a(y: Option<Part>) { let mut x = None; let z = Clone::clone(&x); x = y; let _: &Option<Part> = &z; }",
        "clone",
    ),
    // More of each kind, for `Option` and `Result`.
    (
        "fn a(x: Option<Part>) -> Option<u8> { x.and_then(|own| if own == Part { None } else { Some(1) }) }",
        "eq",
    ),
    (
        "fn a(x: Option<Own>) -> Option<Own> { x.filter(|own| *own == Own) }",
        "drop eq",
    ),
    (
        "fn a(x: Option<Own>) -> Option<Own> { x.or_else(|| Some(Own)) }",
        "drop",
    ),
    (
        "fn a(x: Option<Own>) -> Result<Own, u8> { x.ok_or(1) }",
        "drop",
    ),
    (
        "fn a(x: Option<Own>, y: Option<u8>) -> Option<(Own, u8)> { x.zip(y) }",
        "drop",
    ),
    ("fn a(x: Option<Own>) -> Own { x.unwrap_or(Own) }", "drop"),
    (
        "fn a(x: Option<Own>) -> Own { x.unwrap_or_else(|| Own) }",
        "drop",
    ),
    (
        "fn a(x: Result<u8, Plain>) -> u8 { x.unwrap_or_else(named) }",
        "function",
    ),
    (
        "fn a(x: Option<Plain>) -> u8 { x.map_or_else(|| 1, |own| named(own)) }",
        "function",
    ),
    (
        "fn a(x: Result<&Part, u8>) -> Result<Part, u8> { x.cloned() }",
        "clone",
    ),
    // The closure that `cloned` makes holds nothing (`tests/closures.rs`): the value of ours is cloned, and the result may
    // be dropped.
    (
        "fn a(x: Result<&Own, u8>) -> Result<Own, u8> { x.cloned() }",
        "clone drop",
    ),
    (
        "fn a(x: Result<&mut Own, u8>) -> Result<Own, u8> { x.cloned() }",
        "clone drop",
    ),
    (
        "fn a(x: Option<Option<Part>>) -> Option<Part> { x.flatten() }",
        "",
    ),
    (
        "fn a(x: Option<u8>) -> Option<Plain> { Some(Plain::from(x?)) }",
        "from",
    ),
    (
        "fn a(x: Result<u8, u8>) -> Result<u8, Plain> { Ok(x?) }",
        "from",
    ),
    (
        "fn a(x: Result<u8, Own>) -> Result<u8, Own> { Ok(x?) }",
        "drop",
    ),
    // `&T`, `&mut T` and more of them.
    ("fn a(x: &&&Part, y: &&&Part) -> bool { x == y }", "eq"),
    ("fn a(x: &mut Part, y: &mut Part) -> bool { x == y }", "eq"),
    ("fn a(x: &&Own, y: &&Own) -> Ordering { x.cmp(y) }", "cmp"),
    ("fn a(x: &&Own, h: &mut Sum) { x.hash(h) }", "hash"),
    (
        "fn a(x: &mut Own, h: &mut Sum) { Hash::hash(&x, h) }",
        "hash",
    ),
    ("fn a<'x>(x: &&'x Own) -> &'x Own { x.clone() }", ""),
    // Methods that only the trait has, and a hasher of ours.
    ("fn a(x: u8, h: &mut Sum) { x.hash(h) }", "write"),
    ("fn a(x: u16, y: &Own) -> bool { x.ne(y) }", "eq"),
    ("fn a(x: &mut u8, y: &u8) { x.clone_from(y) }", ""),
    // `Ordering`.
    ("fn a(x: Ordering) -> Ordering { x.reverse() }", ""),
    (
        "fn a(x: Ordering, y: &Own) -> Ordering { x.then(y.cmp(y)) }",
        "cmp",
    ),
    (
        "fn a(x: Ordering) -> Ordering { x.then_with(|| { named(Plain); Ordering::Less }) }",
        "function",
    ),
    // Iterators, whose fields and ways to make them are private, around one of ours.
    (
        "fn a(x: Option<Plain>) { let y = x.into_iter().map(|own| named(own)); }",
        "function",
    ),
    (
        "fn a() -> Option<u8> { Each.map(|own| named(own)).next() }",
        "function next",
    ),
    (
        "fn a() -> Option<u8> { Each.map(named).next() }",
        "function next",
    ),
    (
        "fn a() { for own in Each { named(own); } }",
        "function next",
    ),
    ("fn a() { for own in Each.map(named) {} }", "function next"),
    (
        "fn a() -> u8 { Each.fold(0, |_, own| named(own)) }",
        "function next",
    ),
    // What a tuple has: rustc makes its `clone`, and `std` has the code of the others.
    ("fn a(x: &(u8, Part)) -> (u8, Part) { x.clone() }", "clone"),
    (
        "fn a(x: &((Part, u8), u8)) -> ((Part, u8), u8) { Clone::clone(x) }",
        "clone",
    ),
    (
        "fn a(x: &(Part, u8), y: &(Part, u8)) -> bool { x == y }",
        "eq",
    ),
    (
        "fn a(x: &(Part, u8), y: &(Part, u8)) -> bool { x != y }",
        "ne",
    ),
    (
        "fn a(x: &(Own, Own), y: &(Own, Own)) -> Ordering { x.cmp(y) }",
        "cmp",
    ),
    ("fn a() -> (Own, u8) { Default::default() }", "default drop"),
    ("fn a(x: &(Own, Own), h: &mut Sum) { x.hash(h) }", "hash"),
    (
        "fn a(x: Option<(Part, Small)>, y: &Option<(Part, Small)>) -> Option<(Part, Small)> { y.clone() }",
        "clone",
    ),
];

/// Calls that stay as they are, as something in them is not known.
const OPEN: &[&str] = &[
    // Only the caller of `a` knows the type.
    "fn a<T: Clone>(x: &Option<T>) -> Option<T> { x.clone() }",
    "fn a<T: PartialEq>(x: &Option<T>, y: &Option<T>) -> bool { x == y }",
    "fn a<T>(x: Option<T>, y: Option<u8>) -> Option<u8> { x.and(y) }",
    "fn a<F: FnOnce(Plain) -> u8>(x: Option<Plain>, f: F) -> Option<u8> { x.map(f) }",
    // ploke does not know whether the closure keeps `y` or a reference to it, so nothing of its type.
    "fn a(x: Ordering, y: &Own) -> Ordering { x.then_with(|| y.cmp(y)) }",
    // Only the value knows the code.
    "fn a(x: Option<Plain>, f: fn(Plain) -> u8) -> Option<u8> { x.map(f) }",
    "fn a(x: Option<Plain>, f: Box<dyn FnOnce(Plain) -> u8>) -> Option<u8> { x.map(f) }",
    "fn a(x: Option<Plain>, f: &dyn Fn(Plain) -> u8) -> Option<u8> { x.map(f) }",
    "fn a(x: Option<Box<dyn Fn()>>, y: Option<u8>) -> Option<u8> { x.and(y) }",
    // It can panic.
    "fn a(x: Option<u8>) -> u8 { x.unwrap() }",
    "fn a(x: Result<u8, Own>) -> u8 where Own: std::fmt::Debug { x.unwrap() }",
    // It has an `unsafe` block, or calls something that has one.
    "fn a(x: &mut Option<Own>) -> Option<Own> { x.take() }",
    "fn a(x: &mut Option<Own>) -> Option<Own> { x.replace(Own) }",
    "fn a(x: &mut Option<Own>) -> &mut Own { x.get_or_insert(Own) }",
    "fn a(x: &mut Own, y: &mut Own) { std::mem::swap(x, y) }",
    // An intrinsic: `discriminant_value` in `Ordering::is_lt`, which the trait's own `lt` asks, and `max` asks that.
    "fn a(x: Ordering) -> bool { x.is_eq() }",
    "fn a(x: &Own, y: &Own) -> bool { x < y }",
    "fn a(x: &&Own, y: &&Own) -> bool { x < y }",
    "fn a(x: Own, y: Own) -> Own { x.max(y) }",
    "fn a(x: Own, y: Own) -> Own { std::cmp::min(x, y) }",
    "fn a(x: Option<Own>, y: Option<Own>) -> Option<Own> { x.max(y) }",
    "fn a(x: &Option<u8>, y: &Option<u8>) -> Ordering { x.cmp(y) }",
    "fn a(x: &Option<u8>, h: &mut Sum) { x.hash(h) }",
    "fn a(x: &Option<Own>, h: &mut Sum) { x.hash(h) }",
    // `default fn`, for which another impl of `std` can have its own.
    "fn a(x: &[Part; 2]) -> [Part; 2] { x.clone() }",
    "fn a() -> Option<(Plain, Plain)> { Each.zip(Each).next() }",
    // It allocates.
    "fn a(x: &Option<String>) -> Option<String> { x.clone() }",
    "fn a(x: &Option<Vec<Own>>) -> Option<Vec<Own>> { x.clone() }",
    // The `next` of an iterator of `std`, which takes the value out of an `Option` with `unsafe`.
    "fn a(x: Option<Plain>) -> Option<u8> { x.into_iter().map(|own| named(own)).next() }",
    "fn a(x: &Option<Part>) -> Option<Part> { x.iter().cloned().next() }",
    "fn a(x: Option<Plain>) { for own in x { named(own); } }",
    "fn a(x: Option<Part>, y: Option<Part>) -> bool { x.into_iter().eq(y) }",
    // A function inside of its code, such as `fn check` in `find`.
    "fn a() { Each.for_each(|own| { named(own); }) }",
    "fn a() -> Option<Plain> { Each.by_ref().last() }",
    "fn a() -> Option<Plain> { Each.find(|own| given(own) == 0) }",
    "fn a() -> bool { Each.any(|own| named(own) == 0) }",
    // `unsafe` too, and a loop that counts.
    "fn a(x: &[Part], y: &[Part]) -> bool { x == y }",
];

#[test]
#[ignore = "needs the component `rust-src` of the toolchain"]
fn the_types_of_a_call_answer_what_std_asks() {
    let mut wrong = Vec::new();
    for (code, expected) in ANSWERED {
        let ran = ran_with_std(code);
        let (ours, of_std) = made_by_rustc(code);
        let found: Vec<_> = ran.ours.iter().map(String::as_str).collect();
        if found.join(" ") != *expected || !ran.open.is_empty() {
            wrong.push(format!("{code}\n  found {found:?}, open {:?}", ran.open));
        }
        let (missed, not_read) = (
            ours.difference(&ran.ours).collect::<Vec<_>>(),
            of_std.difference(&ran.of_std).collect::<Vec<_>>(),
        );
        if !missed.is_empty() || !not_read.is_empty() {
            let word = format!("rustc makes {missed:?} of ours and {not_read:?} of `std`");
            wrong.push(format!("{code}\n  {word}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
#[ignore = "needs the component `rust-src` of the toolchain"]
fn a_question_without_an_answer_leaves_the_call_open() {
    let is_open = |code: &&&str| !ran_with_std(code).open.is_empty();
    let clear: Vec<_> = OPEN.iter().filter(|code| !is_open(code)).collect();
    assert!(clear.is_empty(), "{clear:#?}");
}
