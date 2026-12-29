//! Tests for `ModuleNode`. The rows are in `crates/test-tables/src/tables/modules.rs`.
//!
//! They cover every module in `file_dir_detection`, `fixture_nodes` and `fixture_types`: each file, each
//! `mod name { .. }` and each `mod name;`. `fixture_rare_items/src/modules.rs` is a file with a condition, and has a
//! module with attributes and docs on both sides of the brace.
//!
//! Every value is compared; the items and imports of a module by their names.
//! `a_change_of_any_value_of_a_module_is_reported` in `changes.rs` proves it. The tests at the end of this file say that
//! the names belong to the right nodes.
//!
//! These are modules as each file is parsed by itself. What merging the files changes, such as the path of a file that
//! `#[path]` mounts, is tested in `uuid_phase3_resolution/`.

use ploke_test_tables::fixtures::fixture_names;
use ploke_test_tables::tables::MODULES;
use ploke_test_tables::{paranoid_test_fields_and_values, parsed_fixture};
use syn_parser::parser::ParsedCodeGraph;
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::nodes::{ModuleNode, PrimaryNodeId};
use syn_parser::parser::relations::SyntacticRelation;

// macro-related imports

paranoid_test_fields_and_values!(
    node_decl_main_rs_top_pub_mod,
    "decl::main_rs::top_pub_mod",
    MODULES
);
paranoid_test_fields_and_values!(
    node_file_top_pub_mod_rs_top_pub_mod,
    "file::top_pub_mod_rs::top_pub_mod",
    MODULES
);
paranoid_test_fields_and_values!(
    node_decl_main_rs_top_priv_mod,
    "decl::main_rs::top_priv_mod",
    MODULES
);
paranoid_test_fields_and_values!(
    node_file_top_priv_mod_rs_top_priv_mod,
    "file::top_priv_mod_rs::top_priv_mod",
    MODULES
);
paranoid_test_fields_and_values!(
    node_decl_main_rs_crate_visible_mod,
    "decl::main_rs::crate_visible_mod",
    MODULES
);
paranoid_test_fields_and_values!(
    node_file_crate_visible_mod_rs_crate_visible_mod,
    "file::crate_visible_mod_rs::crate_visible_mod",
    MODULES
);
paranoid_test_fields_and_values!(
    node_decl_main_rs_logical_name,
    "decl::main_rs::logical_name",
    MODULES
);
paranoid_test_fields_and_values!(
    node_file_custom_path_real_file_rs_real_file,
    "file::custom_path_real_file_rs::real_file",
    MODULES
);
paranoid_test_fields_and_values!(
    node_inline_main_rs_inline_pub_mod,
    "inline::main_rs::inline_pub_mod",
    MODULES
);
paranoid_test_fields_and_values!(
    node_inline_main_rs_inline_priv_mod,
    "inline::main_rs::inline_priv_mod",
    MODULES
);
paranoid_test_fields_and_values!(
    node_decl_main_rs_example_mod,
    "decl::main_rs::example_mod",
    MODULES
);
paranoid_test_fields_and_values!(
    node_file_example_mod_mod_rs_example_mod,
    "file::example_mod_mod_rs::example_mod",
    MODULES
);
paranoid_test_fields_and_values!(
    node_decl_example_mod_mod_rs_example_submod,
    "decl::example_mod_mod_rs::example_submod",
    MODULES
);
paranoid_test_fields_and_values!(
    node_file_example_mod_example_submod_mod_rs_example_submod,
    "file::example_mod_example_submod_mod_rs::example_submod",
    MODULES
);
paranoid_test_fields_and_values!(
    node_decl_example_mod_mod_rs_example_private_submod,
    "decl::example_mod_mod_rs::example_private_submod",
    MODULES
);
paranoid_test_fields_and_values!(node_file_main_rs_crate, "file::main_rs::crate", MODULES);
paranoid_test_fields_and_values!(
    node_decl_example_mod_example_private_submod_subsubmod_subsubsubmod_mod_rs_deeply_nested_mod,
    "decl::example_mod_example_private_submod_subsubmod_subsubsubmod_mod_rs::deeply_nested_mod",
    MODULES
);
paranoid_test_fields_and_values!(node_file_example_mod_example_private_submod_subsubmod_subsubsubmod_deeply_nested_mod_mod_rs_deeply_nested_mod, "file::example_mod_example_private_submod_subsubmod_subsubsubmod_deeply_nested_mod_mod_rs::deeply_nested_mod", MODULES);
paranoid_test_fields_and_values!(node_decl_example_mod_example_private_submod_subsubmod_subsubsubmod_deeply_nested_mod_mod_rs_deeply_nested_file, "decl::example_mod_example_private_submod_subsubmod_subsubsubmod_deeply_nested_mod_mod_rs::deeply_nested_file", MODULES);
paranoid_test_fields_and_values!(node_file_example_mod_example_private_submod_subsubmod_subsubsubmod_deeply_nested_mod_deeply_nested_file_rs_deeply_nested_file, "file::example_mod_example_private_submod_subsubmod_subsubsubmod_deeply_nested_mod_deeply_nested_file_rs::deeply_nested_file", MODULES);

/// What `CheckedBy::NeverFilled` stands for. When something fills `exports`, the tables have to compare it.
#[test]
pub(super) fn no_module_has_exports() {
    for fixture in ["file_dir_detection", "fixture_nodes", "fixture_types"] {
        let modules = parsed_fixture(fixture)
            .iter()
            .flat_map(|file| file.modules());
        for module in modules {
            assert_eq!(module.exports, [], "{fixture}: {}", module.path.join("::"));
        }
    }
}

/// `mod name;` has no contents of its own.
#[test]
fn no_module_declaration_has_imports() {
    let files = parsed_fixture("file_dir_detection").iter();
    let modules = files.flat_map(|file| file.modules());
    let declarations: Vec<_> = modules.filter(|module| module.is_decl()).collect();
    assert!(!declarations.is_empty());
    for module in declarations {
        assert_eq!(module.imports, [], "{}", module.path.join("::"));
    }
}

/// The tables compare the names in `items`. This says that they are the right nodes.
#[test]
fn the_items_of_a_module_are_those_it_contains() {
    for fixture in fixture_names() {
        for file in parsed_fixture(&fixture) {
            for module in file.modules() {
                let contained = contained(file, module);
                let items = module.items().unwrap_or_default();
                assert_eq!(items, contained, "{fixture}: {}", module.path.join("::"));
            }
        }
    }
}

/// Part of what `CheckedBy::OwnRow` stands for: `imports` holds a copy of each node, and the tables look at the nodes in
/// the graph.
#[test]
pub(super) fn the_imports_of_a_module_are_those_of_the_graph() {
    for fixture in fixture_names() {
        for file in parsed_fixture(&fixture) {
            for module in file.modules() {
                let contained = contained(file, module);
                let imports = file.use_statements().iter();
                let imports = imports.filter(|import| contained.contains(&import.id.into()));
                let copies: Vec<_> = module.imports.iter().collect();
                let imports: Vec<_> = imports.collect();
                assert_eq!(copies, imports, "{fixture}: {}", module.path.join("::"));
            }
        }
    }
}

fn contained(file: &ParsedCodeGraph, module: &ModuleNode) -> Vec<PrimaryNodeId> {
    let targets = file
        .relations()
        .iter()
        .filter_map(|relation| match relation {
            SyntacticRelation::Contains { source, target } if *source == module.id => Some(*target),
            _ => None,
        });
    targets.collect()
}
