//! One small package for each cause. `rustc` is what rustc must say about it, written by hand from
//! the source. The ignored test asks the installed rustc whether that is so.

use std::path::Path;

use tempfile::TempDir;

use super::cause::{Cause, Missing, Unexplained};
use super::origin::{Home, Maker};
use super::record::{Recorded, Recorder};
use super::{Comparison, Items, Ploke, ploke_items};

struct Package {
    /// Added to a manifest that has only the name, version and edition.
    manifest: &'static str,
    files: &'static [(&'static str, &'static str)],
    rustc: &'static str,
}

/// Neither macros nor conditions, so both sides must agree. The impls cover every form of type.
const PLAIN: Package = Package {
    manifest: "",
    files: &[(
        "src/lib.rs",
        r#"
        #![feature(negative_impls)]
        pub struct Lamp<T>(T);
        pub union Bits { a: u8 }
        enum Colour { Red }
        type Short = Lamp<u8>;
        const _: () = ();
        static COUNT: u8 = 0;
        macro_rules! local { () => {}; }
        trait Shape { const SIDES: u8; type Unit; fn area(&self) {} }
        impl<T> Lamp<T> { const WATTS: u8 = 1; fn glow(&self) {} }
        impl<T> Shape for Lamp<Vec<T>> { const SIDES: u8 = 1; type Unit = u8; fn area(&self) {} }
        impl Shape for &'static [(u8, Colour)] { const SIDES: u8 = 2; type Unit = u8; }
        impl !Send for Bits {}
        trait Seen {}
        impl<'a> Seen for dyn std::fmt::Debug + Send + 'a {}
        impl Seen for dyn for<'x> Fn(&'x u8) + 'static {}
        impl Seen for fn(u8, &str) -> *const [Lamp<u8>; 3] {}
        impl Seen for (<u8 as std::ops::Add>::Output,) {}
        extern "C" { fn outside(); static ERRNO: u8; }
        mod inner { pub fn deep() {} pub mod more { impl super::super::Colour { fn red() {} } } }
    "#,
    )],
    rustc: "= written
1 struct crate::Lamp
1 union crate::Bits
1 enum crate::Colour
1 type crate::Short
1 const crate::_
1 static crate::COUNT
1 macro crate::local
1 trait crate::Shape
1 assoc const crate::Shape::SIDES
1 assoc type crate::Shape::Unit
1 method crate::Shape::area
1 impl crate::<Lamp>
1 assoc const crate::<Lamp>::WATTS
1 method crate::<Lamp>::glow
1 impl crate::<Shape for Lamp>
1 assoc const crate::<Shape for Lamp>::SIDES
1 assoc type crate::<Shape for Lamp>::Unit
1 method crate::<Shape for Lamp>::area
1 impl crate::<Shape for &[(u8, Colour)]>
1 assoc const crate::<Shape for &[(u8, Colour)]>::SIDES
1 assoc type crate::<Shape for &[(u8, Colour)]>::Unit
1 impl crate::<!Send for Bits>
1 trait crate::Seen
1 impl crate::<Seen for dyn Debug + Send + 'a>
1 impl crate::<Seen for dyn for<'x> Fn + 'static>
1 impl crate::<Seen for fn(u8, &str) -> *[Lamp; _]>
1 impl crate::<Seen for (Output)>
1 fn crate::outside
1 static crate::ERRNO
1 mod crate::inner
1 fn crate::inner::deep
1 mod crate::inner::more
1 impl crate::inner::more::<Colour>
1 method crate::inner::more::<Colour>::red
",
};

/// `lamps` calls a helper. `wrap` only passes on what is written in the call, also a whole file.
const OWN_RULES: Package = Package {
    manifest: "",
    files: &[
        (
            "src/lib.rs",
            r#"
        macro_rules! helper { ($name:ident) => { pub struct $name; impl $name { fn on() {} } }; }
        macro_rules! lamps { ($($name:ident)*) => { $(helper!($name);)* }; }
        macro_rules! wrap { ($($item:item)*) => { $($item)* }; }
        lamps!(Red Blue);
        wrap! { #[derive(Clone)] pub struct Kept; mod room; helper!(Green); }
        fn written() {}
        "#,
        ),
        ("src/room.rs", "pub fn table() {}"),
    ],
    rustc: "= written
1 macro crate::helper
1 macro crate::lamps
1 macro crate::wrap
1 fn crate::written
= macro_rules crate::lamps
1 struct crate::Red
1 impl crate::<Red>
1 method crate::<Red>::on
1 struct crate::Blue
1 impl crate::<Blue>
1 method crate::<Blue>::on
= macro_rules crate::wrap
1 struct crate::Kept
1 mod crate::room
1 fn crate::room::table
= macro_rules crate::helper
1 struct crate::Green
1 impl crate::<Green>
1 method crate::<Green>::on
= derive Clone
1 impl crate::<Clone for Kept>
1 method crate::<Clone for Kept>::clone
",
};

/// The second call stands inside a macro of the package itself, and the other package's is the
/// one that ploke will learn later.
const PACKAGE_RULES: Package = Package {
    manifest: "[dependencies]\nshop = { path = \"shop\" }\n",
    files: &[
        (
            "src/lib.rs",
            "shop::sell! { Lamp }\n\
             macro_rules! wrap { ($($item:item)*) => { $($item)* }; }\n\
             wrap! { shop::sell! { Chair } }",
        ),
        (
            "shop/Cargo.toml",
            "[package]\nname = \"shop\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "shop/src/lib.rs",
            "#[macro_export] macro_rules! sell { ($name:ident) => { $crate::pack!($name); }; }\n\
             #[macro_export] macro_rules! pack { ($name:ident) => { pub struct $name; }; }",
        ),
    ],
    rustc: "= written
1 macro crate::wrap
= macro_rules shop::sell
1 struct crate::Lamp
1 struct crate::Chair
",
};

const STANDARD_RULES: Package = Package {
    manifest: "",
    files: &[(
        "src/lib.rs",
        "use std::cell::Cell;\nthread_local! { static LIT: Cell<bool> = Cell::new(false); }",
    )],
    rustc: "= macro_rules std::thread_local
1 const crate::LIT
",
};

const BUILT_IN: Package = Package {
    manifest: "",
    files: &[
        ("src/lib.rs", "include!(\"../more/part.rs\");"),
        ("more/part.rs", "pub fn part() {}"),
    ],
    rustc: "= built-in include
1 fn crate::part
",
};

/// `Clone` is written by hand for one type, so only the other one is derived. `StructuralPartialEq`
/// has no name that stable code could use.
const DERIVE: Package = Package {
    manifest: "",
    files: &[(
        "src/lib.rs",
        "#[derive(Clone, PartialEq)] pub struct Lamp<T>(T);\n\
         pub struct Chair;\n\
         impl Clone for Chair { fn clone(&self) -> Self { Chair } }",
    )],
    rustc: "= written
1 struct crate::Lamp
1 struct crate::Chair
1 impl crate::<Clone for Chair>
1 method crate::<Clone for Chair>::clone
= derive Clone
1 impl crate::<Clone for Lamp>
1 method crate::<Clone for Lamp>::clone
= derive PartialEq
1 impl crate::<PartialEq for Lamp>
1 method crate::<PartialEq for Lamp>::eq
= internal derive(PartialEq)
1 impl crate::<StructuralPartialEq for Lamp>
",
};

/// A derive, an attribute that adds a function, and a call. `kept` is only handed back, so ploke
/// has it.
const PROCEDURAL: Package = Package {
    manifest: "[dependencies]\nworks = { path = \"works\" }\n",
    files: &[
        (
            "src/lib.rs",
            "#[derive(works::Glow)] pub struct Lamp;\n\
             #[works::twice] pub fn kept() {}\n\
             works::make! {}",
        ),
        (
            "works/Cargo.toml",
            "[package]\nname = \"works\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
             [lib]\nproc-macro = true\n",
        ),
        (
            "works/src/lib.rs",
            r#"extern crate proc_macro;
            use proc_macro::TokenStream;
            #[proc_macro_derive(Glow)] pub fn glow(_: TokenStream) -> TokenStream {
                "impl Lamp { fn glow() {} }".parse().unwrap()
            }
            #[proc_macro_attribute] pub fn twice(_: TokenStream, item: TokenStream) -> TokenStream {
                let mut both: TokenStream = "pub fn added() {}".parse().unwrap();
                both.extend(item);
                both
            }
            #[proc_macro] pub fn make(_: TokenStream) -> TokenStream {
                "pub fn made() {}".parse().unwrap()
            }"#,
        ),
    ],
    rustc: "= written
1 struct crate::Lamp
1 fn crate::kept
= procedural works::Glow
1 impl crate::<Lamp>
1 method crate::<Lamp>::glow
= procedural works::twice
1 fn crate::added
= procedural works::make
1 fn crate::made
",
};

const GENERATED: Package = Package {
    manifest: "",
    files: &[
        (
            "src/lib.rs",
            "include!(concat!(env!(\"OUT_DIR\"), \"/made.rs\"));",
        ),
        (
            "build.rs",
            r#"fn main() {
                let folder = std::env::var("OUT_DIR").unwrap();
                std::fs::write(folder + "/made.rs", "pub mod made { pub fn part() {} }").unwrap();
            }"#,
        ),
    ],
    rustc: "= generated made.rs
1 mod crate::made
1 fn crate::made::part
",
};

/// Only what needs `lamp_on` is missing. A macro there is not the cause, since ploke would not
/// even look at the call. ploke has `mod state` from the other file.
const CONDITION: Package = Package {
    manifest: "",
    files: &[
        (
            "src/lib.rs",
            r#"
            #[cfg(all(unix, lamp_on))] mod lit { pub fn glow() {} #[derive(Clone)] pub struct Ray; }
            #[cfg_attr(lamp_on, path = "on.rs")] #[cfg_attr(not(lamp_on), path = "off.rs")] mod state;
            #[cfg(any(unix, lamp_on))] fn always() {}
            #[cfg(not(lamp_off))] fn kept() {}
            #[cfg(lamp_off)] fn nowhere() {}
            "#,
        ),
        ("src/on.rs", "pub fn on() {}"),
        ("src/off.rs", ""),
        (
            "build.rs",
            r#"fn main() { println!("cargo:rustc-cfg=lamp_on"); }"#,
        ),
    ],
    rustc: "= written
1 fn crate::always
1 fn crate::kept
= written | all(unix, lamp_on)
1 mod crate::lit
1 fn crate::lit::glow
1 struct crate::lit::Ray
= derive Clone | all(unix, lamp_on)
1 impl crate::lit::<Clone for Ray>
1 method crate::lit::<Clone for Ray>::clone
= written | lamp_on
1 mod crate::state
1 fn crate::state::on
",
};

fn write(package: &Package) -> TempDir {
    let folder = tempfile::tempdir().expect("temporary folder");
    let manifest = "[package]\nname = \"lamp\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    let manifest = format!("{manifest}{}", package.manifest);
    std::fs::write(folder.path().join("Cargo.toml"), manifest).expect("manifest");
    for (path, text) in package.files {
        let path = folder.path().join(path);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("folder");
        std::fs::write(path, text).expect("source");
    }
    folder
}

fn recorded(text: &str) -> Recorded {
    Recorded::parse(text).expect("a list")
}

fn ploke(folder: &Path) -> Ploke {
    ploke_items(folder).expect("ploke reads the package")
}

/// Checks that exactly these items are missing, each once, and that no other difference is found.
fn assert_causes(package: &Package, expected: &[(&str, Cause)]) {
    let comparison = Comparison::new(recorded(package.rustc), ploke(write(package).path()));
    let mut expected: Vec<_> = expected
        .iter()
        .map(|(item, cause)| Missing {
            item: item.to_string(),
            count: 1,
            cause: cause.clone(),
        })
        .collect();
    expected.sort_by(|a, b| a.item.cmp(&b.item));
    assert_eq!(comparison.missing, expected);
    assert_eq!(comparison.unexplained, []);
    assert_eq!(comparison.extra(), Items::new());
}

fn rules(home: Home, name: &str) -> Cause {
    let name = name.to_string();
    Cause::Maker(Maker::Rules { home, name })
}

fn derive(name: &str) -> Cause {
    let name = name.to_string();
    Cause::Maker(Maker::Derive { name })
}

#[test]
#[ignore = "needs the `rustc-dev` component of the installed compiler"]
fn rustc_agrees_with_the_lists() {
    let recorder = Recorder::build().expect("the driver compiles");
    for (name, package) in [
        ("plain", PLAIN),
        ("own rules", OWN_RULES),
        ("package rules", PACKAGE_RULES),
        ("standard rules", STANDARD_RULES),
        ("built in", BUILT_IN),
        ("derive", DERIVE),
        ("procedural", PROCEDURAL),
        ("generated", GENERATED),
        ("condition", CONDITION),
    ] {
        let from_rustc = recorder.record(write(&package).path());
        let from_rustc = from_rustc.unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(from_rustc, recorded(package.rustc), "{name}");
    }
}

#[test]
fn plain_source_has_no_differences() {
    assert_causes(&PLAIN, &[]);
}

#[test]
fn items_of_test_builds_are_left_out() {
    let folder = write(&PLAIN);
    let library = folder.path().join("src/lib.rs");
    let mut source = std::fs::read_to_string(&library).expect("source");
    source += "\n#[cfg(test)] mod tests;\n#[cfg(all(test, unix))] fn helper() {}\n\
               #[test] fn alone() {}\n\
               impl Colour { #[cfg(test)] fn only_tests() {} #[cfg(test)] const TESTS: u8 = 1; \
               #[cfg(windows)] fn nowhere() {} }\n";
    std::fs::write(library, source).expect("source");
    let tests = "mod nested { fn a() {} }\n#[test] fn b() {}\n";
    std::fs::write(folder.path().join("src/tests.rs"), tests).expect("tests");
    let program = "fn main() {}\nmod part { pub struct Program; }\n";
    std::fs::write(folder.path().join("src/main.rs"), program).expect("program");
    let rustc = format!("{}1 impl crate::<Colour>\n", PLAIN.rustc);
    let comparison = Comparison::new(recorded(&rustc), ploke(folder.path()));
    assert_eq!(comparison.missing, []);
    assert_eq!(comparison.unexplained, []);
    assert_eq!(comparison.extra(), Items::new());
}

#[test]
fn a_macro_of_the_package_is_named_by_its_call() {
    assert_causes(
        &OWN_RULES,
        &[
            ("struct crate::Red", rules(Home::Own, "lamps")),
            ("impl crate::<Red>", rules(Home::Own, "lamps")),
            ("method crate::<Red>::on", rules(Home::Own, "lamps")),
            ("struct crate::Blue", rules(Home::Own, "lamps")),
            ("impl crate::<Blue>", rules(Home::Own, "lamps")),
            ("method crate::<Blue>::on", rules(Home::Own, "lamps")),
            ("struct crate::Kept", rules(Home::Own, "wrap")),
            ("mod crate::room", rules(Home::Own, "wrap")),
            ("fn crate::room::table", rules(Home::Own, "wrap")),
            ("struct crate::Green", rules(Home::Own, "helper")),
            ("impl crate::<Green>", rules(Home::Own, "helper")),
            ("method crate::<Green>::on", rules(Home::Own, "helper")),
            ("impl crate::<Clone for Kept>", derive("Clone")),
            ("method crate::<Clone for Kept>::clone", derive("Clone")),
        ],
    );
}

#[test]
fn a_macro_of_another_package_is_named_with_its_package() {
    let sell = || rules(Home::Package("shop".to_string()), "sell");
    assert_causes(
        &PACKAGE_RULES,
        &[
            ("struct crate::Lamp", sell()),
            ("struct crate::Chair", sell()),
        ],
    );
}

#[test]
fn a_macro_of_the_standard_library_is_named() {
    let cause = rules(Home::Standard, "thread_local");
    assert_causes(&STANDARD_RULES, &[("const crate::LIT", cause)]);
}

#[test]
fn a_macro_built_into_the_compiler_is_named() {
    let name = "include".to_string();
    let cause = Cause::Maker(Maker::BuiltIn { name });
    assert_causes(&BUILT_IN, &[("fn crate::part", cause)]);
}

#[test]
fn a_derive_is_told_from_what_it_adds_for_the_compiler() {
    let writer = "derive(PartialEq)".to_string();
    let internal = Cause::Maker(Maker::Internal { writer });
    assert_causes(
        &DERIVE,
        &[
            ("impl crate::<Clone for Lamp>", derive("Clone")),
            ("method crate::<Clone for Lamp>::clone", derive("Clone")),
            ("impl crate::<PartialEq for Lamp>", derive("PartialEq")),
            (
                "method crate::<PartialEq for Lamp>::eq",
                derive("PartialEq"),
            ),
            ("impl crate::<StructuralPartialEq for Lamp>", internal),
        ],
    );
}

#[test]
fn a_procedural_macro_is_named_with_its_package() {
    let works = |name: &str| {
        Cause::Maker(Maker::Procedural {
            package: "works".to_string(),
            name: name.to_string(),
        })
    };
    assert_causes(
        &PROCEDURAL,
        &[
            ("impl crate::<Lamp>", works("Glow")),
            ("method crate::<Lamp>::glow", works("Glow")),
            ("fn crate::added", works("twice")),
            ("fn crate::made", works("make")),
        ],
    );
}

#[test]
fn a_file_of_the_build_script_is_named() {
    let made = || {
        Cause::Maker(Maker::Generated {
            file: "made.rs".to_string(),
        })
    };
    assert_causes(
        &GENERATED,
        &[
            ("mod crate::made", made()),
            ("fn crate::made::part", made()),
        ],
    );
}

#[test]
fn a_condition_of_the_build_script_comes_before_macros() {
    let on = |condition: &str| Cause::Condition(condition.to_string());
    assert_causes(
        &CONDITION,
        &[
            ("mod crate::lit", on("all(unix, lamp_on)")),
            ("fn crate::lit::glow", on("all(unix, lamp_on)")),
            ("struct crate::lit::Ray", on("all(unix, lamp_on)")),
            ("impl crate::lit::<Clone for Ray>", on("all(unix, lamp_on)")),
            (
                "method crate::lit::<Clone for Ray>::clone",
                on("all(unix, lamp_on)"),
            ),
            ("fn crate::state::on", on("lamp_on")),
        ],
    );
}

#[test]
fn a_missing_item_without_a_cause_is_an_error() {
    let text = format!("{}1 fn crate::inner::lost\n", PLAIN.rustc);
    let comparison = Comparison::new(recorded(&text), ploke(write(&PLAIN).path()));
    assert_eq!(comparison.missing, []);
    let item = "fn crate::inner::lost".to_string();
    let lost = Unexplained::Written { item, count: 1 };
    assert_eq!(comparison.unexplained, [lost]);
    let error = super::all_explained(vec![comparison.unexplained[0].to_string()]);
    let error = error.expect_err("an item without a cause").to_string();
    assert!(error.contains("1 fn crate::inner::lost"), "{error}");
}

/// ploke has one `deep`. If a macro and a derive had each written one, either could be missing.
#[test]
fn causes_that_cannot_be_told_apart_are_an_error() {
    let deep = "1 fn crate::inner::deep\n";
    let text = PLAIN.rustc.replace(deep, "");
    let text = format!("{text}= macro_rules crate::local\n{deep}= derive Clone\n{deep}");
    let comparison = Comparison::new(recorded(&text), ploke(write(&PLAIN).path()));
    assert_eq!(comparison.missing, []);
    let causes = vec![rules(Home::Own, "local"), derive("Clone")];
    let undecided = Unexplained::Undecided {
        item: "fn crate::inner::deep".to_string(),
        found: 1,
        causes,
    };
    assert_eq!(comparison.unexplained, [undecided]);
}

#[test]
fn a_list_is_read_as_it_is_written() {
    for package in [&PROCEDURAL, &CONDITION] {
        let list = recorded(package.rustc);
        assert_eq!(recorded(&list.to_string()), list);
    }
    let unknown = Recorded::parse("= conjured somewhere\n1 fn crate::a\n");
    let error = unknown.expect_err("no such origin").to_string();
    assert!(error.contains("conjured somewhere"), "{error}");
    Recorded::parse("1 fn crate::a\n").expect_err("an item without an origin");
}

#[test]
fn test_packages_are_removed_from_the_manifest() {
    let manifest = "[features]\ntest = [\"suite/all\", \"real/all\"]\n[dependencies]\nreal = \"1\"\n\
                    [dev-dependencies]\nsuite = \"1\"\n[target.'cfg(unix)'.dev-dependencies]\nother = \"1\"\n";
    let left = super::record::without_test_packages(manifest).unwrap();
    let left: toml::Table = left.parse().unwrap();
    assert_eq!(left["features"]["test"].as_array().unwrap().len(), 1);
    assert!(!left.contains_key("dev-dependencies"));
    assert!(left["target"]["cfg(unix)"].as_table().unwrap().is_empty());
}
