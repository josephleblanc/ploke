//! Macros that are named by a path or brought by a `use`, and those that must not be found.

use super::macro_calls::{functions, made, makes, names, outcomes, parse};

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

/// In edition 2015 the path of a `use` starts at the root, that of a call does not. So `use m` never means a
/// macro of the text above it.
#[test]
fn the_paths_of_edition_2015_start_at_the_root() {
    let lib = format!(
        "mod names {{ {}pub use m as k; }}\nmod a {{ use names::k; k! {{}} mod b {{ ::names::k! {{}} ::m! {{}} }} }}\n{}",
        makes("m", "from_text"),
        exported("m", "from_root")
    );
    let expected = ["crate::a::b::from_root", "crate::a::from_root"];
    let lib = lib.replace("::m! {}", "mod c { ::m! {} }");
    let expected = [&expected[..], &["crate::a::b::c::from_root"]].concat();
    finds("2015", &[("lib.rs", &lib)], &expected);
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
        "unlisted::m: NotFound",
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
    let expected = [
        "main.rs crate::main",
        "shared.rs crate::shared::from_lib",
        "shared.rs crate::shared::from_main",
    ];
    assert_eq!(made(&files), names(&expected));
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

/// All calls are expanded, and these are the functions they make: module and name.
#[track_caller]
fn finds(edition: &str, files: &[(&str, &str)], expected: &[&str]) {
    let graph = parse(edition, files).expect("parses");
    assert_eq!(gaps(edition, files), Vec::<String>::new());
    let found = functions(&graph).into_iter();
    let found = found.map(|name| name.split_once(' ').expect("a file").1.to_string());
    let mut found: Vec<_> = found.filter(|name| name != "crate::main").collect();
    let mut expected: Vec<_> = expected.iter().map(|name| name.to_string()).collect();
    found.sort();
    expected.sort();
    assert_eq!(found, expected);
}

/// What a glob gives, those see that see both the glob and the name. In each case the other `m` or `b` is there,
/// but not for the caller.
#[test]
fn a_glob_gives_only_what_the_caller_can_see() {
    let right = "mod c { macro_rules! m { () => { fn right() {} } } pub(crate) use m; }\n";
    let cases = [
        "mod a { mod inner { macro_rules! m { () => { fn wrong() {} } } pub(super) use m; } pub use inner::*; }\n\
         mod user { use crate::a::*; use crate::c::*; m! {} }\n",
        // `super::super::a` is `a`, and `user` is not in it.
        "mod a { pub mod b { macro_rules! m { () => { fn wrong() {} } } pub(in super::super::a) use m; } pub use b::*; }\n\
         mod user { use crate::a::*; use crate::c::*; m! {} }\n",
        // The glob is private to `a`, the name is not.
        "mod a { mod inner { macro_rules! m { () => { fn wrong() {} } } pub(crate) use m; } use inner::*; }\n\
         mod user { use crate::a::*; use crate::c::*; m! {} }\n",
    ];
    for case in cases {
        finds(
            "2021",
            &[("lib.rs", &format!("{case}{right}"))],
            &["crate::user::right"],
        );
    }
    let modules = "mod a { mod b { macro_rules! m { () => { fn wrong() {} } } pub(crate) use m; } }\n\
         mod c { pub mod b { macro_rules! m { () => { fn right() {} } } pub(crate) use m; } }\n\
         mod user { use crate::a::*; use crate::c::*; b::m! {} }\n";
    finds("2021", &[("lib.rs", modules)], &["crate::user::right"]);
    // `macros::m` is only for the library.
    let lib = "mod macros { macro_rules! m { () => { fn wrong() {} } } pub(crate) use m; }\npub use macros::*;\n";
    let main = format!("{right}use calls::*;\nuse c::*;\nm! {{}}\nfn main() {{}}\n");
    finds(
        "2021",
        &[("lib.rs", lib), ("main.rs", &main)],
        &["crate::right"],
    );
}

#[test]
fn a_module_that_the_caller_cannot_see_is_no_way() {
    let lib = "mod a { mod b { macro_rules! m { () => { fn made() {} } } pub(crate) use m; } }\nmod user { crate::a::b::m! {} }\n";
    let expected = ["crate::a::b::m: NotFound"];
    assert_eq!(gaps("2021", &[("lib.rs", lib)]), expected);
    let lib = lib.replace("mod b", "pub(in self::super) mod b");
    finds("2021", &[("lib.rs", &lib)], &["crate::user::made"]);
}

/// The first `x` of `use x::x;` comes by the glob beside it, as a line does not help to find what itself means. rustc ran such
/// programs, `p05_own_name_*` in tests/rustc_reach/fool.txt.
#[test]
fn the_own_name_of_a_use_can_start_its_path() {
    let made = makes("m", "made");
    let inner =
        format!("pub mod y {{ pub mod x {{ {made}pub(crate) use m; pub fn x() {{}} }} }}\n");
    let uses = [
        "use x::x;\nuse y::*;\nx::m! {}\n",
        "use {x::{x, x as z}, y::*};\nx::m! {}\n",
        "mod k { pub use crate::y::*; }\nuse x::x;\nuse k::*;\nx::m! {}\n",
    ];
    for uses in uses {
        finds(
            "2021",
            &[("lib.rs", &format!("{inner}{uses}"))],
            &["crate::made", "crate::y::x::x"],
        );
    }
    let whole =
        format!("{inner}mod i {{ use crate::i::x::x; pub use crate::y::*; }}\ni::x::m! {{}}\n");
    finds(
        "2021",
        &[("lib.rs", &whole)],
        &["crate::made", "crate::y::x::x"],
    );
}

/// rustc refuses these ("cannot determine resolution"). Here the search has to end, without an answer.
#[test]
fn lines_that_need_each_other_end_the_search() {
    let made = makes("m", "made");
    let inner = |more: &str| {
        format!(
            "pub mod y {{ pub mod x {{ {made}pub(crate) use m; pub fn x() {{}} {more} }} }}\nuse x::x;\nuse y::*;\n"
        )
    };
    let libs = [
        inner("pub use std::clone::Clone as D; #[derive(crate::x::D)] struct S;"),
        inner("#[crate::x::other] struct S;"),
        inner("pub use super::super::*;"),
        format!(
            "pub mod y {{ pub mod a {{ pub fn b() {{}} pub fn a() {{}} }} pub mod b {{ {made}pub(crate) use m; \
             pub fn a() {{}} pub fn b() {{}} }} }}\nuse a::b;\nuse b::a;\nuse y::*;\n"
        ),
    ];
    for lib in libs {
        for call in ["x::m! {}", "crate::x::x::m! {}", "b::m! {}", "a::m! {}"] {
            parse("2021", &[("lib.rs", &format!("{lib}{call}\n"))]).expect("parses");
        }
    }
}

/// Cargo builds the library without `cfg(test)` for all others, also for the tests of the package.
#[test]
fn others_see_the_library_without_its_tests() {
    let both = "#[cfg(test)] #[macro_export] macro_rules! m { () => { fn wrong() {} } }\n\
                #[cfg(not(test))] #[macro_export] macro_rules! m { () => { fn right() {} } }\n";
    let one = "#[cfg(not(test))] #[macro_export] macro_rules! m { () => { fn right() {} } }\n";
    for lib in [both, one] {
        finds(
            "2021",
            &[("lib.rs", lib), ("../tests/t.rs", "calls::m! {}\n")],
            &["crate::right"],
        );
        let main = "#[cfg(test)] mod tests { calls::m! {} }\nfn main() {}\n";
        finds(
            "2021",
            &[("lib.rs", lib), ("main.rs", main)],
            &["crate::tests::right"],
        );
    }
}

#[test]
fn a_name_can_mean_one_thing_in_tests_and_another_without() {
    let lib = "mod a { #[cfg(test)] macro_rules! m { () => { fn for_tests() {} } }\n\
               #[cfg(not(test))] macro_rules! m { () => { fn without() {} } }\npub(crate) use m; }\n\
               #[cfg(test)] mod user { crate::a::m! {} }\nmod other { crate::a::m! {} }\n";
    finds(
        "2021",
        &[("lib.rs", lib)],
        &["crate::user::for_tests", "crate::other::without"],
    );
    let lib = "mod real { macro_rules! m { () => { fn made() {} } } pub(crate) use m; }\n\
               #[cfg(test)] mod x {}\n#[cfg(not(test))] use real as x;\nx::m! {}\n";
    finds("2021", &[("lib.rs", lib)], &["crate::made"]);
}

#[test]
fn a_module_can_have_any_name() {
    let module = "{ macro_rules! m { () => { fn made() {} } } pub(crate) use m; }\n";
    let cases = [
        (
            format!("mod r#type {module}mod b {{ crate::r#type::m! {{}} }}\n"),
            "crate::b::made",
        ),
        (
            format!("mod a {module}mod b {{ use crate::a::{{self as q}}; q::m! {{}} }}\n"),
            "crate::b::made",
        ),
        // The standard library has a crate `test`, but it needs an `extern crate`.
        (
            format!(
                "macro_rules! as_is {{ ($($t:tt)*) => {{ $($t)* }} }}\nas_is! {{ mod test {module} }}\ntest::m! {{}}\n"
            ),
            "crate::made",
        ),
    ];
    for (lib, expected) in cases {
        finds("2021", &[("lib.rs", &lib)], &[expected]);
    }
}

/// `inner!` that stands in `outer` is that of the library, the one in the argument is that of the caller.
#[test]
fn local_inner_macros_are_those_in_the_definition() {
    let lib = "#[macro_export(local_inner_macros)]\nmacro_rules! outer { ($($t:tt)*) => { inner! {} $($t)* } }\n\
               #[macro_export]\nmacro_rules! inner { () => { fn from_lib() {} } }\n";
    let main = "macro_rules! inner { () => { fn from_main() {} } }\ncalls::outer! { inner! {} }\nfn main() {}\n";
    let files = [("lib.rs", lib), ("main.rs", main)];
    finds("2021", &files, &["crate::from_lib", "crate::from_main"]);
}

#[test]
fn each_part_of_a_use_can_start_with_its_own_crate() {
    let lib = "#[macro_export]\nmacro_rules! outer { () => { mod x { use {super::own, $crate::inner as i}; i! {} own! {} } } }\n\
               #[macro_export]\nmacro_rules! inner { () => { fn from_lib() {} } }\n";
    let main = "macro_rules! own { () => { fn own() {} } }\nuse own;\ncalls::outer! {}\n\
                #[macro_export]\nmacro_rules! inner { () => { fn from_main() {} } }\nfn main() {}\n";
    let files = [("lib.rs", lib), ("main.rs", main)];
    finds("2021", &files, &["crate::x::from_lib", "crate::x::own"]);
}

/// Both files wait: one for a macro that nobody has, the other for one that the first makes after that.
#[test]
fn the_names_of_files_do_not_matter() {
    let lib = "#[macro_export]\nmacro_rules! as_is { ($($t:tt)*) => { $($t)* } }\nmod a;\nmod z;\n";
    let makes = "absent! {}\ncrate::as_is! { macro_rules! two { () => { fn two() {} } } pub(crate) use two; }\n";
    for (maker, caller) in [("a", "z"), ("z", "a")] {
        let (maker_file, caller_file) = (format!("{maker}.rs"), format!("{caller}.rs"));
        let calls = format!("crate::{maker}::two! {{}}\n");
        let files = [
            ("lib.rs", lib),
            (&*maker_file, makes),
            (&*caller_file, &*calls),
        ];
        let graph = parse("2021", &files).expect("parses");
        let expected = format!("{caller}.rs crate::{caller}::two");
        assert_eq!(functions(&graph), names(&[&*expected]));
        assert_eq!(gaps("2021", &files), ["absent: NotFound"]);
    }
}

/// An agent can leave a file like this between two edits. rustc refuses it, since `c` is not around the line.
#[test]
fn a_visibility_in_a_module_that_is_not_around_it_is_no_panic() {
    let lib = "mod a { pub mod b { pub mod c {} } }\nmacro_rules! m { () => { fn made() {} } }\npub(in crate::a::b::c) use m as n;\ncrate::n! {}\n";
    finds("2021", &[("lib.rs", lib)], &["crate::made"]);
}
