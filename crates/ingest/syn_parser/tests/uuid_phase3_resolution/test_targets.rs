//! Tests, examples and benches are targets like the library: each has a module tree over the shared
//! graph.

use std::collections::BTreeSet;
use std::path::Path;

use syn_parser::error::SynParserError;
use syn_parser::parser::graph::GraphNode;
use syn_parser::{GraphAccess, ParserOutput, try_run_phases_and_merge};

fn parse(files: &[(&str, &str)]) -> Result<ParserOutput, SynParserError> {
    let dir = tempfile::tempdir().expect("temporary folder");
    let manifest = "[package]\nname = \"targets\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
    for (file, text) in files {
        let file = dir.path().join(file);
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("folder");
        std::fs::write(file, text).expect("source file");
    }
    try_run_phases_and_merge(dir.path())
}

fn functions(output: &ParserOutput) -> BTreeSet<&str> {
    let graph = output.merged_graph.as_ref().expect("a graph");
    graph.functions().iter().map(|node| node.name()).collect()
}

#[test]
fn every_target_has_a_tree_and_shared_files_are_stored_once() {
    let output = parse(&[
        ("src/lib.rs", "pub fn product() {}\n"),
        ("src/main.rs", "fn main() {}\n"),
        ("tests/first.rs", "mod common;\nfn first() {}\n"),
        ("tests/second.rs", "mod common;\nfn second() {}\n"),
        ("tests/common/mod.rs", "pub mod deep;\npub fn help() {}\n"),
        ("tests/common/deep.rs", "pub fn deeper() {}\n"),
        ("examples/shown.rs", "fn shown() {}\n"),
        ("benches/timed.rs", "fn timed() {}\n"),
    ])
    .expect("the package parses");

    let expected = [
        "deeper", "first", "help", "main", "product", "second", "shown", "timed",
    ];
    assert_eq!(functions(&output), BTreeSet::from(expected));

    let graph = output.merged_graph.as_ref().expect("a graph");
    let mut files: Vec<_> = graph
        .modules()
        .iter()
        .filter_map(|module| {
            let file = module.file_path()?;
            let folder = file.ancestors().find(|dir| {
                ["src", "tests", "examples", "benches"]
                    .iter()
                    .any(|name| dir.ends_with(name))
            })?;
            let file = file.strip_prefix(folder.parent()?).ok()?;
            Some((file.display().to_string(), module.path.join("::")))
        })
        .collect();
    files.sort();
    let expected = [
        ("benches/timed.rs", "crate"),
        ("examples/shown.rs", "crate"),
        ("src/lib.rs", "crate"),
        ("src/main.rs", "crate"),
        ("tests/common/deep.rs", "crate::common::deep"),
        ("tests/common/mod.rs", "crate::common"),
        ("tests/first.rs", "crate"),
        ("tests/second.rs", "crate"),
    ];
    assert_eq!(
        files,
        expected.map(|(file, path)| (file.to_string(), path.to_string()))
    );

    let sizes: Vec<_> = output
        .module_trees
        .iter()
        .map(|tree| tree.modules().len())
        .collect();
    // `src/lib.rs`, `src/main.rs`, the bench, the example, then the tests, each with one `mod common;`
    // and one `mod deep;`.
    assert_eq!(sizes, [1, 1, 1, 1, 5, 5]);
}

#[test]
fn a_file_shared_with_the_library_keeps_the_path_it_has_there() {
    let output = parse(&[
        ("src/lib.rs", "pub mod shared;\n"),
        ("src/shared.rs", "pub fn shared() {}\n"),
        (
            "benches/timed.rs",
            "#[path = \"../src/shared.rs\"]\nmod mounted;\n",
        ),
    ])
    .expect("the package parses");
    let graph = output.merged_graph.as_ref().expect("a graph");
    let shared = graph.modules().iter().find(|module| {
        module
            .file_path()
            .is_some_and(|file| file.ends_with("src/shared.rs"))
    });
    let path = &shared.expect("the shared file").path;
    assert_eq!(path.join("::"), "crate::shared");
}

// A library or a program that cannot be read is an error. A test, example or bench is left out and named.
#[test]
fn a_target_that_cannot_be_read_is_left_out_unless_it_is_a_product() {
    let library = ("src/lib.rs", "pub fn product() {}\n");
    let good = ("tests/good.rs", "mod common;\nfn good() {}\n");
    let common = ("tests/common/mod.rs", "pub fn help() {}\n");
    let broken = "fn broken( {}\n";
    let skipped = |output: &ParserOutput| -> Vec<(String, SynParserError)> {
        let graph = output.merged_graph.as_ref().expect("a graph");
        let skipped = graph.skipped_targets.iter();
        let name = |root: &Path| root.file_name().expect("a file").display().to_string();
        skipped
            .map(|target| (name(&target.root), target.error.clone()))
            .collect()
    };

    let unused = [library, good, common, ("tests/ui/wrong.rs", broken)];
    let output = parse(&unused).expect("no target uses the broken file");
    assert_eq!(
        functions(&output),
        BTreeSet::from(["good", "help", "product"])
    );
    assert!(skipped(&output).is_empty());

    // The root of a target, a file that it uses, one that is missing, and two items with one ID.
    let bad = [
        (vec![("tests/bad.rs", broken)], "bad.rs"),
        (
            vec![
                ("tests/bad.rs", "mod helper;\nfn bad() {}\n"),
                ("tests/helper/mod.rs", broken),
            ],
            "mod.rs",
        ),
        (
            vec![("examples/bad.rs", "#[path = \"gone.rs\"]\nmod gone;\n")],
            "",
        ),
        (
            vec![(
                "benches/bad.rs",
                "#[a::b]\nfn twice() {}\n#[a::c]\nfn twice() {}\n",
            )],
            "",
        ),
    ];
    for (files, broken_file) in bad {
        let files: Vec<_> = [library, good, common].into_iter().chain(files).collect();
        let output = parse(&files).expect("the rest of the package");
        assert_eq!(
            functions(&output),
            BTreeSet::from(["good", "help", "product"])
        );
        let skipped = skipped(&output);
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].0, "bad.rs");
        if !broken_file.is_empty() {
            let SynParserError::Syn { source_path, .. } = &skipped[0].1 else {
                panic!("not a syntax error: {}", skipped[0].1);
            };
            assert!(source_path.ends_with(broken_file), "{source_path:?}");
        }
    }

    for product in ["src/unused.rs", "src/main.rs", "src/bin/tool.rs"] {
        let error = parse(&[library, good, common, (product, broken)]).map(|_| ());
        let Err(SynParserError::PartialParsing { errors, .. }) = error else {
            panic!("{product}: {error:?}");
        };
        assert!(
            matches!(&errors[0], SynParserError::Syn { source_path, .. } if source_path.ends_with(product))
        );
    }
}
