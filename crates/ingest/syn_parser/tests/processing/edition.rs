//! The edition of a package is read once, by discovery.

use std::fs;

use syn_parser::discovery::run_discovery_phase;
use syn_parser::merge_parsed_files;
use syn_parser::parser::analyze_files_parallel;

const MANIFEST: &str = "[package]\nname = \"pkg\"\nversion = \"0.1.0\"\n";

/// `Arc<Fn() + Send>` and `use V` are only valid in edition 2015.
const LIBRARY: &str = "
pub struct V;
pub mod s {
    use V;
    pub fn takes(_: ::std::sync::Arc<Fn() + Send>, _: V) {}
}
";

/// The number of functions and of imports without a link, if `change` happens to the package after discovery.
fn functions_and_gaps(change: impl Fn(&std::path::Path)) -> (usize, usize) {
    let package = tempfile::tempdir().unwrap();
    let manifest = package.path().join("Cargo.toml");
    fs::create_dir(package.path().join("src")).unwrap();
    fs::write(&manifest, format!("{MANIFEST}edition = \"2015\"\n")).unwrap();
    fs::write(package.path().join("src/lib.rs"), LIBRARY).unwrap();
    let found = run_discovery_phase(None, &[package.path().to_path_buf()]).unwrap();
    change(&manifest);

    let parsed: Result<Vec<_>, _> = analyze_files_parallel(&found, 0).into_iter().collect();
    let output = merge_parsed_files(parsed.expect("parses as edition 2015")).expect("links");
    let functions = output.merged_graph.unwrap().graph.functions.len();
    (functions, output.module_trees[0].unresolved_imports().len())
}

#[test]
fn a_manifest_that_changes_after_discovery_does_not_mix_editions() {
    assert_eq!(functions_and_gaps(|_| ()), (1, 0));
    let remove = |manifest: &std::path::Path| fs::remove_file(manifest).unwrap();
    assert_eq!(functions_and_gaps(remove), (1, 0));
    let newer = format!("{MANIFEST}edition = \"2021\"\n");
    let rewrite = |manifest: &std::path::Path| fs::write(manifest, &newer).unwrap();
    assert_eq!(functions_and_gaps(rewrite), (1, 0));
}
