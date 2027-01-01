//! What others see of a function under an attribute macro that is known: `KnownMacro::keeps_signature`.

use ploke_core::Answer;
use syn_parser::parser::bodies::UseKind;
use syn_parser::{KnownPackages, ParserOutput, parse_crate_with_packages};

use super::body_names::{pin, reports, uses_of_parsed};
use super::dependency_macros::write_files;

const TRACING: &str = "tracing-attributes 0.1.31";

/// Whether all method calls are certain in an app with this code. `tracing`: as in [`parsed`].
fn is_certain(tracing: &str, code: &str) -> bool {
    let output = parsed(tracing, code);
    let found = uses_of_parsed(&output, code, |kind| kind == UseKind::MethodCall);
    assert!(!found.is_empty(), "{code}");
    found.iter().all(|one| !one.contains('?'))
}

/// An app with this code. The macros are those of packages of crates.io, where `tracing` is the name and version of the one
/// with `instrument`.
fn parsed(tracing: &str, code: &str) -> ParserOutput {
    let dir = tempfile::tempdir().expect("a folder");
    let attributes = |names: &[&str]| {
        let one = |name: &&str| {
            format!("#[proc_macro_attribute] pub fn {name}(_: T, _: T) -> T {{ panic!() }}\n")
        };
        names.iter().map(one).collect::<String>()
    };
    let packages = [
        (tracing, attributes(&["instrument", "other"])),
        ("tokio-macros 2.7.0", attributes(&["main", "test"])),
        ("async-trait 0.1.88", attributes(&["async_trait"])),
        (
            "clap_derive 4.5.49",
            "#[proc_macro_derive(Parser)] pub fn parser(_: T) -> T { panic!() }\n\
             #[proc_macro_derive(Other)] pub fn other(_: T) -> T { panic!() }\n"
                .to_string(),
        ),
        (
            "serde_derive 1.0.228",
            "#[proc_macro_derive(Serialize, attributes(serde))] pub fn serialize(_: T) -> T { panic!() }\n\
             #[proc_macro_derive(Other)] pub fn other(_: T) -> T { panic!() }\n"
                .to_string(),
        ),
    ];
    let mut needs = Vec::new();
    let mut manifest = "app 2021\n[dependencies]\n".to_string();
    let mut lock = String::new();
    for (package, macros) in &packages {
        let (name, version) = package.split_once(' ').expect("a version");
        needs.push(format!("\"{name}\""));
        manifest += &format!("{name} = \"{version}\"\n");
        lock += &format!(
            "[[package]]\nname = \"{name}\"\nversion = \"{version}\"\n\
             source = \"registry+https://github.com/rust-lang/crates.io-index\"\n"
        );
        let folder = format!("home/registry/src/index.crates.io-1/{name}-{version}");
        let own = format!("{name}@{version} 2021\n[lib]\nproc-macro = true\n");
        let files = [
            (&*format!("{folder}/Cargo.toml"), &*own),
            (&*format!("{folder}/src/lib.rs"), macros),
            (&*format!("{folder}/.cargo-ok"), "{\"v\":1}"),
        ];
        write_files(dir.path(), &files);
    }
    let needs = needs.join(", ");
    let lock = format!(
        "version = 4\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [{needs}]\n{lock}"
    );
    let files = [
        ("app/Cargo.toml", &*manifest),
        ("app/Cargo.lock", &lock),
        ("app/src/lib.rs", code),
    ];
    write_files(dir.path(), &files);
    let app = dir.path().join("app");
    pin("1.101.0")(&app);
    let known = KnownPackages::in_home(dir.path().join("home"));
    parse_crate_with_packages(&app, &known).expect("parses")
}

/// `around` stands on a module, `places` on the five functions in it, and `rest` on the items around those.
fn app(around: &str, places: [&str; 5], rest: [&str; 3]) -> String {
    let [free, own, default, given, taken] = places;
    let [of_type, of_trait, of_impl] = rest;
    format!(
        "{around} pub mod all {{\n\
         pub struct Lamp;\n\
         pub struct Cup;\n\
         impl Cup {{ pub fn glow(&self) {{}} }}\n\
         {free} pub fn cup() -> Cup {{ Cup }}\n\
         {of_type} impl Lamp {{\n\
         {own} pub fn cup(&self) -> Cup {{ Cup }}\n\
         {taken} pub fn of<T: Clone>(self: Box<Self>, _: T) -> T {{ loop {{}} }}\n\
         }}\n\
         {of_trait} pub trait Give {{\n\
         {default} fn give(&self) -> Cup {{ Cup }}\n\
         fn more(&self) -> Cup;\n\
         }}\n\
         {of_impl} impl Give for Lamp {{\n\
         {given} fn more(&self) -> Cup {{ Cup }}\n\
         }}\n\
         }}\n\
         use all::*;\n\
         fn go(lamp: Lamp, other: Box<Lamp>) {{\n\
         cup().glow(); lamp.cup().glow(); lamp.give().glow(); lamp.more().glow(); other.of(1u8);\n\
         }}\n"
    )
}

/// The same attribute at each place alone: a free function, a method of a type, one that a trait gives, one of an impl of the
/// trait, and one with parameters.
fn at_each_place(tracing: &str, attribute: &str) -> Vec<bool> {
    let one = |at: usize| {
        let mut places = [""; 5];
        places[at] = attribute;
        is_certain(tracing, &app("", places, [""; 3]))
    };
    (0..5).map(one).collect()
}

/// `instrument` writes all but the code in the braces again as it was: `gen_function` in `expand.rs` of `tracing-attributes`.
/// `ploke-mbe/tests/all/known.rs` compares it with what rustc makes.
#[test]
fn a_function_under_instrument_is_what_is_written() {
    assert!(is_certain(TRACING, &app("", [""; 5], [""; 3])));
    for attribute in [
        "#[tracing_attributes::instrument]",
        "#[tracing_attributes::instrument(skip_all, fields(size = 1, name = %{ let a = 1; a }), err)]",
        "#[inline] #[tracing_attributes::instrument] #[allow(unused)]",
        "#[tracing_attributes::instrument] #[tracing_attributes::instrument]",
    ] {
        let found = at_each_place(TRACING, attribute);
        assert_eq!(found, [true; 5], "{attribute}");
    }
}

#[test]
fn a_function_under_another_attribute_is_open() {
    let instrument = "#[tracing_attributes::instrument]";
    for (tracing, attribute) in [
        // Another macro of the package, also beside the known one
        (TRACING, "#[tracing_attributes::other]"),
        (
            TRACING,
            "#[tracing_attributes::other] #[tracing_attributes::instrument]",
        ),
        (
            TRACING,
            "#[tracing_attributes::instrument] #[tracing_attributes::other]",
        ),
        // What the user writes in the brackets
        (
            TRACING,
            "#[tracing_attributes::instrument(fields(a = { impl Cup { fn glow(&self) {} } 1 }))]",
        ),
        // A version that was not compared
        ("tracing-attributes 0.1.30", instrument),
        ("tracing-attributes 0.1.32", instrument),
    ] {
        let found = at_each_place(tracing, attribute);
        assert_eq!(found, [false; 5], "{tracing}: {attribute}");
    }
}

/// These two are known, but write another signature. For the last two places that changes nothing: what the impl of a trait gives
/// is what the trait says, and there is no other `of` that the call could mean.
#[test]
fn a_known_attribute_that_changes_the_signature_leaves_it_open() {
    for attribute in ["#[tokio_macros::main]", "#[async_trait::async_trait]"] {
        let found = at_each_place(TRACING, attribute);
        assert_eq!(found[..3], [false; 3], "{attribute}");
    }
}

/// On anything but a function `instrument` is an error of rustc, so nothing is said about it. And what stands around the
/// function can still change it.
#[test]
fn instrument_says_nothing_about_what_is_around_the_function() {
    let instrument = "#[tracing_attributes::instrument]";
    let other = "#[tracing_attributes::other]";
    let is_certain =
        |around: &str, rest: [&str; 3]| is_certain(TRACING, &app(around, [instrument; 5], rest));
    assert!(is_certain("", [""; 3]));
    for around in [instrument, other] {
        assert!(!is_certain(around, [""; 3]), "{around}");
        assert!(!is_certain("", [around, "", ""]), "{around}");
        assert!(!is_certain("", ["", around, ""]), "{around}");
    }
    assert!(!is_certain("", ["", "", other]));
    assert!(!is_certain("", ["", "#[async_trait::async_trait]", ""]));
}

/// A trait that a macro makes in a function is in scope for the code beside it, as is one that it gives more items. One that is
/// known makes neither.
#[test]
fn a_known_macro_makes_no_trait_for_the_code_beside_it() {
    for (item, expected) in [
        ("struct Z;", true),
        (
            "#[derive(serde_derive::Serialize)] #[serde(default)] struct Z { #[serde(skip)] a: u8 }",
            true,
        ),
        ("#[tracing_attributes::instrument] fn z() {}", true),
        ("#[tokio_macros::main] async fn z() {}", true),
        (
            "#[async_trait::async_trait] trait Z { async fn z(&self); }",
            true,
        ),
        ("#[tracing_attributes::other] fn z() {}", false),
        (
            "trait Z { #[tracing_attributes::other] fn z(&self); }",
            false,
        ),
        ("#[derive(serde_derive::Other)] struct Z;", false),
        // Only nightly Rust has it, and nothing here says what it makes.
        ("#[derive_const(Clone)] struct Z;", false),
    ] {
        let code = format!(
            "pub struct Cup; pub trait Glow {{ fn glow(&self) {{}} }} impl Glow for Cup {{}}\n\
             fn go(cup: Cup) {{ {item} cup.glow(); }}\n"
        );
        assert_eq!(is_certain(TRACING, &code), expected, "{item}");
    }
}

/// A known derive makes impls of traits for the type that it is on, and nothing else: no method without a trait, no `Drop` and no
/// field. Which traits these are stays open. rustc 1.101.0 with clap 4.5.53 runs `Glow::glow` for the last call here, since the
/// derive writes `impl clap::Parser for Cup {}`, and `clap` is the module.
#[test]
fn a_known_derive_makes_no_method_without_a_trait() {
    let code = |derives: &str, call: &str| {
        format!(
            "#[derive({derives})] pub struct Cup {{ a: u8 }}\n\
             pub mod clap {{ pub use crate::Glow as Parser; }}\n\
             pub trait Glow {{ fn glow(&self) -> u8 {{ 1 }} }}\n\
             pub trait Calm {{ fn glow(&self) -> u8; }}\n\
             impl Calm for &Cup {{ fn glow(&self) -> u8 {{ 2 }} }}\n\
             pub trait Shade {{ fn shade(&self) -> u8; }}\n\
             impl Shade for Cup {{ fn shade(&self) -> u8 {{ 3 }} }}\n\
             fn go(cup: Cup) {{ {call}; }}\n"
        )
    };
    let (parser, other) = ("clap_derive::Parser", "clap_derive::Other");
    for (derives, call, expected) in [
        (parser, "cup.shade()", true),
        ("Debug, clap_derive::Parser", "cup.shade()", true),
        (other, "cup.shade()", false),
        (
            "clap_derive::Parser, clap_derive::Other",
            "cup.shade()",
            false,
        ),
        ("Debug", "(&cup).glow()", true),
        (parser, "(&cup).glow()", false),
    ] {
        let found = is_certain(TRACING, &code(derives, call));
        assert_eq!(found, expected, "{derives}: {call}");
    }
    // A drop that runs nothing is no use at all.
    for (derives, is_open) in [(parser, false), (other, true)] {
        let output = parsed(TRACING, &code(derives, "cup.shade()"));
        let reports = reports(&output);
        let mut uses = reports.iter().flat_map(|report| &report.uses);
        let found =
            uses.any(|one| one.kind == UseKind::Drop && matches!(one.leads, Answer::AtLeast(_)));
        assert_eq!(found, is_open, "the drop of a type with {derives}");
    }
}

/// `async_trait` makes another signature of each `async fn`, and no more items. So the method that is called is known, and what it
/// gives is not.
#[test]
fn async_trait_adds_no_item() {
    let code = |attribute: &str, call: &str| {
        format!(
            "pub struct Lamp; pub struct Cup;\n\
             impl Cup {{ pub fn glow(&self) {{}} }}\n\
             {attribute} pub trait Give {{ async fn give(&self) -> Cup; fn same(&self) -> Cup {{ Cup }} }}\n\
             {attribute} impl Give for Lamp {{ async fn give(&self) -> Cup {{ Cup }} }}\n\
             fn go(lamp: Lamp) {{ {call}; }}\n"
        )
    };
    let known = "#[async_trait::async_trait]";
    for (attribute, call, expected) in [
        (known, "lamp.give()", true),
        (known, "lamp.same()", true),
        (known, "lamp.same().glow()", false),
        ("#[tracing_attributes::other]", "lamp.give()", false),
    ] {
        let found = is_certain(TRACING, &code(attribute, call));
        assert_eq!(found, expected, "{attribute}: {call}");
    }
}
