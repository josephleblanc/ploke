//! Macros that are named by a path or brought by a `use`, and those that must not be found.

use syn_parser::parser::nodes::CallOutcome;

use super::macro_calls::{functions, made_with, makes, names, outcomes, parse};

fn exported(name: &str, function: &str) -> String {
    format!("#[macro_export]\n{}", makes(name, function))
}

/// `name: reason` of each call that is not expanded.
fn gaps(edition: &str, files: &[(&str, &str)]) -> Vec<String> {
    let graph = parse(edition, files).expect("parses");
    let gaps = outcomes(&graph).into_iter();
    gaps.filter_map(|(name, gap)| Some(format!("{name}: {:?}", gap?)))
        .collect()
}

/// The order of the text does not matter for them, nor does the module.
#[test]
fn an_exported_macro_is_in_the_root_of_its_crate() {
    let lib = format!(
        "crate::late! {{}}\nmod a;\nmod b {{ {}mod c {{ super::super::late! {{}} self::super::super::deep! {{}} }} }}\n{}",
        exported("deep", "deep"),
        exported("late", "late"),
    );
    let files = [
        ("lib.rs", &*lib),
        ("a.rs", "crate::late! {}\ncrate::deep! {}\n"),
    ];
    for edition in ["2015", "2021"] {
        let graph = parse(edition, &files).expect("parses");
        let expected = [
            "a.rs crate::a::deep",
            "a.rs crate::a::late",
            "lib.rs crate::b::c::deep",
            "lib.rs crate::b::c::late",
            "lib.rs crate::late",
        ];
        assert_eq!(functions(&graph), names(&expected), "{edition}");
        assert!(outcomes(&graph).iter().all(|(_, gap)| gap.is_none()));
    }
}

/// `pub(crate) use m;` gives a macro of the text a path. This is how most crates share theirs.
#[test]
fn a_use_brings_a_macro() {
    let macros = format!(
        "{}pub(crate) use one;\n{}pub(crate) use two as second;\n{}pub use hidden;\nmod inner {{ {}pub(super) use three; }}\npub use inner::three as third;\n",
        makes("one", "one"),
        makes("two", "two"),
        exported("hidden", "hidden"),
        makes("three", "three"),
    );
    let files = [
        (
            "lib.rs",
            "mod user;\nmod globs;\nmod macros;\nuse crate::macros as short;\nshort::one! {}\n",
        ),
        ("macros.rs", &*macros),
        (
            "user.rs",
            "use crate::macros::{one as first, second, third};\nfirst! {}\nsecond! {}\nthird! {}\nmod late { use self::again as last; use crate::macros::one as again; last! {} }\n",
        ),
        (
            "globs.rs",
            "use crate::macros::*;\nsecond! {}\nmod deep { use super::*; third! {} }\n",
        ),
    ];
    let graph = parse("2021", &files).expect("parses");
    let expected = [
        "globs.rs crate::globs::deep::three",
        "globs.rs crate::globs::two",
        "lib.rs crate::one",
        "user.rs crate::user::late::one",
        "user.rs crate::user::one",
        "user.rs crate::user::three",
        "user.rs crate::user::two",
    ];
    let functions = functions(&graph);
    let gaps = outcomes(&graph);
    assert_eq!(functions, names(&expected), "{gaps:?}");
}

/// In edition 2015 the path of a `use` starts at the root, that of a call does not.
#[test]
fn the_paths_of_edition_2015_start_at_the_root() {
    let lib = format!(
        "mod macros {{ {}pub(crate) use m; }}\nmod a {{ use macros::m; m! {{}} mod b {{ ::macros::m! {{}} }} }}\n",
        makes("m", "made")
    );
    let graph = parse("2015", &[("lib.rs", &lib)]).expect("parses");
    let expected = ["lib.rs crate::a::b::made", "lib.rs crate::a::made"];
    assert_eq!(functions(&graph), names(&expected));
}

#[test]
fn what_rust_does_not_find_is_not_found() {
    let plain = makes("plain", "plain");
    let cases = [
        // Without `#[macro_export]` or a `use` it has no path.
        (
            format!("{plain}mod a {{ crate::plain! {{}} }}\n"),
            "crate::plain: NotFound",
        ),
        // It is private to `a`.
        (
            format!(
                "mod a {{ {plain}use plain as own; }}\nmod b {{ use crate::a::*; own! {{}} }}\n"
            ),
            "own: NotFound",
        ),
        // `use` in a block is only for the block.
        (
            format!(
                "{}const _: () = {{ use crate::out as short; short! {{}} }};\nshort! {{}}\n",
                exported("out", "out")
            ),
            "short: NotFound",
        ),
        // Two lines that lead to each other.
        (
            "mod a { pub use crate::b::m; }\nmod b { pub use crate::a::m; m! {} }\n".to_string(),
            "m: NotFound",
        ),
    ];
    for (lib, expected) in cases {
        assert_eq!(gaps("2021", &[("lib.rs", &lib)]), [expected], "{lib}");
    }
}

/// `$crate` is the crate of the definition, wherever the call stands.
#[test]
fn a_macro_of_the_library_calls_its_own_in_a_test_program() {
    let lib = "#[macro_export]\nmacro_rules! outer { ($n:ident) => { $crate::inner! { $n } mod uses { use $crate::inner as other; other! { deep } } } }\n\
               #[macro_export]\nmacro_rules! inner { ($n:ident) => { fn $n() {} } }\n";
    let test = "calls::outer! { by_path }\nmod m { use calls::outer as o; o! { by_use } }\n";
    let files = [("lib.rs", lib), ("../tests/t.rs", test)];
    let graph = parse("2021", &files).expect("parses");
    let expected = [
        "t.rs crate::by_path",
        "t.rs crate::m::by_use",
        "t.rs crate::m::uses::deep",
        "t.rs crate::uses::deep",
    ];
    assert_eq!(
        functions(&graph),
        names(&expected),
        "{:?}",
        outcomes(&graph)
    );
}

#[test]
fn a_crate_can_name_itself() {
    let lib = format!(
        "extern crate self as me;\n{}mod a {{ me::m! {{}} }}\n",
        exported("m", "made")
    );
    let graph = parse("2021", &[("lib.rs", &lib)]).expect("parses");
    assert_eq!(functions(&graph), names(&["lib.rs crate::a::made"]));
}

/// The name comes from a call in another file, which itself waits for a name.
#[test]
fn a_name_that_a_call_makes_is_found() {
    let files = [
        (
            "lib.rs",
            "mod a;\nmod b;\nmod c { crate::define! { macro_rules! last { () => { fn last() {} } } pub(crate) use last; } }\n#[macro_export]\nmacro_rules! define { ($($t:tt)*) => { $($t)* } }\n",
        ),
        ("a.rs", "crate::b::next! {}\n"),
        (
            "b.rs",
            "crate::define! { macro_rules! next { () => { crate::c::last! {} } } pub(crate) use next; }\n",
        ),
    ];
    let graph = parse("2021", &files).expect("parses");
    assert_eq!(
        functions(&graph),
        names(&["a.rs crate::a::last"]),
        "{:?}",
        outcomes(&graph)
    );
}

/// The first call is of no macro, and the file goes on after everything else is done.
#[test]
fn a_file_goes_on_without_a_name_that_does_not_come() {
    let files = [
        ("lib.rs", "mod a;\nmod b;\ncrate::b::two! {}\n"),
        (
            "a.rs",
            "absent! {}\nmacro_rules! one { () => { fn one() {} } }\npub(crate) use one;\n",
        ),
        (
            "b.rs",
            "crate::a::one! {}\nmacro_rules! two { () => { fn two() {} } }\npub(crate) use two;\nthread_local! {}\n",
        ),
    ];
    let graph = parse("2021", &files).expect("parses");
    let expected = ["b.rs crate::b::one", "lib.rs crate::two"];
    assert_eq!(functions(&graph), names(&expected));
    let expected = ["absent: NotFound", "thread_local: OtherPackage(\"std\")"];
    assert_eq!(gaps("2021", &files), expected);
}

#[test]
fn a_macro_of_another_package_says_so() {
    let lib = "use std::thread_local as tl;\ntl! {}\ncore::compile_error! {}\nunlisted::m! {}\n";
    let expected = [
        "core::compile_error: OtherPackage(\"core\")",
        "tl: OtherPackage(\"std\")",
        "unlisted::m: OtherPackage(\"unlisted\")",
    ];
    assert_eq!(gaps("2021", &[("lib.rs", lib)]), expected);
}

/// The program has another macro at the same path.
#[test]
fn a_path_can_mean_something_else_in_another_target() {
    let lib = format!("{}mod shared;\n", exported("m", "from_lib"));
    let main = format!(
        "{}mod shared;\nfn main() {{}}\n",
        exported("m", "from_main")
    );
    let files = [
        ("lib.rs", &*lib),
        ("main.rs", &main),
        ("shared.rs", "crate::m! {}\n"),
    ];
    let (functions, differs) = made_with(&files, CallOutcome::ExpandedForFirstMount);
    assert_eq!(differs, ["crate::m"]);
    let expected = ["main.rs crate::main", "shared.rs crate::shared::from_lib"];
    assert_eq!(functions, names(&expected));
}

/// The text above comes first, as in rustc.
#[test]
fn the_text_above_a_call_comes_before_a_use() {
    let lib = format!(
        "mod a {{ {}pub(crate) use m; }}\nmod b {{ {}mod c {{ m! {{}} }} }}\nmod d {{ use crate::a::*; m! {{}} }}\n",
        makes("m", "from_a"),
        makes("m", "from_text")
    );
    let graph = parse("2021", &[("lib.rs", &lib)]).expect("parses");
    let expected = ["lib.rs crate::b::c::from_text", "lib.rs crate::d::from_a"];
    assert_eq!(functions(&graph), names(&expected));
}

/// `lazy_static` and `bitflags` 1 are written like this, for crates of edition 2015.
#[test]
fn macro_use_on_an_extern_crate_brings_its_exported_macros() {
    let lib = "#[macro_export(local_inner_macros)]\nmacro_rules! outer { ($n:ident $($t:tt)*) => { inner! { $n } $($t)* } }\n\
               #[macro_export]\nmacro_rules! inner { ($n:ident) => { fn $n() {} } }\nmacro_rules! hidden { () => {} }\n";
    let all = "#[macro_use] extern crate calls;\nmod m { outer! { a } inner! { b } }\nhidden! {}\n";
    let one = "#[macro_use(outer)] extern crate calls;\nmacro_rules! own { () => { fn own() {} } }\nouter! { a own! {} }\ninner! { b }\n";
    let files = [
        ("lib.rs", lib),
        ("../tests/all.rs", all),
        ("../tests/one.rs", one),
    ];
    for edition in ["2015", "2021"] {
        let graph = parse(edition, &files).expect("parses");
        let expected = [
            "all.rs crate::m::a",
            "all.rs crate::m::b",
            "one.rs crate::a",
            "one.rs crate::own",
        ];
        assert_eq!(functions(&graph), names(&expected), "{edition}");
        let expected = ["hidden: NotFound", "inner: NotFound"];
        assert_eq!(gaps(edition, &files), expected, "{edition}");
    }
}
