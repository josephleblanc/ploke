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
        if items.methods.iter().any(|own| own.code == Code::Quiet) {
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
