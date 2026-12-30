//! A package's library and binaries are linked separately and kept in one graph.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use itertools::Itertools;
use ploke_common::fixtures_crates_dir;
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::nodes::AsAnyNodeId;
use syn_parser::resolve::RelationIndexer;
use syn_parser::{ParserOutput, try_run_phases_and_merge};

pub(super) fn parsed_package(files: &[(&str, &str)]) -> (tempfile::TempDir, ParserOutput) {
    let tmp = tempfile::tempdir().unwrap();
    let manifest = "[package]\nname = \"pkg\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    fs::write(tmp.path().join("Cargo.toml"), manifest).unwrap();
    for (path, source) in files {
        let path = tmp.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }
    let output = try_run_phases_and_merge(tmp.path()).expect("package parses");
    (tmp, output)
}

pub(super) fn function_names(output: &ParserOutput) -> Vec<&str> {
    let graph = output.merged_graph.as_ref().expect("merged graph");
    let names = graph.functions().iter().map(|f| f.name.as_str());
    names.sorted().collect()
}

fn tree_roots(output: &ParserOutput, package: &Path) -> Vec<String> {
    let graph = output.merged_graph.as_ref().expect("merged graph");
    output
        .module_trees
        .iter()
        .map(|tree| graph.get_module(tree.root()).expect("root is in the graph"))
        .map(|root| root.file_path().expect("root is a file"))
        .map(|path| path.strip_prefix(package).unwrap().display().to_string())
        .collect()
}

#[test]
fn library_and_binaries_are_all_kept() {
    let (tmp, output) = parsed_package(&[
        ("src/lib.rs", "pub mod only_lib;\npub fn in_lib() {}\n"),
        ("src/only_lib.rs", "pub fn in_lib_module() {}\n"),
        ("src/main.rs", "mod only_main;\nfn main() {}\n"),
        ("src/only_main.rs", "pub fn in_main_module() {}\n"),
        ("src/bin/tool/main.rs", "mod helper;\nfn tool() {}\n"),
        ("src/bin/tool/helper.rs", "pub fn in_tool_module() {}\n"),
        (
            "src/unreached.rs",
            "pub mod below;\npub fn in_no_target() {}\n",
        ),
        ("src/unreached/below.rs", "pub fn below_no_target() {}\n"),
    ]);

    assert_eq!(
        function_names(&output),
        [
            "in_lib",
            "in_lib_module",
            "in_main_module",
            "in_tool_module",
            "main",
            "tool"
        ]
    );
    assert_eq!(
        tree_roots(&output, tmp.path()),
        ["src/bin/tool/main.rs", "src/lib.rs", "src/main.rs"]
    );
}

#[test]
fn a_file_used_by_two_targets_is_kept_for_each() {
    let (_tmp, output) = parsed_package(&[
        ("src/lib.rs", "pub mod shared;\n"),
        ("src/main.rs", "mod shared;\nfn main() {}\n"),
        ("src/shared.rs", "pub fn ping() {}\n"),
    ]);

    assert_eq!(function_names(&output), ["main", "ping", "ping"]);
    let graph = output.merged_graph.as_ref().unwrap();
    let pings = graph.functions().iter().filter(|f| f.name == "ping");
    let pings: HashSet<_> = pings.map(|ping| ping.id.as_any()).collect();
    assert_eq!((pings.len(), output.module_trees.len()), (2, 2));
    for tree in &output.module_trees {
        let parents = |ping| tree.get_iter_relations_to(ping).count();
        assert_eq!(
            pings.iter().map(parents).sum::<usize>(),
            1,
            "one is in each target"
        );
    }
}

#[test]
fn fixture_with_the_same_names_in_library_and_binary() {
    let output = try_run_phases_and_merge(&fixtures_crates_dir().join("fixture_multi_target_cu"))
        .expect("fixture parses");
    assert_eq!(
        function_names(&output),
        [
            "bin_only",
            "bin_or_lib",
            "bin_or_lib",
            "lib_only",
            "main",
            "semi_private_bin"
        ]
    );
}
