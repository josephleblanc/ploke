//! What a name in the code of `std` means, seen by which functions run nothing else.

use super::*;
use crate::resolve::impls::{known::Code, ty::TraitKey};

/// The items that a case can use, in each of the packages.
const AROUND: &str = "
    #[allow(unused)] use core::cmp::{Ordering, PartialOrd};
    #[allow(unused)] pub fn run() {}";

/// Each `(package, what stands beside it, body)` as the code of `partial_cmp` of a type of its own. Returns the numbers of those
/// whose code runs nothing else.
fn quiet_cases(cases: &[(&str, &str, &str)]) -> Vec<usize> {
    let core = include_str!("../small/core.rs");
    let (before, after) = core.split_once("pub mod cmp {").expect("the module");
    let core = format!(
        "{before}extern crate self as core;\npub mod cmp {{
            pub enum Ordering {{ Less, Equal, Greater }}
            pub trait PartialOrd<Rhs: ?Sized = Self> {{
                fn partial_cmp(&self, other: &Rhs) -> Option<Ordering>;
            }}{after}"
    );
    let packages = PACKAGES.map(|(package, text)| {
        let mut text = match package {
            "core" => core.clone(),
            _ => text.to_string(),
        };
        for (at, (of, beside, body)) in cases.iter().enumerate() {
            if *of == package {
                text += &format!(
                    "\npub mod case{at} {{ {AROUND} {beside}
                        pub struct Case{at};
                        impl PartialOrd for &Case{at} {{
                            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {{ {body} }}
                        }}
                    }}"
                );
            }
        }
        (package, text)
    });
    let packages: Vec<_> = packages
        .iter()
        .map(|(name, text)| (*name, &text[..]))
        .collect();
    let (_folder, source) = small(&packages);
    let record = record_of(&source);
    let known = record.0.std();
    let mut asked = 0;
    let mut quiet = Vec::new();
    for (def, items) in known.impls.iter().zip(known.items.iter()) {
        let (Some(TraitKey::Std(_)), Ty::Reference(_, inner)) =
            (def.of_trait.as_ref().map(|of| &of.key), &def.self_type)
        else {
            continue;
        };
        let Ty::Item(TypeKey::Std(id), _) = **inner else {
            continue;
        };
        let path = record.0.type_of(id).std_path();
        let Some((_, at)) = path.split_once("::Case") else {
            continue;
        };
        asked += 1;
        if items
            .methods
            .iter()
            .any(|own| own.code == Code::Steps(Vec::new()))
        {
            quiet.push(at.parse().expect("a number"));
        }
    }
    assert_eq!(asked, cases.len());
    quiet.sort();
    quiet
}

/// The prelude comes after all that a module has or imports: `Scope::StdLibPrelude` in `rustc_resolve/src/ident.rs`.
#[test]
fn a_name_of_the_prelude_is_the_item_of_the_source() {
    let less = "Some(Ordering::Less)";
    let quiet = [
        // By the prelude.
        ("core", "", less),
        ("core", "", "None"),
        ("core", "", "Option::Some(Ordering::Less)"),
        ("core", "", "let _ = Ok::<u8, u8>(0); None"),
        ("core", "", "let _ = Err::<u8, u8>(0); None"),
        // That of `core`, as the package has `no_std`
        ("alloc", "", less),
        ("alloc", "", "None"),
        ("std", "", less),
        ("std", "", "None"),
        // By the path of a library.
        ("core", "", "crate::option::Option::Some(Ordering::Less)"),
        ("core", "", "crate::option::Option::None"),
        ("core", "", "core::option::Option::Some(Ordering::Less)"),
        ("alloc", "", "core::option::Option::Some(Ordering::Less)"),
        ("std", "", "core::option::Option::None"),
        ("std", "", "crate::option::Option::Some(Ordering::Less)"),
        // By that of the prelude of an edition.
        (
            "core",
            "",
            "crate::prelude::rust_2015::Some(Ordering::Less)",
        ),
        ("core", "", "core::prelude::rust_2018::None"),
        (
            "alloc",
            "",
            "core::prelude::rust_2021::Some(Ordering::Less)",
        ),
        ("std", "", "crate::prelude::v1::Some(Ordering::Less)"),
        ("std", "", "crate::prelude::rust_2015::None"),
        ("std", "", "core::prelude::rust_2024::Some(Ordering::Less)"),
        // By a name of its own.
        (
            "core",
            "use core::option::Option::Some as Yes;",
            "Yes(Ordering::Less)",
        ),
        ("std", "use crate::prelude::v1::None as No;", "No"),
        // An own variant with the name.
        (
            "core",
            "pub enum Own { Some(u8) } use Own::Some;",
            "let _ = Some(0); None",
        ),
    ];
    let loud = "pub enum Own { Some(Loud) } pub struct Loud; \
        impl core::ops::Drop for Loud { fn drop(&mut self) { run() } }";
    let loud_by_name = format!("{loud} use Own::Some;");
    let function = "pub fn Some(x: Ordering) -> Option<Ordering> { run(); None }";
    let in_glob = format!("pub mod own {{ use super::*; {function} }} use own::*;");
    let in_import = format!("pub mod own {{ use super::*; {function} }} use own::Some;");
    let other = [
        // An own item with the name hides that of the prelude, and runs something.
        ("core", function, less),
        ("alloc", function, less),
        ("std", function, less),
        ("core", &in_glob[..], less),
        ("core", &in_import[..], less),
        ("core", &loud_by_name[..], "Some(Loud); None"),
        // Inside of the function too.
        (
            "core",
            "",
            "fn Some(x: Ordering) -> Option<Ordering> { run(); None } Some(Ordering::Less)",
        ),
        // No constructor.
        ("core", "", "run(); None"),
        ("std", "", "Some(Ordering::Less).map(|own| own)"),
    ];
    let cases = [&quiet[..], &other[..]].concat();
    assert_eq!(quiet_cases(&cases), (0..quiet.len()).collect::<Vec<_>>());
}

/// What `fn case` in a module of `core` can run, for each of `cases`: how many questions its code asks. `None` if something in
/// it is not known.
fn questions(cases: &[(&str, &str)]) -> Vec<Option<usize>> {
    let modules = cases.iter().enumerate().map(|(at, (_, code))| {
        format!(
            "\npub mod case{at} {{
                use core::{{marker::Sized, option::Option::{{self, *}}, clone::Clone, ops::*}};
                pub fn read() {{}} pub fn unread() {{ unsafe {{}} }}
                {code}
            }}"
        )
    });
    let text = modules.collect::<String>();
    let packages = PACKAGES.map(|(package, own)| match package {
        "core" => (package, format!("{own}\nextern crate self as core;{text}")),
        _ => (package, own.to_string()),
    });
    let packages: Vec<_> = packages
        .iter()
        .map(|(name, text)| (*name, &text[..]))
        .collect();
    let (_folder, source) = small(&packages);
    let record = record_of(&source);
    let functions = &record.0.std().functions;
    let steps = (0..cases.len()).map(|at| {
        let path = format!("case{at}::case");
        let own = functions.iter().find(|(_, own, _)| own.ends_with(&path));
        let (_, _, own) = own.unwrap_or_else(|| panic!("{:?} has no function", cases[at]));
        match &own.code {
            Code::Steps(steps) => Some(steps.len()),
            Code::NotRead | Code::None => None,
        }
    });
    steps.collect()
}

/// Each kind of expression is named. What it runs is a question to whoever calls the function, or the function is not read.
#[test]
fn each_kind_of_code_is_read_or_stays_open() {
    let cases = [
        // ---- Read, with the number of questions ----
        ("nothing", "pub fn case() {}", Some(0)),
        ("a literal", "pub fn case() -> u8 { 1 }", Some(0)),
        ("`if`", "pub fn case(x: bool) { if x { read() } }", Some(1)),
        (
            "`if let`",
            "pub fn case(x: Option<u8>) { if let Some(_) = x { read() } }",
            Some(1),
        ),
        (
            "`match`",
            "pub fn case(x: bool) -> u8 { match x { true => 1, false => 2 } }",
            Some(0),
        ),
        (
            "`&&`",
            "pub fn case(x: bool, y: bool) -> bool { x && y || !x }",
            Some(0),
        ),
        (
            "a struct",
            "pub struct Own { x: u8 } pub fn case() -> Own { Own { x: 1 } }",
            Some(0),
        ),
        (
            "a field",
            "pub struct Own { x: u8 } pub fn case(of: Own) -> u8 { of.x }",
            Some(0),
        ),
        (
            "an assignment",
            "pub struct Own { x: u8 } pub fn case(of: &mut Own) { of.x = 1; }",
            Some(0),
        ),
        ("`&` and `*`", "pub fn case(x: &u8) -> u8 { *&*x }", Some(0)),
        (
            "a cast",
            "pub fn case(x: u8) -> usize { x as usize }",
            Some(0),
        ),
        (
            "a tuple",
            "pub fn case(x: u8) -> (u8, u8) { (x, 1) }",
            Some(0),
        ),
        (
            "an array",
            "pub fn case(x: u8) -> [u8; 2] { [x, 1] }",
            Some(0),
        ),
        (
            "`return`",
            "pub fn case(x: u8) -> u8 { return x; }",
            Some(0),
        ),
        ("`==`", "pub fn case(x: u8) -> bool { x == 1 }", Some(0)),
        ("`<`", "pub fn case(x: u8) -> bool { x < 1 }", Some(0)),
        (
            "a block with a label",
            "pub fn case(x: bool) { 'a: { if x { break 'a; } } }",
            Some(0),
        ),
        (
            "`loop`",
            "pub fn case(x: bool) { loop { if x { break; } else { continue; } } }",
            Some(0),
        ),
        ("`while`", "pub fn case(x: bool) { while x {} }", Some(0)),
        (
            "`for`",
            "pub fn case<T: core::iter::Iterator<Item = u8>>(x: T) { for _ in x {} }",
            // `into_iter` and `next`, and the drops of `x` and of the iterator.
            Some(4),
        ),
        (
            "a macro of its own",
            "macro_rules! own { () => { read() } } pub fn case() { own!() }",
            Some(1),
        ),
        ("a call", "pub fn case() { read(); read(); }", Some(1)),
        (
            "itself",
            "pub fn case(x: bool) { if x { case(x) } }",
            Some(1),
        ),
        (
            "a function as a value",
            "pub fn case() { let f = read; f() }",
            Some(1),
        ),
        (
            "a closure, where its code stands",
            "pub fn case() { let f = || read(); f() }",
            Some(1),
        ),
        (
            "a method of a bound",
            "pub fn case<T: Clone>(x: &T) -> T { x.clone() }",
            // And the drop of what it gives, as far as anybody knows.
            Some(2),
        ),
        (
            "one as a value",
            "pub fn case<T: Clone>(x: Option<&T>) -> Option<T> { x.map(T::clone) }",
            Some(3),
        ),
        (
            "a parameter that is called",
            "pub fn case<F: FnOnce() -> u8>(f: F) -> u8 { f() }",
            Some(2),
        ),
        // A question that no caller can answer.
        ("a `fn` pointer", "pub fn case(f: fn()) { f() }", Some(1)),
        (
            "a parameter that is dropped",
            "pub fn case<T>(x: T) {}",
            Some(1),
        ),
        (
            "`impl Trait` in a parameter",
            "pub fn case(x: impl Clone) { x.clone(); }",
            Some(2),
        ),
        (
            "an impl of its own",
            "pub struct Own; impl Clone for Own { fn clone(&self) -> Own { Own } } \
             pub fn case(x: &Own) -> Own { x.clone() }",
            Some(1),
        ),
        (
            "a type without a trait",
            "pub struct Own; impl Own { fn of(&self) {} } pub fn case(x: &Own) { x.of() }",
            Some(1),
        ),
        // A guard of `match` is not read: `steps_of` finds something it does not know there, so a function of `std` with a
        // guard stays open. Not wrong, and a gap.
        (
            "a guard of `match`",
            "pub fn case(x: bool) -> u8 { match x { y if y => read(), _ => 0 } }",
            None,
        ),
        // A struct of `std` with a `T` in it is dropped as that `T`: one question for who gets it, beside the one for the
        // parameter, which may have been moved away.
        (
            "a struct of `std` with a `T`",
            "pub fn case<T>(t: T) -> Option<T> { Some(t) }",
            Some(2),
        ),
        // ---- Not read ----
        ("one that is not read", "pub fn case() { unread() }", None),
        (
            "one that calls one that is not read",
            "pub fn next() { unread() } pub fn case() { next() }",
            None,
        ),
        ("an `unsafe` block", "pub fn case() { unsafe {} }", None),
        ("an `unsafe fn`", "pub unsafe fn case() {}", None),
        ("an `async fn`", "pub async fn case() {}", None),
        ("a foreign ABI", "pub extern \"C\" fn case() {}", None),
        (
            "an intrinsic",
            "#[rustc_intrinsic] pub fn own(); pub fn case() { own() }",
            None,
        ),
        (
            "an `async` block",
            "pub fn case() { let _ = async {}; }",
            None,
        ),
        (
            "an `async` closure",
            "pub fn case() { let _ = async || {}; }",
            None,
        ),
        (
            "a `const` block",
            "pub fn case() -> u8 { const { 1 } }",
            None,
        ),
        (
            "a `try` block",
            "pub fn case() { let _: Option<u8> = try { 1 }; }",
            None,
        ),
        // These can panic.
        ("arithmetic", "pub fn case(x: u8) -> u8 { x + 1 }", None),
        ("`+=`", "pub fn case(mut x: u8) { x += 1; }", None),
        ("`-x`", "pub fn case(x: i8) -> i8 { -x }", None),
        (
            "an index",
            "pub fn case(x: [u8; 2], y: usize) -> u8 { x[y] }",
            None,
        ),
        (
            "`?`",
            "pub fn case(x: Option<u8>) -> Option<u8> { Some(x?) }",
            None,
        ),
        (
            "a repeated value",
            "pub fn case() -> [u8; 2] { [1; 2] }",
            None,
        ),
        ("a range", "pub fn case() -> Range<u8> { 1..2 }", None),
        (
            "a macro that nobody knows",
            "pub fn case() { asm!(\"\") }",
            None,
        ),
        (
            "an item in the code",
            "pub fn case() { fn own() {} own() }",
            None,
        ),
        (
            "a `dyn`",
            "pub trait Own { fn own(&self); } pub fn case(x: &dyn Own) { x.own() }",
            None,
        ),
        (
            "what becomes a `dyn`",
            "pub trait Own { fn own(&self) {} } impl Own for u8 {} \
             pub fn case<'a>(x: &'a u8) -> &'a dyn Own { x }",
            None,
        ),
        ("`naked`", "#[unsafe(naked)] pub fn case() {}", None),
        (
            "what rustc runs",
            "#[rustc_comptime] pub fn case() {}",
            None,
        ),
    ];
    let asked = cases.map(|(kind, code, _)| (kind, code));
    let found = questions(&asked);
    let found: Vec<_> = (asked.iter().zip(found))
        .map(|((kind, _), found)| (*kind, found))
        .collect();
    assert_eq!(found, cases.map(|(kind, _, expected)| (kind, expected)));
}
