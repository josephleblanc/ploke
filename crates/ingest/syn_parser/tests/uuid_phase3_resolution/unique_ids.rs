//! Every item has an ID of its own. What Rust lets a module repeat gets a number, and anything else is an error.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use syn_parser::error::SynParserError;
use syn_parser::{GraphAccess, ParsedCodeGraph};

fn parse(edition: &str, files: &[(&str, &str)]) -> Result<ParsedCodeGraph, SynParserError> {
    let dir = tempfile::tempdir().expect("temporary folder");
    parse_in(dir.path(), edition, files)
}

fn parse_in(
    dir: &Path,
    edition: &str,
    files: &[(&str, &str)],
) -> Result<ParsedCodeGraph, SynParserError> {
    fs::create_dir_all(dir.join("src")).expect("src");
    let manifest =
        format!("[package]\nname = \"twice\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
    fs::write(dir.join("Cargo.toml"), manifest).expect("manifest");
    for (name, text) in files {
        fs::write(dir.join("src").join(name), text).expect("source");
    }
    let mut output = syn_parser::try_run_phases_and_merge(dir)?;
    Ok(output.extract_merged_graph().expect("a graph"))
}

const REPEATS: &str = r#"
pub mod kinds { pub trait One {} pub trait Two {} pub struct Three; }
macro_rules! step { () => { 1 } }
pub fn first() -> u8 { step!() }
macro_rules! step { () => { 2 } }
pub fn second() -> u8 { step!() }
use kinds::*;
pub use kinds::*;
use kinds::One as _;
use kinds::One as _;
use kinds::Two as _;
extern crate alpha as _;
extern crate beta as _;
"#;

#[test]
fn repeated_macros_and_imports_are_all_kept() {
    for edition in ["2015", "2021"] {
        let graph = parse(edition, &[("lib.rs", REPEATS)]).expect("the package parses");
        let macros: HashSet<_> = graph.macros().iter().map(|node| node.id).collect();
        assert_eq!((graph.macros().len(), macros.len()), (2, 2), "{edition}");
        let imports: HashSet<_> = graph.use_statements().iter().map(|node| node.id).collect();
        assert_eq!(
            (graph.use_statements().len(), imports.len()),
            (7, 7),
            "{edition}"
        );
        let hidden = graph.use_statements().iter();
        let hidden =
            hidden.filter(|import| import.visible_name == "_" && !import.is_extern_crate());
        for import in hidden {
            assert_eq!(import.source_path().len(), 2, "{:?}", import.source_path());
        }
    }
}

#[test]
fn the_first_of_two_macros_keeps_its_id() {
    let dir = tempfile::tempdir().expect("temporary folder");
    let once = "macro_rules! step { () => { 1 } }";
    let once = parse_in(dir.path(), "2021", &[("lib.rs", once)]).expect("parses");
    let twice = parse_in(dir.path(), "2021", &[("lib.rs", REPEATS)]).expect("parses");
    assert_eq!(once.macros()[0].id, twice.macros()[0].id);
    assert_ne!(once.macros()[0].id, twice.macros()[1].id);
}

#[test]
fn two_functions_with_one_id_are_an_error_that_names_both() {
    let lib = "mod inner {\n#[since(1)] fn act() {}\n#[before(1)] fn act() -> u8 { 1 }\n}\n";
    match parse("2021", &[("lib.rs", lib)]) {
        Err(SynParserError::SharedId {
            module,
            first,
            second,
            ..
        }) => {
            assert_eq!(module, "crate::inner");
            assert_eq!((first.name.as_str(), second.name.as_str()), ("act", "act"));
            assert!(
                first.span.written().unwrap().end <= second.span.written().unwrap().start,
                "{first:?} {second:?}"
            );
        }
        other => panic!("expected a clash, got {other:?}"),
    }
}

/// As in the tests of `anyhow`, where `rustversion` takes one of the two away.
#[test]
fn a_clash_of_items_with_other_attributes_is_the_same_error() {
    let long = "#[since(1)] #[ignore] #[test] fn act() {}\n";
    let short = "#[before(1)] #[test] fn act() {}\n";
    for text in [[long, short], [short, long]].map(|items| items.concat()) {
        let error = parse("2021", &[("lib.rs", &text)]).map(|_| ());
        assert!(
            matches!(error, Err(SynParserError::SharedId { .. })),
            "{error:?}"
        );
        let dir = tempfile::tempdir().expect("temporary folder");
        fs::create_dir_all(dir.path().join("tests")).expect("tests");
        fs::write(dir.path().join("tests/it.rs"), &text).expect("source");
        let graph = parse_in(dir.path(), "2021", &[("lib.rs", "pub fn used() {}\n")]);
        let graph = graph.expect("the library parses");
        let [skipped] = &graph.skipped_targets[..] else {
            panic!("{:?}", graph.skipped_targets);
        };
        assert!(
            matches!(skipped.error, SynParserError::SharedId { .. }),
            "{:?}",
            skipped.error
        );
        assert_eq!(graph.functions().len(), 1);
    }
}

#[test]
fn two_methods_with_one_id_are_an_error() {
    let lib = "pub struct Own;\nimpl Own {\n#[since(1)] fn act() {}\n#[before(1)] fn act() {}\n}\n";
    let error = parse("2021", &[("lib.rs", lib)])
        .expect_err("a clash")
        .to_string();
    assert!(
        error.contains("::act") && error.contains("crate"),
        "{error}"
    );
}

#[test]
fn a_clash_in_a_file_outside_the_package_is_no_error() {
    let unused =
        "fn act() {}\nfn act() {}\nmacro_rules! m { () => {} }\nmacro_rules! m { () => {} }\n";
    let graph = parse(
        "2021",
        &[("lib.rs", "pub fn used() {}\n"), ("unused.rs", unused)],
    );
    assert_eq!(graph.expect("the package parses").functions().len(), 1);
}
