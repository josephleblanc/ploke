//! What a closure that the code of `std` makes does with what it holds. rustc: a closure is dropped as the tuple of what it
//! took from around it (`open_drop`, `compiler/rustc_mir_transform/src/elaborate_drop.rs`; `NeedsDropTypes::next`,
//! `compiler/rustc_ty_utils/src/needs_drop.rs`), wherever it is dropped, and a part that is only a reference drops nothing.
//! A function that is named as a value holds nothing.
//!
//! So the steps of a function of `std` say what its closure holds when they hand it on, and the function that drops it asks
//! the caller for the drop of each of that. In the real `std` the functions that do this (`Option::get_or_insert`, which hands
//! a closure holding `T` to `get_or_insert_with`) have steps that are kept for a caller: see `whole.rs` and, for the
//! programs, `xtask`.
//!
//! Each side of the rule is a module of the small `core`, with `fn case`. [`steps`] gives the steps of the named functions
//! of each, as text. [`leads`] gives what one call of ours leads to when it goes through such a module.

use std::sync::Arc;

use super::super::super::ty::Arg;
use super::super::{Code, StdRecord, Step, StepArg};
use super::steps::{Ran, ran_with};
use super::*;

/// What the cases can use: a value that is moved into the closure, one that is only looked at, a type that holds a `T`, and
/// the functions of `std` that the closures are handed to.
const AROUND: &str = "
    pub fn taken<T>(_: T) -> u8 { 0 }
    pub fn look<T>(_: &T) -> u8 { 0 }
    pub fn look_mut<T>(_: &mut T) -> u8 { 0 }
    pub struct Hold<T> { pub x: T }
    /// Drops what it is given, without calling it.
    pub fn dropped<F>(f: F) {}
    pub fn called_once<F: FnOnce() -> u8>(f: F) -> u8 { f() }
    pub fn called_twice<F: FnMut() -> u8>(mut f: F) -> u8 { f(); f(); 0 }
    pub fn eight() -> u8 { 8 }
";

/// A case: what a module of the small `core` says after [`AROUND`], and the functions whose steps are asked. The first is
/// `case`.
type Case<'a> = (&'a str, &'a [&'a str]);

/// The record of the small `std` with `core` in place of its own.
fn record_with(core: &str) -> Arc<StdRecord> {
    let packages = PACKAGES.map(|(package, own)| match package {
        "core" => (package, core),
        _ => (package, own),
    });
    let packages: Vec<_> = packages.iter().map(|(name, text)| (*name, *text)).collect();
    let (_folder, source) = small(&packages);
    record_of(&source)
}

/// The steps of the asked functions of each case, sorted, as text. `None` for a function that is not read.
fn steps(cases: &[Case<'_>], record: &Arc<StdRecord>) -> Vec<Vec<(String, Option<Vec<String>>)>> {
    let mut found = Vec::new();
    with_code(("2021", record), "", &[], |impls, _, _| {
        let known = impls.links.known;
        let text = |ty: &Ty| impls.text(ty);
        fn shown_arg(text: &dyn Fn(&Ty) -> String, arg: &StepArg) -> String {
            match arg {
                StepArg::Is(Arg::Type(ty)) => text(ty),
                StepArg::Is(Arg::Const(value)) => format!("{value:?}"),
                StepArg::Is(Arg::Open(_)) => "?".to_string(),
                StepArg::Function => "fn".to_string(),
                StepArg::Closure(held) => format!(
                    "closure([{}])",
                    held.iter()
                        .map(|arg| shown_arg(text, arg))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            }
        }
        for (at, (_, asked)) in cases.iter().enumerate() {
            let mut one = Vec::new();
            for name in *asked {
                let wanted = format!("case{at}::{name}");
                let (_, _, own) = known
                    .std()
                    .functions
                    .iter()
                    .find(|(_, path, _)| *path == wanted)
                    .unwrap_or_else(|| panic!("no function `{wanted}`"));
                one.push((
                    (*name).to_string(),
                    match &own.code {
                        Code::Steps(steps) => {
                            let mut lines: Vec<_> = steps
                                .iter()
                                .map(|step| match step {
                                    Step::Call(item, args) => format!(
                                        "Call({}, [{}])",
                                        known.text_of_item(*item, &text),
                                        args.iter()
                                            .map(|arg| shown_arg(&text, arg))
                                            .collect::<Vec<_>>()
                                            .join(", ")
                                    ),
                                    Step::Value(ty) => format!("Value({})", text(ty)),
                                    Step::Drop(ty) => format!("Drop({})", text(ty)),
                                    Step::DropGiven(ty) => format!("DropGiven({})", text(ty)),
                                })
                                .collect();
                            lines.sort();
                            Some(lines)
                        }
                        Code::NotRead | Code::None => None,
                    },
                ));
            }
            found.push(one);
        }
    });
    found
}

/// The sides of the rule, each as a case: what a function of `std` hands on, and what it asks the caller for.
fn sides() -> Vec<Vec<(String, Option<Vec<String>>)>> {
    let cases: &[Case<'_>] = &[
        // ---- By value ----
        // `move`, and dropped uncalled by the function that it is handed to.
        (
            "pub fn case<T>(t: T) { dropped(move || taken(t)); }",
            &["case"],
        ),
        // Without `move`: `taken(t)` moves `t`, so rustc takes it by value too.
        ("pub fn case<T>(t: T) { dropped(|| taken(t)); }", &["case"]),
        // ---- By reference ----
        ("pub fn case<T>(t: &T) { dropped(|| look(t)); }", &["case"]),
        // `move` of a reference moves the reference.
        (
            "pub fn case<T>(t: &T) { dropped(move || look(t)); }",
            &["case"],
        ),
        // ---- Called ----
        // Once: `FnOnce`. The callee calls it, and can drop it uncalled.
        (
            "pub fn case<T>(t: T) { called_once(move || taken(t)); }",
            &["case", "called_once"],
        ),
        // Several times: `FnMut`, holding a unique reference.
        (
            "pub fn case<T>(t: &mut T) { called_twice(|| look_mut(t)); }",
            &["case", "called_twice"],
        ),
        // Several times: borrowing only, through a shared reference.
        (
            "pub fn case<T>(t: &T) { called_twice(|| look(t)); }",
            &["case"],
        ),
        // ---- One closure inside another ----
        (
            "pub fn case<T>(t: T) { dropped(move || dropped(move || taken(t))); }",
            &["case"],
        ),
        // ---- What it holds ----
        // A closure of the caller.
        (
            "pub fn case<T, F: FnOnce() -> u8>(t: T, f: F) { dropped(move || { taken(t); f() }); }",
            &["case"],
        ),
        // A function pointer.
        (
            "pub fn case(f: fn() -> u8) { dropped(move || f()); }",
            &["case"],
        ),
        // A type that holds a `T`.
        (
            "pub fn case<T>(t: T) { let h = Hold { x: t }; dropped(move || taken(h)); }",
            &["case"],
        ),
        // A number, and nothing.
        ("pub fn case(n: u8) { dropped(move || n); }", &["case"]),
        ("pub fn case() { dropped(|| 0); }", &["case"]),
        // ---- Given back ----
        (
            "pub fn case<T>(t: T) -> impl FnOnce() -> u8 { move || { taken(t); 0 } }",
            &["case"],
        ),
        // ---- A function handed on by name: it holds nothing ----
        ("pub fn case() { dropped(eight); }", &["case"]),
        // ---- Not read ----
        // An `async` block keeps more than what it takes, and is not read.
        (
            "pub fn case<T>(t: T) { dropped(async move { taken(t) }); }",
            &["case"],
        ),
    ];
    let modules = cases
        .iter()
        .enumerate()
        .map(|(at, (code, _))| format!("\npub mod case{at} {{ {AROUND} {code} }}"));
    let core = format!(
        "{}\nextern crate self as core;{}",
        include_str!("../small/core.rs"),
        modules.collect::<String>()
    );
    steps(cases, &record_with(&core))
}

#[test]
fn a_closure_of_std_hands_on_what_it_holds() {
    let sorted = |lines: &[&str]| {
        Some(
            lines
                .iter()
                .map(|line| line.to_string())
                .collect::<Vec<_>>(),
        )
    };
    let case = |lines: &[&str]| vec![("case".to_string(), sorted(lines))];
    let both = |a: &[&str], name: &str, b: &[&str]| {
        vec![
            ("case".to_string(), sorted(a)),
            (name.to_string(), sorted(b)),
        ]
    };
    assert_eq!(
        sides(),
        [
            case(&[
                "Call(core::case0::dropped, [closure([T])])",
                "Call(core::case0::taken, [T])",
                "Drop(T)"
            ]),
            case(&[
                "Call(core::case1::dropped, [closure([T])])",
                "Call(core::case1::taken, [T])",
                "Drop(T)"
            ]),
            case(&[
                "Call(core::case2::dropped, [closure([&T])])",
                "Call(core::case2::look, [T])"
            ]),
            case(&[
                "Call(core::case3::dropped, [closure([&T])])",
                "Call(core::case3::look, [T])"
            ]),
            // The callee can drop it uncalled, and asks the caller for that.
            both(
                &[
                    "Call(core::case4::called_once, [closure([T])])",
                    "Call(core::case4::taken, [T])",
                    "Drop(T)"
                ],
                "called_once",
                &["Drop(F)", "Value(F)"],
            ),
            both(
                &[
                    "Call(core::case5::called_twice, [closure([&mut T])])",
                    "Call(core::case5::look_mut, [T])"
                ],
                "called_twice",
                &["Drop(F)", "Value(F)"],
            ),
            case(&[
                "Call(core::case6::called_twice, [closure([&T])])",
                "Call(core::case6::look, [T])"
            ]),
            case(&[
                "Call(core::case7::dropped, [closure([T])])",
                "Call(core::case7::taken, [T])",
                "Drop(T)"
            ]),
            case(&[
                "Call(core::case8::dropped, [closure([T, F])])",
                "Call(core::case8::taken, [T])",
                "Drop(F)",
                "Drop(T)",
                "Value(F)",
            ]),
            case(&[
                "Call(core::case9::dropped, [closure([fn() -> u8])])",
                "Value(fn() -> u8)",
            ]),
            case(&[
                "Call(core::case10::dropped, [closure([core::case10::Hold<T>])])",
                "Call(core::case10::taken, [core::case10::Hold<T>])",
                "Drop(T)",
                "Drop(core::case10::Hold<T>)",
            ]),
            case(&["Call(core::case11::dropped, [closure([u8])])"]),
            case(&["Call(core::case12::dropped, [closure([])])"]),
            case(&["Call(core::case13::taken, [T])", "Drop(T)", "DropGiven(T)"]),
            case(&[
                "Call(core::case14::dropped, [fn])",
                "Call(core::case14::eight, [])"
            ]),
            vec![("case".to_string(), None)],
        ],
        "in order: by value, without `move`, by reference, `move` of a reference, called once, `FnMut` with a unique \
         reference, several times borrowing only, nested, a closure of the caller, a function pointer, a type that holds a \
         `T`, a number, nothing, given back, by name, `async`"
    );
}

/// The modules of the small `core` that our code calls into: a function that makes a closure and hands it on, for each
/// side, and `Option::get_or_insert` as the real `std` has it.
const MODULES: &[(&str, &str)] = &[
    ("by_value", "pub fn go<T>(t: T) { dropped(move || taken(t)); }"),
    ("by_reference", "pub fn go<T>(t: &T) { dropped(|| look(t)); }"),
    ("holds", "pub fn go<T>(t: T) { let h = Hold { x: t }; dropped(move || taken(h)); }"),
    ("nested", "pub fn go<T>(t: T) { dropped(move || dropped(move || taken(t))); }"),
    ("ours", "pub fn go<F: FnOnce() -> u8>(f: F) { dropped(move || f()); }"),
    ("by_name", "pub fn go() { dropped(eight); }"),
    ("called", "pub fn go<T>(t: T) { called_once(move || taken(t)); }"),
    ("async_block", "pub fn go<T>(t: T) { dropped(async move { taken(t) }); }"),
    (
        "get_or_insert",
        "impl<T> crate::option::Option<T> {
            pub fn get_or_insert(&mut self, value: T) -> &mut T { self.get_or_insert_with(|| value) }
            pub fn get_or_insert_with<F: FnOnce() -> T>(&mut self, f: F) -> &mut T {
                if let None = self { *self = Some(f()); }
                match self { Some(v) => v, None => loop {} }
            }
        }",
    ),
];

/// The record of the small `std` with the modules of [`MODULES`] in `core`.
fn record() -> Arc<StdRecord> {
    let modules = MODULES
        .iter()
        .map(|(name, code)| format!("\npub mod {name} {{ {AROUND} {code} }}"));
    let core = format!(
        "{}\nextern crate self as core;{}",
        include_str!("../small/core.rs"),
        modules.collect::<String>()
    );
    record_with(&core)
}

/// What the call of ours in `code` leads to, read with the small `std`.
fn leads(code: &str) -> Ran {
    static RECORD: LazyLock<Arc<StdRecord>> = LazyLock::new(record);
    ran_with(code, &RECORD)
}

#[test]
fn the_function_that_drops_the_closure_drops_what_it_holds() {
    // By value: the `Drop` of `Own` is among what the call runs, through the closure that `go` makes: `taken` drops nothing
    // that it is given in the small `core`, and `dropped` is asked for what the closure holds.
    let found = leads("use core::by_value;\nfn a(x: Own) { by_value::go(x); }");
    assert_eq!(found.ours.iter().collect::<Vec<_>>(), ["drop"]);
    assert!(found.open.is_empty(), "{:?}", found.open);
    assert_eq!(
        found.of_std.iter().collect::<Vec<_>>(),
        ["dropped", "go", "taken"]
    );
    // By reference: nothing of ours is dropped, and the call is read to the end.
    let found = leads("use core::by_reference;\nfn a(x: &Own) { by_reference::go(x); }");
    assert!(found.ours.is_empty(), "{:?}", found.ours);
    assert!(found.open.is_empty(), "{:?}", found.open);
    assert_eq!(
        found.of_std.iter().collect::<Vec<_>>(),
        ["dropped", "go", "look"]
    );
    // One closure inside another: the same.
    let found = leads("use core::nested;\nfn a(x: Own) { nested::go(x); }");
    assert_eq!(found.ours.iter().collect::<Vec<_>>(), ["drop"]);
    assert!(found.open.is_empty(), "{:?}", found.open);
    // A type that holds a `T`: its field is dropped too.
    let found = leads("use core::holds;\nfn a(x: Own) { holds::go(x); }");
    assert_eq!(found.ours.iter().collect::<Vec<_>>(), ["drop"]);
    assert!(found.open.is_empty(), "{:?}", found.open);
    // A function of ours: it is dropped uncalled, as a function holds nothing. That it is named as a value counts as
    // everywhere, so it is not cleared; the drop asks for nothing. (A closure of ours that calls a function of ours
    // cannot be read with the small `std`: see `whole.rs`.)
    let found = leads(
        "use core::ours;\nfn entered() -> u8 { named(Plain) }\nfn a() { ours::go(entered); }",
    );
    assert_eq!(found.ours.iter().collect::<Vec<_>>(), ["function"]);
    assert!(found.open.is_empty(), "{:?}", found.open);
    let found = leads("use core::ours;\nfn a() { ours::go(|| 0); }");
    assert_eq!(
        (found.ours.len(), found.open.len()),
        (0, 0),
        "{:?} {:?}",
        found.ours,
        found.open
    );
    // By name: a function holds nothing, and nothing of ours runs.
    let found = leads("use core::by_name;\nfn a() { by_name::go(); }");
    assert!(found.ours.is_empty(), "{:?}", found.ours);
    assert!(found.open.is_empty(), "{:?}", found.open);
    // Called once: the callee can still drop it uncalled, as far as the steps say.
    let found = leads("use core::called;\nfn a(x: Own) { called::go(x); }");
    assert_eq!(found.ours.iter().collect::<Vec<_>>(), ["drop"]);
    assert!(found.open.is_empty(), "{:?}", found.open);
    // An `async` block of `std` is not read: the call stays open.
    let found = leads("use core::async_block;\nfn a(x: Own) { async_block::go(x); }");
    assert!(!found.open.is_empty(), "{found:?}");
    // `get_or_insert` as the real `std` has it: the value of ours is in the closure that `get_or_insert` makes, and
    // `get_or_insert_with` drops it uncalled or calls it.
    let found = leads(
        "use core::get_or_insert;\nfn a(x: &mut Option<Own>) -> &mut Own { x.get_or_insert(Own) }",
    );
    assert_eq!(found.ours.iter().collect::<Vec<_>>(), ["drop"]);
    assert!(found.open.is_empty(), "{:?}", found.open);
    assert!(
        found.of_std.contains("get_or_insert_with"),
        "{:?}",
        found.of_std
    );
}
