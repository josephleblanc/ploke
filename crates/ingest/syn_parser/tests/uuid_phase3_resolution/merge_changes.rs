//! Linking the files of a package changes nothing in what the parser read, except what is listed here. So the tables of
//! rows, which check the files one by one, hold for the linked graph too.

use std::collections::BTreeMap;

use crate::uuid_phase2_partial_graphs::both_visitors::{fixture_packages, parsed, printed};
use syn_parser::parser::graph::CodeGraph;
use syn_parser::parser::nodes::{ModuleNodeId, UnreadCause, UnreadItem};
use syn_parser::{GraphAccess, try_run_phases_and_merge};

/// The files that no active `mod` names, so linking leaves them out. rustc does not read them either.
const LEFT_OUT: &[(&str, &[&str])] = &[
    (
        "file_dir_detection",
        &[
            "src/example_mod/example_private_submod/subsubmod/subsubsubmod/not_in_mod_deep.rs",
            "src/example_mod/not_in_mod.rs",
            "src/second_sibling.rs",
        ],
    ),
    ("fixture_conflation", &["src/cfg_file_not_a.rs"]),
    ("fixture_nodes", &["src/new_test_module.rs"]),
    ("fixture_nodes_copy", &["src/new_test_module.rs"]),
    // `#[path]` on a module with a body only says where its files are.
    ("fixture_spp_edge_cases", &["src/inline_path_target.rs"]),
    (
        "fixture_spp_edge_cases_no_cfg",
        &["src/inline_path_target.rs"],
    ),
];

/// Lines such as `mod name;` whose file is missing. One file alone cannot tell.
const WITHOUT_FILE: &[(&str, &str)] = &[("fixture_path_resolution", "mod common_import_mod ;")];

/// Linking knows the `mod` that names a file, and corrects the name and the path that were guessed from its place.
fn with_names(
    mut file: CodeGraph,
    names: &BTreeMap<ModuleNodeId, (String, Vec<String>)>,
) -> CodeGraph {
    for module in &mut file.modules {
        (module.name, module.path) = names[&module.id].clone();
    }
    file
}

#[test]
fn linking_changes_only_names_of_modules_and_leaves_out_unnamed_files() {
    let mut left_out: Vec<(String, Vec<String>)> = Vec::new();
    let mut without_file: Vec<(String, String)> = Vec::new();
    for (name, root) in fixture_packages() {
        let mut output =
            try_run_phases_and_merge(&root).unwrap_or_else(|error| panic!("{name}: {error}"));
        let mut merged = output.extract_merged_graph().expect("a graph");
        let modules = merged.modules().iter();
        let names = modules.map(|node| (node.id, (node.name.clone(), node.path.clone())));
        let names: BTreeMap<_, _> = names.collect();

        let mut before = Vec::new();
        let mut unnamed = Vec::new();
        for file in parsed(&root) {
            if file
                .modules()
                .iter()
                .any(|module| names.contains_key(&module.id))
            {
                before.extend(printed(&with_names(file.graph, &names)));
            } else {
                let path = file
                    .file_path
                    .strip_prefix(&root)
                    .expect("a file of the package");
                unnamed.push(path.display().to_string());
            }
        }
        let unread = std::mem::take(&mut merged.graph.unread_items).into_iter();
        let (missing, unread) =
            unread.partition(|item| matches!(item.cause, UnreadCause::NoFile(_)));
        merged.graph.unread_items = unread;
        let missing: Vec<UnreadItem> = missing;
        without_file.extend(missing.into_iter().map(|item| (name.clone(), item.text)));
        let mut after = printed(&merged.graph);
        for node in before {
            let place = after.iter().position(|other| *other == node);
            let place =
                place.unwrap_or_else(|| panic!("{name}: changed or lost by linking:\n{node}"));
            after.swap_remove(place);
        }
        assert!(
            after.is_empty(),
            "{name}: made by linking:\n{}",
            after.join("\n")
        );
        if !unnamed.is_empty() {
            left_out.push((name, unnamed));
        }
    }
    let expected = LEFT_OUT.iter().map(|(name, files)| {
        let files = files.iter().map(|file| file.to_string());
        (name.to_string(), files.collect())
    });
    assert_eq!(left_out, expected.collect::<Vec<_>>());
    let expected = WITHOUT_FILE.iter();
    let expected = expected.map(|(name, text)| (name.to_string(), text.to_string()));
    assert_eq!(without_file, expected.collect::<Vec<_>>());
}
