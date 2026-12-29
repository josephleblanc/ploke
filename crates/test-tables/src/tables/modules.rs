//! Modules: files, `mod name { .. }` and `mod name;`.

use std::sync::LazyLock;

use ploke_core::ItemKind;
use syn_parser::parser::expect::ExpectedModuleDef;
use syn_parser::parser::nodes::{Attribute, ExpectedModuleNode, ModDisc, ModuleNode};
use syn_parser::parser::types::VisibilityKind;

use crate::ParanoidArgs;
use crate::table::{Row, Table, row};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 89] = [
    "fixture_types/src/lib.rs crate",
    "fixture_types/src/lib.rs crate::func",
    "fixture_types/src/lib.rs crate::duplicate_names",
    "fixture_types/src/lib.rs crate::duplicate_names::duplicate_names",
    "fixture_types/src/func/mod.rs crate::func::return_types",
    "fixture_types/src/func/mod.rs crate::func",
    "fixture_types/src/func/return_types.rs crate::func::return_types",
    "fixture_types/src/func/return_types.rs crate::func::return_types::restricted_duplicate",
    "fixture_nodes/src/lib.rs crate",
    "fixture_nodes/src/lib.rs crate::const_static",
    "fixture_nodes/src/lib.rs crate::enums",
    "fixture_nodes/src/lib.rs crate::impls",
    "fixture_nodes/src/lib.rs crate::imports",
    "fixture_nodes/src/lib.rs crate::macros",
    "fixture_nodes/src/lib.rs crate::structs",
    "fixture_nodes/src/lib.rs crate::traits",
    "fixture_nodes/src/lib.rs crate::type_alias",
    "fixture_nodes/src/lib.rs crate::unions",
    "fixture_nodes/src/const_static.rs crate::const_static",
    "fixture_nodes/src/const_static.rs crate::const_static::inner_mod",
    "fixture_nodes/src/enums.rs crate::enums",
    "fixture_nodes/src/impls.rs crate::impls",
    "fixture_nodes/src/impls.rs crate::impls::inner",
    "fixture_nodes/src/imports.rs crate::imports",
    "fixture_nodes/src/imports.rs crate::imports::trait_chain",
    "fixture_nodes/src/imports.rs crate::imports::trait_chain_stage",
    "fixture_nodes/src/imports.rs crate::imports::sub_imports",
    "fixture_nodes/src/imports.rs crate::imports::sub_imports::nested_sub",
    "fixture_nodes/src/imports.rs crate::imports::sub_imports::restricted_scope",
    "fixture_nodes/src/macros.rs crate::macros",
    "fixture_nodes/src/new_test_module.rs crate::new_test_module",
    "fixture_nodes/src/new_test_module.rs crate::new_test_module::tests #[cfg(test)]",
    "fixture_nodes/src/structs.rs crate::structs",
    "fixture_nodes/src/traits.rs crate::traits",
    "fixture_nodes/src/traits.rs crate::traits::inner",
    "fixture_nodes/src/type_alias.rs crate::type_alias",
    "fixture_nodes/src/type_alias.rs crate::type_alias::inner",
    "fixture_nodes/src/unions.rs crate::unions",
    "fixture_nodes/src/unions.rs crate::unions::inner",
    "file_dir_detection/src/main.rs crate::inline_pub_mod::inline_nested_priv",
    "file_dir_detection/src/main.rs crate::inline_pub_mod::inline_nested_priv::inline_nested_pub_in_priv",
    "file_dir_detection/src/main.rs crate::inline_pub_mod::super_visible_inline",
    "file_dir_detection/src/main.rs crate::inline_priv_mod::inline_nested_pub",
    "file_dir_detection/src/crate_visible_mod.rs crate::crate_visible_mod::nested_priv",
    "file_dir_detection/src/crate_visible_mod.rs crate::crate_visible_mod::nested_crate_vis",
    "file_dir_detection/src/custom_path/real_file.rs crate::custom_path::real_file::nested_in_real_file",
    "file_dir_detection/src/example_mod/example_private_submod/mod.rs crate::example_mod::example_private_submod",
    "file_dir_detection/src/example_mod/example_private_submod/mod.rs crate::example_mod::example_private_submod::public_submod_private_parent",
    "file_dir_detection/src/example_mod/example_private_submod/mod.rs crate::example_mod::example_private_submod::very_private_submod",
    "file_dir_detection/src/example_mod/example_private_submod/mod.rs crate::example_mod::example_private_submod::subsubmod",
    "file_dir_detection/src/example_mod/example_private_submod/public_submod_private_parent.rs crate::example_mod::example_private_submod::public_submod_private_parent",
    "file_dir_detection/src/example_mod/example_private_submod/subsubmod/mod.rs crate::example_mod::example_private_submod::subsubmod",
    "file_dir_detection/src/example_mod/example_private_submod/subsubmod/mod.rs crate::example_mod::example_private_submod::subsubmod::subsubsubmod",
    "file_dir_detection/src/example_mod/example_private_submod/subsubmod/subsubsubmod/mod.rs crate::example_mod::example_private_submod::subsubmod::subsubsubmod",
    "file_dir_detection/src/example_mod/example_private_submod/subsubmod/subsubsubmod/not_in_mod_deep.rs crate::example_mod::example_private_submod::subsubmod::subsubsubmod::not_in_mod_deep",
    "file_dir_detection/src/example_mod/example_private_submod/very_private_submod.rs crate::example_mod::example_private_submod::very_private_submod",
    "file_dir_detection/src/example_mod/example_submod/mod.rs crate::example_mod::example_submod::submod_sibling_one",
    "file_dir_detection/src/example_mod/example_submod/mod.rs crate::example_mod::example_submod::submod_sibling_private",
    "file_dir_detection/src/example_mod/example_submod/mod.rs crate::example_mod::example_submod::submod_sibling_two",
    "file_dir_detection/src/example_mod/example_submod/submod_sibling_one.rs crate::example_mod::example_submod::submod_sibling_one",
    "file_dir_detection/src/example_mod/example_submod/submod_sibling_private.rs crate::example_mod::example_submod::submod_sibling_private",
    "file_dir_detection/src/example_mod/example_submod/submod_sibling_two.rs crate::example_mod::example_submod::submod_sibling_two",
    "file_dir_detection/src/example_mod/mod.rs crate::example_mod::mod_sibling_one",
    "file_dir_detection/src/example_mod/mod.rs crate::example_mod::mod_sibling_two",
    "file_dir_detection/src/example_mod/mod.rs crate::example_mod::mod_sibling_private",
    "file_dir_detection/src/example_mod/mod_sibling_one.rs crate::example_mod::mod_sibling_one",
    "file_dir_detection/src/example_mod/mod_sibling_private.rs crate::example_mod::mod_sibling_private",
    "file_dir_detection/src/example_mod/mod_sibling_two.rs crate::example_mod::mod_sibling_two",
    "file_dir_detection/src/example_mod/not_in_mod.rs crate::example_mod::not_in_mod",
    "file_dir_detection/src/second_sibling.rs crate::second_sibling",
    "file_dir_detection/src/second_sibling.rs crate::second_sibling::not_child_of_main_dir",
    "file_dir_detection/src/second_sibling.rs crate::second_sibling::not_child_of_main_dir_with_imports",
    "file_dir_detection/src/second_sibling.rs crate::second_sibling::private_module",
    "file_dir_detection/src/second_sibling.rs crate::second_sibling::public_module",
    "file_dir_detection/src/second_sibling.rs crate::second_sibling::outer",
    "file_dir_detection/src/second_sibling.rs crate::second_sibling::outer::middle",
    "file_dir_detection/src/second_sibling.rs crate::second_sibling::outer::middle::inner",
    "file_dir_detection/src/second_sibling.rs crate::second_sibling::intermediate",
    "file_dir_detection/src/second_sibling.rs crate::second_sibling::alias_module",
    "file_dir_detection/src/top_priv_mod/nested_priv_in_priv.rs crate::top_priv_mod::nested_priv_in_priv",
    "file_dir_detection/src/top_priv_mod/nested_pub_in_priv.rs crate::top_priv_mod::nested_pub_in_priv",
    "file_dir_detection/src/top_priv_mod.rs crate::top_priv_mod::nested_pub_in_priv",
    "file_dir_detection/src/top_priv_mod.rs crate::top_priv_mod::nested_priv_in_priv",
    "file_dir_detection/src/top_pub_mod/nested_priv.rs crate::top_pub_mod::nested_priv",
    "file_dir_detection/src/top_pub_mod/nested_pub.rs crate::top_pub_mod::nested_pub",
    "file_dir_detection/src/top_pub_mod/path_visible_mod.rs crate::top_pub_mod::path_visible_mod",
    "file_dir_detection/src/top_pub_mod.rs crate::top_pub_mod::nested_pub",
    "file_dir_detection/src/top_pub_mod.rs crate::top_pub_mod::nested_priv",
    "file_dir_detection/src/top_pub_mod.rs crate::top_pub_mod::path_visible_mod",
];

pub static MODULES: LazyLock<Table<ModuleNode>> = LazyLock::new(|| Table::new(&MISSING, rows()));

fn rows() -> Vec<Row<ModuleNode>> {
    vec![
        // Test case: `pub mod top_pub_mod;` (declaration in main.rs)
        // Key format: "decl::{file_where_decl_is}::{module_name_at_decl}"
        row(
            "decl::main_rs::top_pub_mod",
            ParanoidArgs {
                fixture: "file_dir_detection",
                relative_file_path: "src/main.rs", // Declaration is in main.rs
                ident: "top_pub_mod",
                expected_path: &["crate"], // Parent module is the crate root
                item_kind: ItemKind::Module,
                expected_cfg: None,
            },
            ExpectedModuleNode {
                name: "top_pub_mod",                // Name of the module as declared
                path: vec!["crate", "top_pub_mod"], // Canonical path of the module
                visibility: VisibilityKind::Public, // Visibility of the `mod ...;` statement
                attributes: vec![],
                docstring: None,
                imports_count: 0, // Declarations should have 0 imports
                exports_count: 0,
                tracking_hash_is_some: true, // Declarations have a tracking hash
                module_def: ExpectedModuleDef {
                    mod_disc: ModDisc::Declaration,
                    expected_file_path_suffix: None, // Not FileBased
                    items_count: 0, // Declarations don't have items in ModuleNode.items directly
                    file_attrs_count: 0, // Not FileBased
                    file_docs_is_some: false, // Not FileBased
                },
                cfgs: vec![],
            },
        ),
        // Test case: `top_pub_mod` (definition in top_pub_mod.rs)
        // Key format: "file::{path_to_definition_file}::{module_name_as_per_file_rules}"
        row(
            "file::top_pub_mod_rs::top_pub_mod",
            ParanoidArgs {
                fixture: "file_dir_detection",
                relative_file_path: "src/top_pub_mod.rs", // Definition is in this file
                ident: "top_pub_mod",                     // The name of the module itself
                expected_path: &["crate"], // The path of the module's parent defaults to "crate" itself
                item_kind: ItemKind::Module,
                expected_cfg: None,
            },
            ExpectedModuleNode {
                name: "top_pub_mod", // Name of the module (often from file stem or parent decl)
                path: vec!["crate", "top_pub_mod"], // Canonical path
                visibility: VisibilityKind::Inherited, // File-level module definitions have inherited visibility
                attributes: vec![],
                docstring: None,
                imports_count: 0, // No imports directly in top_pub_mod.rs
                exports_count: 0,
                tracking_hash_is_some: true, // File-level root module definitions don't have a separate tracking hash in current impl
                module_def: ExpectedModuleDef {
                    mod_disc: ModDisc::FileBased,
                    expected_file_path_suffix: Some("file_dir_detection/src/top_pub_mod.rs"), // Relative to fixture root
                    items_count: 6, // top_pub_func, duplicate_name, top_pub_priv_func, mod nested_pub, mod nested_priv, mod path_visible_mod
                    file_attrs_count: 0, // No file-level attributes in top_pub_mod.rs
                    file_docs_is_some: false, // No file-level doc comments in top_pub_mod.rs
                },
                cfgs: vec![],
            },
        ),
        // --- main.rs declarations ---
        row(
            "decl::main_rs::top_priv_mod",
            ParanoidArgs {
                fixture: "file_dir_detection",
                relative_file_path: "src/main.rs",
                ident: "top_priv_mod",
                expected_path: &["crate"],
                item_kind: ItemKind::Module,
                expected_cfg: None,
            },
            ExpectedModuleNode {
                name: "top_priv_mod",
                path: vec!["crate", "top_priv_mod"],
                visibility: VisibilityKind::Inherited,
                attributes: vec![],
                docstring: None,
                imports_count: 0,
                exports_count: 0,
                tracking_hash_is_some: true,
                module_def: ExpectedModuleDef {
                    mod_disc: ModDisc::Declaration,
                    expected_file_path_suffix: None,
                    items_count: 0,
                    file_attrs_count: 0,
                    file_docs_is_some: false,
                },
                cfgs: vec![],
            },
        ),
        row(
            "decl::main_rs::crate_visible_mod",
            ParanoidArgs {
                fixture: "file_dir_detection",
                relative_file_path: "src/main.rs",
                ident: "crate_visible_mod",
                expected_path: &["crate"],
                item_kind: ItemKind::Module,
                expected_cfg: None,
            },
            ExpectedModuleNode {
                name: "crate_visible_mod",
                path: vec!["crate", "crate_visible_mod"], // in src/main.rs
                visibility: VisibilityKind::Crate,        // pub(crate)
                attributes: vec![],
                docstring: None,
                imports_count: 0,
                exports_count: 0,
                tracking_hash_is_some: true,
                module_def: ExpectedModuleDef {
                    mod_disc: ModDisc::Declaration,
                    expected_file_path_suffix: None,
                    items_count: 0,
                    file_attrs_count: 0,
                    file_docs_is_some: false,
                },
                cfgs: vec![],
            },
        ),
        row(
            "decl::main_rs::logical_name",
            ParanoidArgs {
                fixture: "file_dir_detection",
                relative_file_path: "src/main.rs",
                ident: "logical_name",
                expected_path: &["crate"],
                item_kind: ItemKind::Module,
                expected_cfg: None,
            },
            ExpectedModuleNode {
                name: "logical_name",
                path: vec!["crate", "logical_name"],
                visibility: VisibilityKind::Public,
                attributes: vec![new_path_attribute("custom_path/real_file.rs")],
                docstring: None,
                imports_count: 0,
                exports_count: 0,
                tracking_hash_is_some: true,
                module_def: ExpectedModuleDef {
                    mod_disc: ModDisc::Declaration,
                    expected_file_path_suffix: None,
                    items_count: 0,
                    file_attrs_count: 0,
                    file_docs_is_some: false,
                },
                cfgs: vec![],
            },
        ),
        row(
            "decl::main_rs::example_mod",
            ParanoidArgs {
                fixture: "file_dir_detection",
                relative_file_path: "src/main.rs",
                ident: "example_mod",
                expected_path: &["crate"],
                item_kind: ItemKind::Module,
                expected_cfg: None,
            },
            ExpectedModuleNode {
                name: "example_mod",
                path: vec!["crate", "example_mod"],
                visibility: VisibilityKind::Public,
                attributes: vec![],
                docstring: None,
                imports_count: 0,
                exports_count: 0,
                tracking_hash_is_some: true,
                module_def: ExpectedModuleDef {
                    mod_disc: ModDisc::Declaration,
                    expected_file_path_suffix: None,
                    items_count: 0,
                    file_attrs_count: 0,
                    file_docs_is_some: false,
                },
                cfgs: vec![],
            },
        ),
        // --- main.rs inline definitions ---
        row(
            "inline::main_rs::inline_pub_mod",
            ParanoidArgs {
                fixture: "file_dir_detection",
                relative_file_path: "src/main.rs",
                ident: "inline_pub_mod",
                expected_path: &["crate"],
                item_kind: ItemKind::Module,
                expected_cfg: Some(&["test"]),
            },
            ExpectedModuleNode {
                name: "inline_pub_mod",
                path: vec!["crate", "inline_pub_mod"],
                visibility: VisibilityKind::Public,
                attributes: vec![], // cfg(test) is extracted to cfgs
                docstring: Some("An inline public module doc comment."),
                imports_count: 1, // use std::collections::HashMap;
                exports_count: 0,
                tracking_hash_is_some: true,
                module_def: ExpectedModuleDef {
                    mod_disc: ModDisc::Inline,
                    expected_file_path_suffix: None,
                    items_count: 5, // HashMap import, inline_pub_func, duplicate_name, inline_nested_priv decl, super_visible_inline decl
                    file_attrs_count: 0,
                    file_docs_is_some: false,
                },
                cfgs: vec!["test"],
            },
        ),
        row(
            "inline::main_rs::inline_priv_mod",
            ParanoidArgs {
                fixture: "file_dir_detection",
                relative_file_path: "src/main.rs",
                ident: "inline_priv_mod",
                expected_path: &["crate"],
                item_kind: ItemKind::Module,
                expected_cfg: None,
            },
            ExpectedModuleNode {
                name: "inline_priv_mod",
                path: vec!["crate", "inline_priv_mod"],
                visibility: VisibilityKind::Inherited,
                attributes: vec![],
                docstring: None,
                imports_count: 0,
                exports_count: 0,
                tracking_hash_is_some: true,
                module_def: ExpectedModuleDef {
                    mod_disc: ModDisc::Inline,
                    expected_file_path_suffix: None,
                    items_count: 2, // inline_priv_func, inline_nested_pub decl
                    file_attrs_count: 0,
                    file_docs_is_some: false,
                },
                cfgs: vec![],
            },
        ),
        // --- File-based module definitions (other than top_pub_mod.rs) ---
        // --- File-based module definitions ---
        row(
            "file::top_priv_mod_rs::top_priv_mod",
            ParanoidArgs {
                fixture: "file_dir_detection",
                relative_file_path: "src/top_priv_mod.rs",
                ident: "top_priv_mod",
                expected_path: &["crate"],
                item_kind: ItemKind::Module,
                expected_cfg: None,
            },
            ExpectedModuleNode {
                name: "top_priv_mod",
                path: vec!["crate", "top_priv_mod"],
                visibility: VisibilityKind::Inherited,
                attributes: vec![],
                docstring: None,
                imports_count: 0,
                exports_count: 0,
                tracking_hash_is_some: true,
                module_def: ExpectedModuleDef {
                    mod_disc: ModDisc::FileBased,
                    expected_file_path_suffix: Some("file_dir_detection/src/top_priv_mod.rs"),
                    items_count: 4, // nested_pub_in_priv decl, nested_priv_in_priv decl, top_priv_func, top_priv_priv_func
                    file_attrs_count: 0,
                    file_docs_is_some: false,
                },
                cfgs: vec![],
            },
        ),
        row(
            "file::crate_visible_mod_rs::crate_visible_mod",
            ParanoidArgs {
                fixture: "file_dir_detection",
                relative_file_path: "src/crate_visible_mod.rs",
                ident: "crate_visible_mod",
                expected_path: &["crate"],
                item_kind: ItemKind::Module,
                expected_cfg: None,
            },
            ExpectedModuleNode {
                name: "crate_visible_mod",
                path: vec!["crate", "crate_visible_mod"],
                visibility: VisibilityKind::Inherited,
                attributes: vec![],
                docstring: None,
                imports_count: 0,
                exports_count: 0,
                tracking_hash_is_some: true,
                module_def: ExpectedModuleDef {
                    mod_disc: ModDisc::FileBased,
                    expected_file_path_suffix: Some("file_dir_detection/src/crate_visible_mod.rs"),
                    items_count: 3, // crate_vis_func, nested_priv decl, nested_crate_vis decl
                    file_attrs_count: 0,
                    file_docs_is_some: false,
                },
                cfgs: vec![],
            },
        ),
        row(
            "file::custom_path_real_file_rs::real_file",
            ParanoidArgs {
                fixture: "file_dir_detection",
                relative_file_path: "src/custom_path/real_file.rs",
                ident: "real_file",
                expected_path: &["crate", "custom_path"],
                item_kind: ItemKind::Module,
                expected_cfg: None,
            },
            ExpectedModuleNode {
                name: "real_file", // Name from file stem due to #[path]
                path: vec!["crate", "custom_path", "real_file"], // Path from file system
                visibility: VisibilityKind::Inherited,
                attributes: vec![],
                docstring: None,
                imports_count: 0,
                exports_count: 0,
                tracking_hash_is_some: true,
                module_def: ExpectedModuleDef {
                    mod_disc: ModDisc::FileBased,
                    expected_file_path_suffix: Some(
                        "file_dir_detection/src/custom_path/real_file.rs",
                    ),
                    items_count: 2, // item_in_real_file, nested_in_real_file decl
                    file_attrs_count: 0,
                    file_docs_is_some: false,
                },
                cfgs: vec![],
            },
        ),
        row(
            "file::example_mod_mod_rs::example_mod",
            ParanoidArgs {
                fixture: "file_dir_detection",
                relative_file_path: "src/example_mod/mod.rs",
                ident: "example_mod",
                expected_path: &["crate"],
                item_kind: ItemKind::Module,
                expected_cfg: None,
            },
            ExpectedModuleNode {
                name: "example_mod",
                path: vec!["crate", "example_mod"],
                visibility: VisibilityKind::Inherited,
                attributes: vec![],
                docstring: None,
                imports_count: 0,
                exports_count: 0,
                tracking_hash_is_some: true,
                module_def: ExpectedModuleDef {
                    mod_disc: ModDisc::FileBased,
                    expected_file_path_suffix: Some("file_dir_detection/src/example_mod/mod.rs"),
                    items_count: 6, // example_submod decl, example_private_submod decl, mod_sibling_one decl, mod_sibling_two decl, mod mod_sibling_private, item_in_example_mod
                    file_attrs_count: 0,
                    file_docs_is_some: false,
                },
                cfgs: vec![],
            },
        ),
        // --- example_mod/mod.rs declarations ---
        row(
            "decl::example_mod_mod_rs::example_submod",
            ParanoidArgs {
                fixture: "file_dir_detection",
                relative_file_path: "src/example_mod/mod.rs",
                ident: "example_submod",
                expected_path: &["crate", "example_mod"],
                item_kind: ItemKind::Module,
                expected_cfg: None,
            },
            ExpectedModuleNode {
                name: "example_submod",
                path: vec!["crate", "example_mod", "example_submod"],
                visibility: VisibilityKind::Public,
                attributes: vec![],
                docstring: None,
                imports_count: 0,
                exports_count: 0,
                tracking_hash_is_some: true,
                module_def: ExpectedModuleDef {
                    mod_disc: ModDisc::Declaration,
                    expected_file_path_suffix: None,
                    items_count: 0,
                    file_attrs_count: 0,
                    file_docs_is_some: false,
                },
                cfgs: vec![],
            },
        ),
        row(
            "decl::example_mod_mod_rs::example_private_submod",
            ParanoidArgs {
                fixture: "file_dir_detection",
                relative_file_path: "src/example_mod/mod.rs",
                ident: "example_private_submod",
                expected_path: &["crate", "example_mod"],
                item_kind: ItemKind::Module,
                expected_cfg: None,
            },
            ExpectedModuleNode {
                name: "example_private_submod",
                path: vec!["crate", "example_mod", "example_private_submod"],
                visibility: VisibilityKind::Inherited, // private mod
                attributes: vec![],
                docstring: None,
                imports_count: 0,
                exports_count: 0,
                tracking_hash_is_some: true,
                module_def: ExpectedModuleDef {
                    mod_disc: ModDisc::Declaration,
                    expected_file_path_suffix: None,
                    items_count: 0,
                    file_attrs_count: 0,
                    file_docs_is_some: false,
                },
                cfgs: vec![],
            },
        ),
        // --- example_mod/example_submod/mod.rs definition ---
        row(
            "file::example_mod_example_submod_mod_rs::example_submod",
            ParanoidArgs {
                fixture: "file_dir_detection",
                relative_file_path: "src/example_mod/example_submod/mod.rs",
                ident: "example_submod",
                expected_path: &["crate", "example_mod"],
                item_kind: ItemKind::Module,
                expected_cfg: None,
            },
            ExpectedModuleNode {
                name: "example_submod",
                path: vec!["crate", "example_mod", "example_submod"],
                visibility: VisibilityKind::Inherited,
                attributes: vec![],
                docstring: None,
                imports_count: 0,
                exports_count: 0,
                tracking_hash_is_some: true,
                module_def: ExpectedModuleDef {
                    mod_disc: ModDisc::FileBased,
                    expected_file_path_suffix: Some(
                        "file_dir_detection/src/example_mod/example_submod/mod.rs",
                    ),
                    items_count: 4, // submod_sibling_one, submod_sibling_private, submod_sibling_two, item_in_example_submod
                    file_attrs_count: 0,
                    file_docs_is_some: false,
                },
                cfgs: vec![],
            },
        ),
        // --- Crate root module (main.rs file itself) ---
        row(
            "file::main_rs::crate",
            ParanoidArgs {
                fixture: "file_dir_detection",
                relative_file_path: "src/main.rs",
                ident: "crate", // root name is "crate" for now, might replace later with actual crate
                // name.
                expected_path: &[], // Its own path
                item_kind: ItemKind::Module,
                expected_cfg: None,
            },
            ExpectedModuleNode {
                name: "crate", // Name is just "crate" for now, might replace with actual crate name,
                // e.g. "my_project", "serde", "anyhow", later
                path: vec!["crate"],
                visibility: VisibilityKind::Public, // Crate root is implicitly public
                attributes: vec![], // Outer attributes of the crate, not file-level #![...]
                docstring: None,    // Crate-level docstring is on file_docs
                imports_count: 2,   // use std::path::Path; pub use ... as reexported_func;
                exports_count: 0,   // Phase 2, exports not populated yet
                tracking_hash_is_some: true, // File-level root
                module_def: ExpectedModuleDef {
                    mod_disc: ModDisc::FileBased,
                    expected_file_path_suffix: Some("file_dir_detection/src/main.rs"),
                    items_count: 13, // example_mod, top_pub_mod, top_priv_mod, crate_visible_mod, logical_name, inline_pub_mod, inline_priv_mod, main_pub_func, main_priv_func, reexported_func (ImportNode), duplicate_name, main, use std::path::Path (ImportNode)
                    file_attrs_count: 1, // #![allow(unused)]
                    file_docs_is_some: true, // //! This is the crate root doc comment.
                },
                cfgs: vec![], // No cfgs on the crate module item itself
            },
        ),
        // TODO: Add more entries for all modules in the fixture. This is a representative start.
        // Key areas to cover:
        // - Deeply nested modules (declarations and definitions)
        // - Modules in subdirectories (e.g., example_mod/example_private_submod/...)
        // - Inline modules within other inline or file-based modules
        // - Modules with file-level attributes and doc comments (e.g. main.rs itself)
        // --- deeply_nested_mod (declared in subsubsubmod/mod.rs) ---
        // TODO: Add more entries for all modules in the fixture.
        row(
            "decl::example_mod_example_private_submod_subsubmod_subsubsubmod_mod_rs::deeply_nested_mod",
            ParanoidArgs {
                fixture: "file_dir_detection",
                relative_file_path: "src/example_mod/example_private_submod/subsubmod/subsubsubmod/mod.rs",
                ident: "deeply_nested_mod",
                expected_path: &[
                    "crate",
                    "example_mod",
                    "example_private_submod",
                    "subsubmod",
                    "subsubsubmod",
                ],
                item_kind: ItemKind::Module,
                expected_cfg: None,
            },
            ExpectedModuleNode {
                name: "deeply_nested_mod",
                path: vec![
                    "crate",
                    "example_mod",
                    "example_private_submod",
                    "subsubmod",
                    "subsubsubmod",
                    "deeply_nested_mod",
                ],
                visibility: VisibilityKind::Public,
                attributes: vec![],
                docstring: None,
                imports_count: 0,
                exports_count: 0,
                tracking_hash_is_some: true,
                module_def: ExpectedModuleDef {
                    mod_disc: ModDisc::Declaration,
                    expected_file_path_suffix: None,
                    items_count: 0,
                    file_attrs_count: 0,
                    file_docs_is_some: false,
                },
                cfgs: vec![],
            },
        ),
        // --- deeply_nested_mod (defined in deeply_nested_mod/mod.rs) ---
        row(
            "file::example_mod_example_private_submod_subsubmod_subsubsubmod_deeply_nested_mod_mod_rs::deeply_nested_mod",
            ParanoidArgs {
                fixture: "file_dir_detection",
                relative_file_path: "src/example_mod/example_private_submod/subsubmod/subsubsubmod/deeply_nested_mod/mod.rs",
                ident: "deeply_nested_mod",
                expected_path: &[
                    "crate",
                    "example_mod",
                    "example_private_submod",
                    "subsubmod",
                    "subsubsubmod",
                ], // Parent path for ID gen
                item_kind: ItemKind::Module,
                expected_cfg: None,
            },
            ExpectedModuleNode {
                name: "deeply_nested_mod",
                path: vec![
                    "crate",
                    "example_mod",
                    "example_private_submod",
                    "subsubmod",
                    "subsubsubmod",
                    "deeply_nested_mod",
                ],
                visibility: VisibilityKind::Inherited,
                attributes: vec![],
                docstring: None,
                imports_count: 0,
                exports_count: 0,
                tracking_hash_is_some: true,
                module_def: ExpectedModuleDef {
                    mod_disc: ModDisc::FileBased,
                    expected_file_path_suffix: Some(
                        "file_dir_detection/src/example_mod/example_private_submod/subsubmod/subsubsubmod/deeply_nested_mod/mod.rs",
                    ),
                    items_count: 2, // pub mod deeply_nested_file; fn item_in_deeply_nested_mod
                    file_attrs_count: 0,
                    file_docs_is_some: false,
                },
                cfgs: vec![],
            },
        ),
        // --- deeply_nested_file (declared in deeply_nested_mod/mod.rs) ---
        row(
            "decl::example_mod_example_private_submod_subsubmod_subsubsubmod_deeply_nested_mod_mod_rs::deeply_nested_file",
            ParanoidArgs {
                fixture: "file_dir_detection",
                relative_file_path: "src/example_mod/example_private_submod/subsubmod/subsubsubmod/deeply_nested_mod/mod.rs",
                ident: "deeply_nested_file",
                expected_path: &[
                    "crate",
                    "example_mod",
                    "example_private_submod",
                    "subsubmod",
                    "subsubsubmod",
                    "deeply_nested_mod",
                ],
                item_kind: ItemKind::Module,
                expected_cfg: None,
            },
            ExpectedModuleNode {
                name: "deeply_nested_file",
                path: vec![
                    "crate",
                    "example_mod",
                    "example_private_submod",
                    "subsubmod",
                    "subsubsubmod",
                    "deeply_nested_mod",
                    "deeply_nested_file",
                ],
                visibility: VisibilityKind::Public,
                attributes: vec![],
                docstring: None,
                imports_count: 0,
                exports_count: 0,
                tracking_hash_is_some: true,
                module_def: ExpectedModuleDef {
                    mod_disc: ModDisc::Declaration,
                    expected_file_path_suffix: None,
                    items_count: 0,
                    file_attrs_count: 0,
                    file_docs_is_some: false,
                },
                cfgs: vec![],
            },
        ),
        // --- deeply_nested_file (defined in deeply_nested_file.rs) ---
        row(
            "file::example_mod_example_private_submod_subsubmod_subsubsubmod_deeply_nested_mod_deeply_nested_file_rs::deeply_nested_file",
            ParanoidArgs {
                fixture: "file_dir_detection",
                relative_file_path: "src/example_mod/example_private_submod/subsubmod/subsubsubmod/deeply_nested_mod/deeply_nested_file.rs",
                ident: "deeply_nested_file",
                expected_path: &[
                    "crate",
                    "example_mod",
                    "example_private_submod",
                    "subsubmod",
                    "subsubsubmod",
                    "deeply_nested_mod",
                ], // Parent path for ID gen
                item_kind: ItemKind::Module,
                expected_cfg: None,
            },
            ExpectedModuleNode {
                name: "deeply_nested_file",
                path: vec![
                    "crate",
                    "example_mod",
                    "example_private_submod",
                    "subsubmod",
                    "subsubsubmod",
                    "deeply_nested_mod",
                    "deeply_nested_file",
                ],
                visibility: VisibilityKind::Inherited,
                attributes: vec![],
                docstring: None,
                imports_count: 0,
                exports_count: 0,
                tracking_hash_is_some: true,
                module_def: ExpectedModuleDef {
                    mod_disc: ModDisc::FileBased,
                    expected_file_path_suffix: Some(
                        "file_dir_detection/src/example_mod/example_private_submod/subsubmod/subsubsubmod/deeply_nested_mod/deeply_nested_file.rs",
                    ),
                    items_count: 1, // fn item_in_deeply_nested_file
                    file_attrs_count: 0,
                    file_docs_is_some: false,
                },
                cfgs: vec![],
            },
        ),
    ]
}

/// `#[path = "value"]`
fn new_path_attribute(value: &str) -> Attribute {
    Attribute {
        name: "path".to_string(),
        args: Vec::new(),
        value: Some(value.to_string()),
    }
}
