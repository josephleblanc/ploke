//! `typenum` has types nested about 60 levels deep, which overflowed the 2 MB stack of the parsing threads and
//! aborted the program (F24). rustc accepts 128 levels by default.

use syn_parser::resolve::type_resolution_v2::resolve_types_of_trees;
use syn_parser::{GraphAccess, try_run_phases_and_merge};

#[test]
fn a_deeply_nested_type_does_not_overflow_the_stack() {
    let depth = 200;
    for edition in ["2015", "2021"] {
        let dir = tempfile::tempdir().expect("temporary folder");
        let manifest =
            format!("[package]\nname = \"deep\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
        let (open, close) = ("W<".repeat(depth), ">".repeat(depth));
        let text = format!("pub struct W<T>(T);\npub type Deep = {open}u8{close};\n");
        std::fs::create_dir(dir.path().join("src")).expect("folder");
        std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
        std::fs::write(dir.path().join("src/lib.rs"), text).expect("source file");

        let output = try_run_phases_and_merge(dir.path()).expect("the package parses");
        let graph = output.merged_graph.as_ref().expect("a graph");
        assert_eq!(graph.defined_types().len(), 2);
        let reports = resolve_types_of_trees(graph, &output.module_trees).expect("types");
        assert!(reports[0].relations.len() > depth, "edition {edition}");
    }
}
