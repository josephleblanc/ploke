//! Which traits of packages code has in scope, by what the two builds of the code and the records of the packages say. A method
//! of such a trait that takes `self` comes before one of the type that takes `&self` (`pick_core` in
//! `rustc_hir_typeck/src/method/probe.rs`), so a trait that is in scope or not decides what `x.go()` runs.

use std::path::Path;

use super::{super::PackageRecords, *};
use crate::{
    parser::{KnownPackages, bodies::UseKind},
    resolve::{
        module_tree::ModuleTree,
        type_resolution_v2::bodies::{BodyTargetId, Lead, LeadTo, resolve_types_and_bodies},
    },
};

/// A package of a test: its folder, what its manifest has after the edition, and `src/lib.rs`.
type Package<'t> = (&'t str, &'t str, &'t str);

/// A package whose trait has a method that takes `self`, and one that has no method `go`.
const LIGHTS: &str =
    "pub trait Glow { fn go(self) -> u16; } pub trait Hum { fn hum(&self) -> u8 { 1 } }
    pub mod all { pub use super::{Glow, Hum}; }";
/// `Cup` has a `go` of its own, which takes `&self`.
const CUP: &str = "pub struct Cup; impl Cup { pub fn go(&self) -> u8 { 1 } }";

fn write(folder: &Path, (name, manifest, text): Package<'_>) {
    let library = name.trim_end_matches(char::is_numeric);
    let version = name.trim_start_matches(library);
    let version = if version.is_empty() { "0" } else { version };
    let head = format!(
        "[package]\nname = \"{library}\"\nversion = \"{version}.1.0\"\nedition = \"2021\"\n{manifest}"
    );
    let root = folder.join(name);
    std::fs::create_dir_all(root.join("src")).expect("a folder");
    std::fs::write(root.join("Cargo.toml"), head).expect("a file");
    std::fs::write(root.join("src/lib.rs"), text).expect("a file");
}

/// The package `top` with the records of all that it uses.
fn read(
    packages: &[Package<'_>],
    manifest: &str,
    text: &str,
) -> (ParsedCodeGraph, Vec<ModuleTree>) {
    let folder = tempfile::tempdir().expect("a folder");
    let folder = folder.path();
    packages.iter().for_each(|package| write(folder, *package));
    write(folder, ("top", manifest, text));
    let mut output = try_run_phases_and_merge(&folder.join("top")).expect("a package");
    let mut graph = output.extract_merged_graph().expect("a graph");
    let trees = output.extract_module_trees();
    read_with(&mut graph, &SMALL);
    let context = graph.crate_context.as_ref().expect("a context");
    let known = KnownPackages::in_home(folder.join("cargo"));
    let mut records = PackageRecords::new(&known, context);
    records.add_to(&mut graph).expect("records");
    (graph, trees)
}

/// What `x.go()` gives in each function `ask..` of the package `top`, by the name of the function.
fn asked(packages: &[Package<'_>], manifest: &str, text: &str) -> Vec<(String, String)> {
    let (graph, trees) = read(packages, manifest, text);
    let member = Member::read(&graph, &trees, OutsideLinks::default()).expect("a package");
    let impls = member.impls(&[]).expect("impls").remove(0);
    let asks = graph.functions().iter();
    let asks = asks.filter(|node| node.name.starts_with("ask"));
    let answers = asks.map(|node| {
        let site = impls.site(CodeOwner::Function(node.id)).expect("a site");
        let ty = impls.type_at(&site, node.parameters[0].type_id);
        let found = impls.method(&site, &ty.expect("a type"), "go", &[]);
        let says = match found.expect("an answer") {
            Answer::All(all) => {
                let of_other = all.outside.as_ref().and_then(|of| of.one.as_deref());
                let one = of_other.or(all.one()).expect("one method");
                impls.text(&one.output)
            }
            Answer::AtLeast(some) => {
                let gaps = some.gaps().iter().map(|gap| impls.reason(gap));
                format!("? {}", gaps.collect::<Vec<_>>().join(", "))
            }
        };
        (node.name.clone(), says)
    });
    let mut answers: Vec<_> = answers.collect();
    answers.sort();
    answers
}

#[track_caller]
fn check(packages: &[Package<'_>], manifest: &str, text: &str, expected: &[(&str, &str)]) {
    let found = asked(packages, manifest, text);
    let found: Vec<_> = found
        .iter()
        .map(|(name, says)| (&name[..], &says[..]))
        .collect();
    assert_eq!(found, expected, "{text}");
}

const ON_LIGHTS: &str = "[dependencies]\nlights = { path = \"../lights\" }\n";

// What only the tests have beside a glob import hides one name of it, and the others stay in both builds.
#[test]
fn a_glob_import_beside_an_item_of_one_build() {
    let packages = [("lights", "", LIGHTS)];
    for beside in [
        "#[cfg(test)] mod tests { use super::*; }",
        "#[cfg(test)] use std::ops::Deref;",
        "#[cfg(not(test))] struct Other;",
        "",
    ] {
        let text = format!(
            "{CUP} use lights::*; {beside} pub struct Mug; impl Mug {{ pub fn go(&self) -> u8 {{ 1 }} }}
            impl Glow for Cup {{ fn go(self) -> u16 {{ 1 }} }} fn ask_cup(x: Cup) {{}} fn ask_mug(x: Mug) {{}}"
        );
        let expected = [("ask_cup", "u16"), ("ask_mug", "u8")];
        check(&packages, ON_LIGHTS, &text, &expected);
    }
}

// The item of one build has the name of the trait, so only the other build has the trait.
#[test]
fn a_glob_import_whose_trait_one_build_hides() {
    let packages = [("lights", "", LIGHTS)];
    for hides in [
        "#[cfg(test)] struct Glow;",
        "#[cfg(test)] mod Glow {}",
        "#[cfg(not(test))] trait Glow {}",
        "#[cfg(test)] use std::ops::Deref as Glow;",
    ] {
        let text = format!(
            "{CUP} use lights::*; {hides} impl lights::Glow for Cup {{ fn go(self) -> u16 {{ 1 }} }} fn ask(x: Cup) {{}}"
        );
        let expected = [("ask", "? methods of lights::Glow")];
        check(&packages, ON_LIGHTS, &text, &expected);
    }
    // A function hides only a value.
    let text = format!(
        "{CUP} use lights::*; #[cfg(test)] fn Glow() {{}} impl lights::Glow for Cup {{ fn go(self) -> u16 {{ 1 }} }} fn ask(x: Cup) {{}}"
    );
    check(&packages, ON_LIGHTS, &text, &[("ask", "u16")]);
}

// A trait that only one build has in scope counts for the names that it has.
#[test]
fn a_trait_of_one_build() {
    let packages = [("lights", "", LIGHTS)];
    let glow = "impl lights::Glow for Cup { fn go(self) -> u16 { 1 } } impl lights::Hum for Cup {}";
    for (import, answer) in [
        ("#[cfg(test)] use lights::Hum;", "u8"),
        ("#[cfg(not(test))] use lights::Hum;", "u8"),
        ("#[cfg(test)] use lights::Hum as _;", "u8"),
        (
            "#[cfg(test)] use lights::Glow;",
            "? methods of lights::Glow",
        ),
        (
            "#[cfg(test)] use lights::Glow as _;",
            "? methods of lights::Glow",
        ),
        (
            "#[cfg(not(test))] use lights::Glow;",
            "? methods of lights::Glow",
        ),
        ("#[cfg(test)] use lights::*;", "? methods of lights::Glow"),
        (
            "#[cfg(test)] use lights::all::*;",
            "? methods of lights::Glow",
        ),
        // Each build has it by another line. rustc gives `u16`, and here the lines are compared, not what they bring.
        (
            "#[cfg(test)] use lights::Glow; #[cfg(not(test))] use lights::all::*;",
            "? methods of lights::Glow",
        ),
        // Nobody knows its methods.
        ("#[cfg(test)] use gone::Hum;", "? methods of gone::Hum"),
        ("#[cfg(test)] use gone::*;", "? methods of gone::*"),
        ("use lights::Glow;", "u16"),
        ("", "u8"),
    ] {
        let text = format!("{CUP} {import} {glow} fn ask(x: Cup) {{}}");
        let manifest = format!("{ON_LIGHTS}gone = \"1\"\n");
        check(&packages, &manifest, &text, &[("ask", answer)]);
    }
}

// The same for traits of the package itself, and where a macro can have given the trait more methods.
#[test]
fn an_own_trait_of_one_build() {
    for (of_trait, answer) in [
        ("fn hum(&self) {}", "u8"),
        (
            "fn go(self) -> u16 where Self: Sized { 1 }",
            "? methods of Soft",
        ),
        // The item of a supertrait is not one of the trait.
        ("fn hum(&self) where Self: Sub {}", "u8"),
        ("fn hum(&self) {} gone::make!();", "? methods of Soft"),
    ] {
        let text = format!(
            "{CUP} mod m {{ pub trait Sub {{ fn go(self) -> u32 where Self: Sized {{ 1 }} }} pub trait Soft {{ {of_trait} }} impl Soft for super::Cup {{}} }}
            #[cfg(test)] use m::Soft; fn ask(x: Cup) {{}}"
        );
        let found = asked(&[], "[dependencies]\ngone = \"1\"\n", &text);
        assert!(found[0].1.starts_with(answer), "{of_trait}: {found:?}");
    }
}

// Two versions of one package: each has a trait of its own, and only that of the version in scope counts.
#[test]
fn two_versions_of_a_package() {
    let packages = [("lights1", "", LIGHTS), ("lights2", "", LIGHTS)];
    let manifest = "[dependencies]\nold = { package = \"lights\", path = \"../lights1\" }\nnew = { package = \"lights\", path = \"../lights2\" }\n";
    let old = "impl old::Glow for Cup { fn go(self) -> u16 { 1 } } fn ask(x: Cup) {} #[cfg(test)] mod tests {}";
    for (import, answer) in [
        ("use old::*;", "u16"),
        ("use new::*;", "u8"),
        ("#[cfg(test)] use new::Hum; use new::*;", "u8"),
        ("#[cfg(test)] use old::*;", "? methods of lights::Glow"),
    ] {
        let text = format!("{CUP} {import} {old}");
        check(&packages, manifest, &text, &[("ask", answer)]);
    }
}

// The name that the manifest gives the package, and the trait through the glob import of another package.
#[test]
fn a_renamed_package_and_a_trait_through_another_one() {
    let packages = [
        ("lights", "", LIGHTS),
        (
            "front",
            ON_LIGHTS,
            "pub use lights::*; pub mod few { pub use lights::Hum; }",
        ),
    ];
    let manifest = "[dependencies]\nlamps = { package = \"lights\", path = \"../lights\" }\nfront = { path = \"../front\" }\n";
    let glow = "impl lamps::Glow for Cup { fn go(self) -> u16 { 1 } } fn ask(x: Cup) {} #[cfg(test)] mod tests {}";
    for (import, answer) in [
        ("use lamps::*;", "u16"),
        ("use front::*;", "u16"),
        ("use front::Glow as _;", "u16"),
        ("use front::few::*;", "u8"),
        ("#[cfg(test)] use front::*;", "? methods of lights::Glow"),
        ("#[cfg(test)] use front::few::*;", "u8"),
    ] {
        let text = format!("{CUP} {import} {glow}");
        check(&packages, manifest, &text, &[("ask", answer)]);
    }
}

// A package that is off is in no build, and what its name brings is not known.
#[test]
fn an_optional_package() {
    let packages = [("lights", "", LIGHTS)];
    let manifest = |default: &str| {
        format!(
            "[features]\ndefault = [{default}]\n[dependencies]\nlights = {{ path = \"../lights\", optional = true }}\n"
        )
    };
    let text = format!(
        "{CUP} #[cfg(feature = \"lights\")] use lights::*; #[cfg(feature = \"lights\")] impl Glow for Cup {{ fn go(self) -> u16 {{ 1 }} }}
        fn ask(x: Cup) {{}} #[cfg(test)] mod tests {{}}"
    );
    check(&packages, &manifest("\"lights\""), &text, &[("ask", "u16")]);
    check(&packages, &manifest(""), &text, &[("ask", "u8")]);
}

// A trait of the other package behind a `cfg`.
#[test]
fn a_trait_behind_a_cfg() {
    let text = format!("{CUP} use lights::*; fn ask(x: Cup) {{}} #[cfg(test)] mod tests {{}}");
    let lights = |cfg: &str| {
        format!(
            "{cfg} pub trait Glow {{ fn go(self) -> u16; }} {cfg} impl<T> Glow for T {{ fn go(self) -> u16 {{ 1 }} }}"
        )
    };
    for (cfg, answer) in [
        ("#[cfg(feature = \"glow\")]", "u8"),
        ("#[cfg(not(feature = \"glow\"))]", "u16"),
        // Another package is never built for its own tests.
        ("#[cfg(test)]", "u8"),
        ("#[cfg(not(test))]", "u16"),
    ] {
        let lights = lights(cfg);
        let packages = [("lights", "[features]\nglow = []\n", &lights[..])];
        check(&packages, ON_LIGHTS, &text, &[("ask", answer)]);
    }
}

// What an attribute or derive that is not expanded makes can have any name in its module, and a `use` of one name brings no other.
#[test]
fn a_use_of_one_name_from_a_module_that_is_not_read_in_full() {
    let source = |front: &str| {
        format!(
            "mod inner {{ #[derive(gone::Make)] pub struct Lid; pub trait Glow {{ fn go(self) -> u16; }} pub fn run() {{}} }} {front}"
        )
    };
    for (front, answer) in [
        ("pub use inner::Lid;", "u8"),
        ("pub use inner::{Lid, Glow};", "u16"),
        // `inner` can have a trait `run` or `Other` too, and `*` brings each.
        ("pub use inner::run;", "? methods of lights::*"),
        (
            "pub use inner::*;",
            "? macro call gone::Make! in lights, methods of lights::*",
        ),
    ] {
        let lights = source(front);
        let packages = [("lights", "[dependencies]\ngone = \"1\"\n", &lights[..])];
        let own = match front.contains("Glow") {
            true => "impl Glow for Cup { fn go(self) -> u16 { 1 } }",
            false => "",
        };
        let text = format!("{CUP} use lights::*; {own} fn ask(x: Cup) {{}}");
        check(&packages, ON_LIGHTS, &text, &[("ask", answer)]);
    }
}

/// What the only method call in the code runs: a method of an impl of a trait, one of the type itself, or not known.
fn called(packages: &[Package<'_>], manifest: &str, text: &str) -> &'static str {
    let (graph, trees) = read(packages, manifest, text);
    let (_, all) = resolve_types_and_bodies(&graph, &trees).expect("the code");
    let uses = all.bodies.iter().flat_map(|body| &body.uses);
    let calls: Vec<_> = uses.filter(|one| one.kind == UseKind::MethodCall).collect();
    let [call] = calls[..] else {
        panic!("{text}: {calls:?}");
    };
    let Answer::All(leads) = &call.leads else {
        return "?";
    };
    let [
        Lead {
            to: LeadTo::Item(BodyTargetId::Method(id)),
            ..
        },
    ] = leads[..]
    else {
        panic!("{text}: {leads:?}");
    };
    let mut impls = graph.impls().iter();
    let of = impls.find(|node| node.methods.iter().any(|own| own.id == id));
    match of.expect("its impl").trait_type {
        Some(_) => "trait",
        None => "type",
    }
}

// The first name of a path in a block can come from a glob import of the module (`visit_scopes` in `rustc_resolve/src/ident.rs`
// asks the module and its glob imports before the packages). A package that is read in full and has no such name is out.
#[test]
fn a_use_in_a_block_beside_a_glob_import() {
    let packages = [
        ("lights", "", LIGHTS),
        (
            "front",
            ON_LIGHTS,
            "pub struct Other; pub mod deep { pub use lights::Glow; }",
        ),
        ("murky", "[dependencies]\ngone = \"1\"\n", "gone::make!();"),
    ];
    let manifest = format!(
        "{ON_LIGHTS}front = {{ path = \"../front\" }}\nmurky = {{ path = \"../murky\" }}\n"
    );
    for (around, within, answer) in [
        ("use front::*;", "use lights::Glow;", "trait"),
        ("use front::*;", "use lights::Hum;", "type"),
        ("use front::*;", "use lights::*;", "trait"),
        ("use front::*;", "use deep::Glow;", "trait"),
        ("use front::*;", "use quiet::Soft;", "type"),
        ("use front::*;", "use crate::quiet::Soft;", "type"),
        // No package has it.
        ("use front::*;", "use nowhere::Soft;", "?"),
        // `murky` can have a module `lights` or `quiet`, and a trait for all types.
        ("use murky::*;", "use lights::Hum;", "?"),
        ("", "use lights::Hum;", "type"),
    ] {
        let text = format!(
            "{around} {CUP} mod quiet {{ pub trait Soft {{}} }}
            impl lights::Glow for Cup {{ fn go(self) -> u16 {{ 1 }} }} impl lights::Hum for Cup {{}}
            fn ask() {{ {within} let own = crate::Cup; own.go(); }}"
        );
        let found = called(&packages, &manifest, &text);
        assert_eq!(found, answer, "{around} {within}");
    }
}

// A block takes what a module has in one build only, and the trait counts for its own methods.
#[test]
fn a_glob_import_in_a_block_of_a_module_with_a_trait_of_one_build() {
    let packages = [("lights", "", LIGHTS)];
    let manifest = format!("{ON_LIGHTS}gone = \"1\"\n");
    for (names, answer) in [
        ("#[cfg(test)] pub use lights::Hum;", "type"),
        ("#[cfg(test)] pub use lights::Glow;", "?"),
        ("#[cfg(test)] pub use lights::*;", "?"),
        ("pub use lights::*; #[cfg(test)] mod tests {}", "trait"),
        ("pub use lights::*; #[cfg(test)] struct Glow;", "?"),
        ("#[cfg(test)] pub use gone::Hum;", "?"),
        ("pub use lights::Glow;", "trait"),
    ] {
        let text = format!(
            "{CUP} mod names {{ {names} }}
            impl lights::Glow for Cup {{ fn go(self) -> u16 {{ 1 }} }} impl lights::Hum for Cup {{}}
            fn ask() {{ use crate::names::*; let own = crate::Cup; own.go(); }}"
        );
        let found = called(&packages, &manifest, &text);
        assert_eq!(found, answer, "{names}");
    }
}

// Stays open: two doubts about paths of the package itself. rustc takes the method of the type in each.
#[test]
fn paths_of_the_package_that_are_still_a_doubt() {
    let packages = [(
        "front",
        "",
        "#[macro_export] macro_rules! error { () => {} }",
    )];
    let manifest = "[dependencies]\nfront = { path = \"../front\" }\n";
    let deep = "mod deep { pub fn make() {} pub trait Soft {} }";
    for (around, within, answer) in [
        (deep, "use crate::deep::make;", "type"),
        (deep, "use crate::deep::Soft;", "type"),
        // `make` is known as a function, and the `use` in front of it is taken for one that can lead to a type too
        // (`Cause::ThroughImport`).
        ("pub use deep::make;", "use crate::make;", "?"),
        ("pub use deep::Soft;", "use crate::Soft;", "type"),
    ] {
        let text = format!(
            "{CUP} {around} {} fn ask() {{ {within} let own = crate::Cup; own.go(); }}",
            if around == deep { "" } else { deep }
        );
        let found = called(&packages, manifest, &text);
        assert_eq!(found, answer, "{around} {within}");
    }
    // `error` is the macro of `front` and the module of this package, and only the second has something inside.
    for (import, answer) in [
        ("", "u8"),
        ("use front::error;", "? methods of super::error::Soft"),
    ] {
        let text = format!(
            "mod error {{ pub trait Soft {{}} }}
            mod inner {{ use super::*; {import} {CUP} mod more {{ use super::*; use super::error::Soft; fn ask(x: Cup) {{}} }} }}"
        );
        check(&packages, manifest, &text, &[("ask", answer)]);
    }
}
