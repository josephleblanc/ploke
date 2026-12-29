//! Constants outside of impls and traits.

use std::sync::LazyLock;

use ploke_core::ItemKind;
use syn_parser::parser::nodes::{Attribute, ConstNode, ExpectedConstNode};
use syn_parser::parser::types::VisibilityKind;

use crate::ParanoidArgs;
use crate::table::{Row, Table, row};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 1] =
    ["fixture_nodes/src/new_test_module.rs crate::new_test_module::NEW_MODULE_CONSTANT"];

pub static CONSTS: LazyLock<Table<ConstNode>> = LazyLock::new(|| Table::new(&MISSING, rows()));

fn rows() -> Vec<Row<ConstNode>> {
    vec![
        row(
            "crate::const_static::TOP_LEVEL_INT",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/const_static.rs",
                ident: "TOP_LEVEL_INT",
                expected_cfg: None,
                expected_path: &["crate", "const_static"],
                item_kind: ItemKind::Const,
            },
            ExpectedConstNode {
                name: "TOP_LEVEL_INT",
                visibility: VisibilityKind::Inherited,
                value: Some("10"),
                attributes: vec![],
                docstring: Some("A top-level private constant with a simple integer type."),
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
        row(
            "crate::const_static::doc_attr_const",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/const_static.rs",
                ident: "doc_attr_const",
                expected_cfg: None, // Attributes are not CFGs
                expected_path: &["crate", "const_static"],
                item_kind: ItemKind::Const,
            },
            ExpectedConstNode {
                name: "doc_attr_const",
                visibility: VisibilityKind::Public,
                value: Some("3.14"),
                attributes: vec![
                    Attribute {
                        name: "deprecated".to_string(),
                        args: vec!["note = \"Use NEW_DOC_ATTR_CONST instead\"".to_string()],
                        value: None,
                    },
                    // Corrected args for allow attribute
                    Attribute {
                        name: "allow".to_string(),
                        args: vec![
                            "non_upper_case_globals".to_string(),
                            "clippy :: approx_constant".to_string(),
                        ],
                        value: None,
                    },
                ],
                docstring: Some("This is a documented constant."),
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
        row(
            "crate::const_static::TOP_LEVEL_BOOL",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/const_static.rs",
                ident: "TOP_LEVEL_BOOL",
                expected_cfg: None,
                expected_path: &["crate", "const_static"],
                item_kind: ItemKind::Const,
            },
            ExpectedConstNode {
                name: "TOP_LEVEL_BOOL",
                visibility: VisibilityKind::Public,
                value: Some("true"),
                attributes: vec![],
                docstring: Some("A top-level public constant with a boolean type."),
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
        // --- Inner Mod Items ---
        row(
            "crate::const_static::inner_mod::INNER_CONST",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/const_static.rs", // Defined in this file
                ident: "INNER_CONST",
                expected_cfg: None,
                expected_path: &["crate", "const_static", "inner_mod"], // Path within the file
                item_kind: ItemKind::Const,
            },
            ExpectedConstNode {
                name: "INNER_CONST",
                visibility: VisibilityKind::Crate, // pub(crate)
                value: Some("1"),
                attributes: vec![],
                docstring: None, // No doc comment
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
        row(
            "crate::const_static::ARRAY_CONST",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/const_static.rs",
                ident: "ARRAY_CONST",
                expected_cfg: None,
                expected_path: &["crate", "const_static"],
                item_kind: ItemKind::Const,
            },
            ExpectedConstNode {
                name: "ARRAY_CONST",
                visibility: VisibilityKind::Inherited,
                value: Some("[1 , 2 , 3]"), // Assuming minimal spacing
                attributes: vec![],
                docstring: None,
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
        row(
            "crate::const_static::STRUCT_CONST",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/const_static.rs",
                ident: "STRUCT_CONST",
                expected_cfg: None,
                expected_path: &["crate", "const_static"],
                item_kind: ItemKind::Const,
            },
            ExpectedConstNode {
                name: "STRUCT_CONST",
                visibility: VisibilityKind::Inherited,
                value: Some("SimpleStruct { x : 99 , y : true }"), // Assuming syn spacing
                attributes: vec![],
                docstring: Some("Constant struct instance."),
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
        row(
            "crate::const_static::ALIASED_CONST",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/const_static.rs",
                ident: "ALIASED_CONST",
                expected_cfg: None,
                expected_path: &["crate", "const_static"],
                item_kind: ItemKind::Const,
            },
            ExpectedConstNode {
                name: "ALIASED_CONST",
                visibility: VisibilityKind::Inherited,
                value: Some("- 5"),
                attributes: vec![],
                docstring: Some("Constant using a type alias."),
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
        row(
            "crate::const_static::EXPR_CONST",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/const_static.rs",
                ident: "EXPR_CONST",
                expected_cfg: None,
                expected_path: &["crate", "const_static"],
                item_kind: ItemKind::Const,
            },
            ExpectedConstNode {
                name: "EXPR_CONST",
                visibility: VisibilityKind::Inherited,
                value: Some("5 * 2 + 1"),
                attributes: vec![],
                docstring: None,
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
        row(
            "crate::const_static::FN_CALL_CONST",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/const_static.rs",
                ident: "FN_CALL_CONST",
                expected_cfg: None,
                expected_path: &["crate", "const_static"],
                item_kind: ItemKind::Const,
            },
            ExpectedConstNode {
                name: "FN_CALL_CONST",
                visibility: VisibilityKind::Inherited,
                value: Some("five ()"), // Assuming space before ()
                attributes: vec![],
                docstring: Some("Constant initialized with a call to a const function."),
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
    ]
}
