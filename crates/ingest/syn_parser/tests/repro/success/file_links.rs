//! Valid Rust in which a file's place on disk suggests the path of another module.
//!
//! These failed with a duplicate path until the path of a file came from the `mod` declarations that
//! lead to it. See
//! [KL-004](../../../../../../docs/design/known_limitations/KL-004-nested-main-rs-logical-path.md).

use std::path::Path;

use ploke_common::workspace_root;
use syn_parser::parse_workspace;
use syn_parser::parser::graph::GraphAccess;

use crate::repro::validate_fixture;

/// The path and the file of each file module, sorted by file.
fn file_modules(workspace: &str, member: &str) -> Vec<(String, String)> {
    let workspace = workspace_root()
        .join("tests/fixture_workspace")
        .join(workspace);
    let member = workspace.join(member);
    validate_fixture(&member);

    let selected: [&Path; 1] = [&member];
    let mut parsed = parse_workspace(&workspace, Some(&selected)).expect("workspace parses");
    let output = &mut parsed.crates[0].parser_output;
    let graph = output.extract_merged_graph().expect("merged graph");
    let files = graph.modules().iter().filter_map(|module| {
        let file = module.file_path_relative_to(&member.join("src"))?;
        Some((module.path().join("::"), file.display().to_string()))
    });
    let mut files: Vec<_> = files.collect();
    files.sort_by(|a, b| a.1.cmp(&b.1));
    files
}

fn expected(files: &[(&str, &str)]) -> Vec<(String, String)> {
    let files = files.iter().map(|(a, b)| (a.to_string(), b.to_string()));
    files.collect()
}

// Shape from `linera-service` in `linera-io/linera-protocol`: the library declares `mod cli;`, and a
// program has its root file in the same folder. The two are in different targets.
#[test]
fn a_program_beside_a_module_of_the_library() {
    assert_eq!(
        file_modules("ws_fixture_03_cli_collision", "member_cli_collision"),
        expected(&[
            ("crate::cli", "cli/main.rs"),
            ("crate::cli", "cli/mod.rs"),
            ("crate", "lib.rs"),
        ])
    );
}

// Shape from `rslib` in `ankitects/anki`: `mod main;` in `scheduler/queue/mod.rs`.
#[test]
fn a_module_named_main() {
    assert_eq!(
        file_modules(
            "ws_fixture_02_assoc_local_enum_ids",
            "member_scheduler_queue_repro"
        ),
        expected(&[
            ("crate", "lib.rs"),
            ("crate::scheduler", "scheduler/mod.rs"),
            ("crate::scheduler::queue::main", "scheduler/queue/main.rs"),
            ("crate::scheduler::queue", "scheduler/queue/mod.rs"),
        ])
    );
}
