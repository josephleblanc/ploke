//! The derives of ploke itself: `ModelledDerive::SOURCES`. ploke says what one makes as long as it has the source that was
//! compared with rustc. After any change there, the macro can make anything.

use std::path::{Path, PathBuf};

use syn_parser::parser::bodies::UseKind;
use syn_parser::parser::graph::GraphNode as _;
use syn_parser::parser::nodes::{CallGap, CallOutcome};
use syn_parser::{GraphAccess, ModelledDerive, ParserOutput, try_run_phases_and_merge};

use super::body_names::{pin, uses_of_parsed};

const MACROS: [(&str, &str); 3] = [
    ("derive_test_helpers", "syn_parser/derive_test_helpers"),
    ("ploke-db-derive", "ploke-db-derive"),
    ("syn_parser_macros", "syn_parser/syn_parser_macros"),
];

const BEFORE: &str = "pub struct Cup; pub trait Glow { fn glow(&self) {} } impl Glow for Cup {}\nfn go(cup: Cup) { cup.glow(); }\n";

const LAMP: &str = "#[derive(ploke_db_derive::CozoRow)] pub struct Lamp { size: u8 }";
const NODE: &str = "#[derive(syn_parser_macros::GenerateNodeInfo)] pub struct Node { id: u8 }";
const DATA: &str =
    "#[derive(derive_test_helpers::ExpectedData)] pub struct Data { #[expected(text)] span: u8 }";

fn write(place: &Path, text: &str) {
    std::fs::create_dir_all(place.parent().expect("a folder")).expect("folders");
    std::fs::write(place, text).expect("a file");
}

/// A workspace with an app that has `item`, and copies of the three macros.
fn workspace(item: &str) -> (tempfile::TempDir, String) {
    let own = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let read = |path: &str| std::fs::read_to_string(own.join(path)).expect("a file of ploke");
    let dir = tempfile::tempdir().expect("a folder");
    let root = dir.path();
    let uses = MACROS.map(|(name, _)| format!("{name} = {{ path = \"../{name}\" }}\n"));
    write(
        &root.join("Cargo.toml"),
        "[workspace]\nresolver = \"2\"\nmembers = [\"app\"]\n[workspace.dependencies]\n\
         syn = { version = \"2.0.100\", features = [\"full\", \"visit\", \"visit-mut\"] }\nquote = \"1\"\nproc-macro2 = \"1\"\n",
    );
    let app = "[[package]]\nname = \"app\"\nversion = \"0.1.0\"\n\
         dependencies = [\"derive_test_helpers\", \"ploke-db-derive\", \"syn_parser_macros\"]\n";
    write(
        &root.join("Cargo.lock"),
        &format!("{}\n{app}", read("Cargo.lock")),
    );
    write(
        &root.join("app/Cargo.toml"),
        &format!(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
             [features]\ndefault = [\"test_tables\"]\ntest_tables = []\n[dependencies]\n{}",
            uses.concat()
        ),
    );
    let code = format!("{BEFORE}{item}\n");
    write(&root.join("app/src/lib.rs"), &code);
    pin("1.101.0")(root);
    for (name, folder) in MACROS {
        for file in ["Cargo.toml", "src/lib.rs"] {
            write(
                &root.join(name).join(file),
                &read(&format!("proc_macros/{folder}/{file}")),
            );
        }
    }
    (dir, code)
}

fn parsed(root: &Path) -> ParserOutput {
    try_run_phases_and_merge(&root.join("app")).expect("parses")
}

/// Whether `cup.glow()` surely runs the method of the trait, with each macro as it is now. Only one that can make an impl for
/// `Cup` changes that.
#[track_caller]
fn is_certain(root: &Path, code: &str) -> bool {
    let output = parsed(root);
    let found = uses_of_parsed(&output, code, |kind| kind == UseKind::MethodCall);
    let is_certain = match &found[..] {
        [one] if one == "glow MethodCall Method@1" => true,
        [one] if one == "glow MethodCall Method@1, ? doubt" => false,
        other => panic!("{other:?}"),
    };
    // What is open is the derive, and nothing else.
    let graph = output.merged_graph.as_ref().expect("a graph");
    let is_gap = graph
        .macro_calls()
        .iter()
        .any(|call| matches!(call.outcome, CallOutcome::Gap(CallGap::Procedural { .. })));
    assert_eq!(is_gap, !is_certain);
    is_certain
}

#[test]
fn an_own_derive_makes_its_items() {
    assert_eq!(MACROS.len(), ModelledDerive::SOURCES.len());
    let item = format!("{LAMP}\n{NODE}\n{DATA}");
    let (dir, code) = workspace(&item);
    assert!(is_certain(dir.path(), &code));
    let output = parsed(dir.path());
    let graph = output.merged_graph.as_ref().expect("a graph");
    let mut names: Vec<_> = graph
        .defined_types()
        .iter()
        .map(|one| one.name().to_string())
        .collect();
    names.sort();
    let expected = ["Cup", "Data", "ExpectedData", "Lamp", "Node", "NodeInfo"];
    assert_eq!(names, expected);
    // `Glow`, then 3 of `CozoRow`, 4 of `GenerateNodeInfo` and 6 of `ExpectedData`
    assert_eq!(graph.impls().len(), 1 + 3 + 4 + 6);
}

#[test]
fn an_edited_macro_can_make_anything() {
    type Edit = fn(&Path);
    fn change(place: PathBuf, from: &str, to: &str) {
        let text = std::fs::read_to_string(&place).expect("a file");
        assert!(text.contains(from), "{from}");
        write(&place, &text.replace(from, to));
    }
    for (package, item) in [
        ("ploke-db-derive", LAMP),
        ("syn_parser_macros", NODE),
        ("derive_test_helpers", DATA),
    ] {
        let edits: [(&str, bool, Edit); 11] = [
            ("nothing", true, |_| {}),
            ("another folder of the build", true, |own| {
                write(&own.join("target/notes.txt"), "a file that no build reads");
            }),
            ("another package", true, |own| {
                write(&own.join("../app/src/more.rs"), "fn more() {}");
            }),
            ("a comment", false, |own| {
                change(
                    own.join("src/lib.rs"),
                    "proc_macro::TokenStream;",
                    "proc_macro::TokenStream; //",
                );
            }),
            ("a file", false, |own| write(&own.join("src/more.rs"), "")),
            ("a build script", false, |own| {
                write(&own.join("build.rs"), "fn main() {}")
            }),
            ("the edition", false, |own| {
                change(
                    own.join("Cargo.toml"),
                    "edition = \"2021\"",
                    "edition = \"2024\"",
                );
            }),
            ("a link", false, |own| {
                #[cfg(unix)]
                std::os::unix::fs::symlink("lib.rs", own.join("src/link.rs")).expect("a link");
                #[cfg(not(unix))]
                write(&own.join("src/link.rs"), "");
            }),
            ("the text of `syn`", false, |own| {
                let lock = std::fs::read_to_string(own.join("../Cargo.lock")).expect("a file");
                let syn = lock
                    .split("name = \"syn\"\nversion = \"2.")
                    .nth(1)
                    .expect("syn 2");
                let sum = syn.split("checksum = \"").nth(1).expect("a checksum");
                change(own.join("../Cargo.lock"), &sum[..64], &"0".repeat(64));
            }),
            ("a `syn` of a folder", false, |own| {
                let lock = std::fs::read_to_string(own.join("../Cargo.lock")).expect("a file");
                let (before, syn) = lock
                    .split_once("name = \"syn\"\nversion = \"2.")
                    .expect("syn 2");
                let (version, rest) = syn.split_once('\n').expect("more lines");
                let rest = rest.split_once("dependencies").expect("more lines").1;
                let text =
                    format!("{before}name = \"syn\"\nversion = \"2.{version}\ndependencies{rest}");
                write(&own.join("../Cargo.lock"), &text);
            }),
            ("no lock file", false, |own| {
                std::fs::remove_file(own.join("../Cargo.lock")).expect("gone");
            }),
        ];
        for (what, is_known, edit) in edits {
            let (dir, code) = workspace(item);
            edit(&dir.path().join(package));
            assert_eq!(
                is_certain(dir.path(), &code),
                is_known,
                "{what} of {package}"
            );
        }
    }
}

/// `#[derive(Debug, Clone, PartialEq)]` in what a macro writes means what it means beside the item.
#[test]
fn names_that_an_own_derive_writes_are_those_of_the_item() {
    for name in ["Debug", "Clone", "PartialEq"] {
        for (item, is_known) in [(LAMP, true), (NODE, false), (DATA, false)] {
            let item = format!("mod far {{ use other::Other as {name};\n{item} }}");
            let (dir, code) = workspace(&item);
            let app = dir.path().join("app/Cargo.toml");
            let manifest = std::fs::read_to_string(&app).expect("a file");
            write(
                &app,
                &format!("{manifest}other = {{ path = \"../other\" }}\n"),
            );
            let lock = std::fs::read_to_string(dir.path().join("Cargo.lock")).expect("a file");
            let other = "[[package]]\nname = \"other\"\nversion = \"0.1.0\"\n";
            let lock = lock.replace(
                "\"ploke-db-derive\", \"syn",
                "\"other\", \"ploke-db-derive\", \"syn",
            );
            write(&dir.path().join("Cargo.lock"), &format!("{lock}\n{other}"));
            write(
                &dir.path().join("other/Cargo.toml"),
                "[package]\nname = \"other\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[lib]\nproc-macro = true\n",
            );
            write(
                &dir.path().join("other/src/lib.rs"),
                "#[proc_macro_derive(Other)] pub fn other(_: T) -> T { panic!() }\n",
            );
            assert_eq!(is_certain(dir.path(), &code), is_known, "{item}");
        }
    }
}

/// The rules leave out the code in an attribute, which can have an impl for any type.
#[test]
fn an_impl_in_an_attribute_of_an_own_derive_counts() {
    let other = "{ impl Cup { fn glow(&self) {} } 1 }";
    for (attribute, expected) in [
        // The type is in the struct that the macro makes, so this impl is found.
        (
            format!("a: [u8; {other}] = b"),
            "glow MethodCall Method, ? doubt",
        ),
        (
            format!("a: u8 = b::<{other}>"),
            "glow MethodCall Method@1, ? doubt",
        ),
    ] {
        let (dir, code) = workspace(&DATA.replace("text", &attribute));
        let output = parsed(dir.path());
        let found = uses_of_parsed(&output, &code, |kind| kind == UseKind::MethodCall);
        assert_eq!(found, [expected], "{attribute}");
    }
}
