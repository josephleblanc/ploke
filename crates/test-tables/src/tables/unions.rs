//! Unions.

use std::sync::LazyLock;

use ploke_core::ItemKind;
use syn_parser::parser::expect::{HashOf, Src};
use syn_parser::parser::nodes::{Attribute, ExpectedFieldNode, ExpectedUnionNode, UnionNode};
use syn_parser::parser::types::VisibilityKind::*;

use super::parts::{const_param, field, type_param, where_predicate};
use crate::ParanoidArgs;
use crate::table::{Row, Table, row};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 0] = [];

pub static UNIONS: LazyLock<Table<UnionNode>> = LazyLock::new(|| Table::new(&MISSING, rows()));

fn rows() -> Vec<Row<UnionNode>> {
    vec![
        row(
            "crate::unions::IntOrFloat",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/unions.rs",
                ident: "IntOrFloat",
                expected_path: &["crate", "unions"],
                item_kind: ItemKind::Union,
                expected_cfg: None,
            },
            ExpectedUnionNode {
                name: "IntOrFloat",
                span: Src::Whole("pub union IntOrFloat {\n    pub i: i32,\n    pub f: f32,\n}"),
                visibility: Public,
                fields: vec![field("i", Public), field("f", Public)],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::unions::SecretData",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/unions.rs",
                ident: "SecretData",
                expected_path: &["crate", "unions"],
                item_kind: ItemKind::Union,
                expected_cfg: None,
            },
            ExpectedUnionNode {
                name: "SecretData",
                span: Src::Whole("union SecretData {\n    key: u64,\n    flag: bool,\n}"),
                visibility: Inherited,
                fields: vec![field("key", Inherited), field("flag", Inherited)],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::unions::CrateUnion",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/unions.rs",
                ident: "CrateUnion",
                expected_path: &["crate", "unions"],
                item_kind: ItemKind::Union,
                expected_cfg: None,
            },
            ExpectedUnionNode {
                name: "CrateUnion",
                span: Src::Whole(
                    "pub(crate) union CrateUnion {\n    ptr: *const u8,\n    offset: usize,\n}",
                ),
                visibility: Crate,
                fields: vec![field("ptr", Inherited), field("offset", Inherited)],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::unions::DocumentedUnion",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/unions.rs",
                ident: "DocumentedUnion",
                expected_path: &["crate", "unions"],
                item_kind: ItemKind::Union,
                expected_cfg: None,
            },
            ExpectedUnionNode {
                name: "DocumentedUnion",
                span: Src::Whole(
                    "/// Documented public union\npub union DocumentedUnion {\n    data: [u8; 16],\n    id: u128,\n}",
                ),
                visibility: Public,
                fields: vec![field("data", Inherited), field("id", Inherited)],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: Some("Documented public union"),
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::unions::GenericUnion",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/unions.rs",
                ident: "GenericUnion",
                expected_path: &["crate", "unions"],
                item_kind: ItemKind::Union,
                expected_cfg: None,
            },
            ExpectedUnionNode {
                name: "GenericUnion",
                span: Src::Whole(
                    "pub union GenericUnion<T> {\n    value: std::mem::ManuallyDrop<T>, // ManuallyDrop often used in unions\n    raw: usize,\n}",
                ),
                visibility: Public,
                fields: vec![field("value", Inherited), field("raw", Inherited)],
                generic_params: vec![type_param("T", 0)],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::unions::ReprCUnion",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/unions.rs",
                ident: "ReprCUnion",
                expected_path: &["crate", "unions"],
                item_kind: ItemKind::Union,
                expected_cfg: None,
            },
            ExpectedUnionNode {
                name: "ReprCUnion",
                span: Src::Whole(
                    "#[repr(C)]\npub union ReprCUnion {\n    integer: i64,\n    pointer: *mut std::ffi::c_void,\n}",
                ),
                visibility: Public,
                fields: vec![field("integer", Inherited), field("pointer", Inherited)],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![Attribute {
                    name: "repr".to_string(),
                    args: vec!["C".to_string()],
                    value: None,
                }],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::unions::UnionWithFieldAttr",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/unions.rs",
                ident: "UnionWithFieldAttr",
                expected_path: &["crate", "unions"],
                item_kind: ItemKind::Union,
                expected_cfg: None,
            },
            ExpectedUnionNode {
                name: "UnionWithFieldAttr",
                span: Src::Whole(
                    "pub union UnionWithFieldAttr {\n    #[cfg(target_endian = \"big\")]\n    big_endian_data: u32,\n    #[cfg(not(target_endian = \"big\"))]\n    little_endian_data: u32,\n    always_present: u8,\n}",
                ),
                visibility: Public,
                // `big_endian_data` exists only on other machines.
                fields: vec![
                    ExpectedFieldNode {
                        cfgs: vec!["not (target_endian = \"big\")"],
                        ..field("little_endian_data", Inherited)
                    },
                    field("always_present", Inherited),
                ],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::unions::inner::InnerSecret",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/unions.rs",
                ident: "InnerSecret",
                expected_path: &["crate", "unions", "inner"],
                item_kind: ItemKind::Union,
                expected_cfg: None,
            },
            ExpectedUnionNode {
                name: "InnerSecret",
                span: Src::Whole("union InnerSecret {\n        a: i8,\n        b: u8,\n    }"),
                visibility: Inherited,
                fields: vec![field("a", Inherited), field("b", Inherited)],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::unions::inner::InnerPublic",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/unions.rs",
                ident: "InnerPublic",
                expected_path: &["crate", "unions", "inner"],
                item_kind: ItemKind::Union,
                expected_cfg: None,
            },
            ExpectedUnionNode {
                name: "InnerPublic",
                span: Src::Whole(
                    "pub union InnerPublic {\n        x: f32,\n        y: f32,\n    }",
                ),
                visibility: Public,
                fields: vec![field("x", Inherited), field("y", Inherited)],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "fixture_rare_items::Overlay",
            ParanoidArgs {
                fixture: "fixture_rare_items",
                relative_file_path: "src/parts.rs",
                ident: "Overlay",
                expected_path: &["crate", "parts"],
                item_kind: ItemKind::Union,
                expected_cfg: Some(&["not (feature = \"absent\")"]),
            },
            ExpectedUnionNode {
                name: "Overlay",
                span: Src::Ends {
                    first: "/// Generic parameters, conditions and attributes, on the union and its fields.\n#[repr(C)]",
                    last: "}",
                    lines: 14,
                },
                visibility: Public,
                fields: vec![
                    ExpectedFieldNode {
                        attributes: vec![Attribute {
                            name: "allow".to_string(),
                            args: vec!["unused".to_string()],
                            value: None,
                        }],
                        cfgs: vec!["not (feature = \"absent\")"],
                        ..field("list", Crate)
                    },
                    field(
                        "first",
                        Restricted(vec!["crate".to_string(), "parts".to_string()]),
                    ),
                ],
                generic_params: vec![type_param("T", 1), const_param("N")],
                where_predicates: vec![where_predicate(1)],
                attributes: vec![Attribute {
                    name: "repr".to_string(),
                    args: vec!["C".to_string()],
                    value: None,
                }],
                docstring: Some(
                    "Generic parameters, conditions and attributes, on the union and its fields.",
                ),
                tracking_hash: Some(HashOf::Source),
                cfgs: vec!["not (feature = \"absent\")"],
            },
        ),
    ]
}
