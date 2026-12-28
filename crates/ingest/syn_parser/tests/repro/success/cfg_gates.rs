//! Valid Rust that declares one module twice under conditions that exclude each other.
//!
//! These failed with a duplicate path until conditions were evaluated. See
//! [KL-003](../../../../../../docs/design/known_limitations/KL-003-cfg-disjoint-duplicate-inline-mod.md).

use std::path::Path;

use ploke_common::workspace_root;
use syn_parser::parse_workspace;
use syn_parser::parser::ParsedCodeGraph;
use syn_parser::parser::graph::{GraphAccess, GraphNode};

use crate::repro::validate_fixture;

fn parsed_member(member: &str) -> ParsedCodeGraph {
    let workspace =
        workspace_root().join("tests/fixture_workspace/ws_fixture_02_assoc_local_enum_ids");
    let member = workspace.join(member);
    validate_fixture(&member);

    let selected: [&Path; 1] = [&member];
    let mut parsed = parse_workspace(&workspace, Some(&selected)).expect("workspace parses");
    let output = &mut parsed.crates[0].parser_output;
    output.extract_merged_graph().expect("merged graph")
}

/// The conditions on each definition of the module `name`.
fn definition_cfgs(graph: &ParsedCodeGraph, name: &str) -> Vec<Vec<String>> {
    let modules = graph.modules().iter();
    modules
        .filter(|module| module.name == name && module.is_inline())
        .map(|module| module.cfgs().to_vec())
        .collect()
}

// Shape from `aim-downloader` in `TabbyML/tabby`, `src/untildify.rs`.
#[test]
fn test_modules_for_two_platforms() {
    let graph = parsed_member("member_cfg_test_mods_repro");
    assert_eq!(
        definition_cfgs(&graph, "tests"),
        [["any (unix , target_os = \"redox\")", "test"]]
    );
}

// Shape from `rustix`, `src/backend/libc/c.rs`.
#[test]
fn modules_for_two_c_libraries() {
    let graph = parsed_member("member_cfg_duplicate_mods_repro");
    assert_eq!(
        definition_cfgs(&graph, "readwrite_pv64v2"),
        [["all (target_os = \"linux\" , target_env = \"gnu\")"]]
    );
}
