//! Enums.

use std::sync::LazyLock;

use ploke_core::ItemKind;
use syn_parser::parser::nodes::{Attribute, EnumNode, ExpectedEnumNode};
use syn_parser::parser::types::VisibilityKind;

use crate::ParanoidArgs;
use crate::table::{Row, Table, row};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 2] = [
    "fixture_nodes/src/enums.rs crate::enums::GenericEnum",
    "fixture_nodes/src/new_test_module.rs crate::new_test_module::NewTestEnum",
];

pub static ENUMS: LazyLock<Table<EnumNode>> = LazyLock::new(|| Table::new(&MISSING, rows()));

fn rows() -> Vec<Row<EnumNode>> {
    vec![
        row(
            "crate::enums::SampleEnum",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/enums.rs",
                ident: "SampleEnum",
                expected_path: &["crate", "enums"],
                item_kind: ItemKind::Enum,
                expected_cfg: None,
            },
            ExpectedEnumNode {
                name: "SampleEnum",
                visibility: VisibilityKind::Public,
                variants_count: 3,
                generic_params_count: 0,
                attributes: vec![],
                docstring: Some("An enum demonstrating struct-like variants."),
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
        row(
            "crate::enums::SampleEnum1",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/enums.rs",
                ident: "SampleEnum1",
                expected_path: &["crate", "enums"],
                item_kind: ItemKind::Enum,
                expected_cfg: None,
            },
            ExpectedEnumNode {
                name: "SampleEnum1",
                visibility: VisibilityKind::Public,
                variants_count: 2,
                generic_params_count: 0,
                attributes: vec![],
                docstring: Some("A simple public enum with unit-like variants."),
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
        row(
            "crate::enums::EnumWithData",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/enums.rs",
                ident: "EnumWithData",
                expected_path: &["crate", "enums"],
                item_kind: ItemKind::Enum,
                expected_cfg: None,
            },
            ExpectedEnumNode {
                name: "EnumWithData",
                visibility: VisibilityKind::Public,
                variants_count: 2,
                generic_params_count: 0,
                attributes: vec![],
                docstring: Some("An enum demonstrating variants with unnamed (tuple) data."),
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
        row(
            "crate::enums::DocumentedEnum",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/enums.rs",
                ident: "DocumentedEnum",
                expected_path: &["crate", "enums"],
                item_kind: ItemKind::Enum,
                expected_cfg: None,
            },
            ExpectedEnumNode {
                name: "DocumentedEnum",
                visibility: VisibilityKind::Public,
                variants_count: 2,
                generic_params_count: 0,
                attributes: vec![],
                docstring: Some("An enum with a doc comment.\nThis is a documented enum"),
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
        // --- New Enums ---
        row(
            "crate::enums::PrivateEnum",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/enums.rs",
                ident: "PrivateEnum",
                expected_path: &["crate", "enums"],
                item_kind: ItemKind::Enum,
                expected_cfg: None,
            },
            ExpectedEnumNode {
                name: "PrivateEnum",
                visibility: VisibilityKind::Inherited, // Default visibility
                variants_count: 1,
                generic_params_count: 0,
                attributes: vec![],
                docstring: None,
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
        row(
            "crate::enums::CrateEnum",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/enums.rs",
                ident: "CrateEnum",
                expected_path: &["crate", "enums"],
                item_kind: ItemKind::Enum,
                expected_cfg: None,
            },
            ExpectedEnumNode {
                name: "CrateEnum",
                visibility: VisibilityKind::Crate,
                variants_count: 1,
                generic_params_count: 0,
                attributes: vec![],
                docstring: None,
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
        row(
            "crate::enums::EnumWithAttributesAndDiscriminants",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/enums.rs",
                ident: "EnumWithAttributesAndDiscriminants",
                expected_path: &["crate", "enums"],
                item_kind: ItemKind::Enum,
                expected_cfg: None,
            },
            ExpectedEnumNode {
                name: "EnumWithAttributesAndDiscriminants",
                visibility: VisibilityKind::Public,
                variants_count: 4,
                // NOTE: Discriminant values (e.g., Up = 1) are not checked by ExpectedEnumNode.
                // NOTE: Attributes on variants (e.g., #[allow(dead_code)] on Down) are not checked.
                // NOTE: Doc comments on variants are not checked.
                generic_params_count: 0,
                attributes: vec![Attribute {
                    name: "repr".to_string(),
                    args: vec!["u16".to_string()],
                    value: None,
                }],
                docstring: Some("Enum with `#[repr]` attribute and explicit discriminants."),
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
        row(
            "crate::enums::EnumWithMixedVariants",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/enums.rs",
                ident: "EnumWithMixedVariants",
                expected_path: &["crate", "enums"],
                item_kind: ItemKind::Enum,
                expected_cfg: None,
            },
            ExpectedEnumNode {
                name: "EnumWithMixedVariants",
                visibility: VisibilityKind::Public,
                variants_count: 4,
                // NOTE: Specific fields within variants (tuple or struct-like) are not checked.
                // NOTE: CFG attributes on fields within variants are not checked.
                // NOTE: Doc comments on variants are not checked.
                generic_params_count: 0,
                attributes: vec![],
                docstring: Some(
                    "Enum with various variant kinds for detailed field parsing (though not fully checked by ExpectedEnumNode yet).",
                ),
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
        // --- New Enums for Isolated Generic Property Testing ---
        row(
            "crate::enums::JustTypeGeneric",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/enums.rs",
                ident: "JustTypeGeneric",
                expected_path: &["crate", "enums"],
                item_kind: ItemKind::Enum,
                expected_cfg: None,
            },
            ExpectedEnumNode {
                name: "JustTypeGeneric",
                visibility: VisibilityKind::Public,
                variants_count: 2,
                generic_params_count: 2,
                attributes: vec![],
                docstring: Some("Enum solely for testing type generics."),
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
        row(
            "crate::enums::JustLifetimeGeneric",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/enums.rs",
                ident: "JustLifetimeGeneric",
                expected_path: &["crate", "enums"],
                item_kind: ItemKind::Enum,
                expected_cfg: None,
            },
            ExpectedEnumNode {
                name: "JustLifetimeGeneric",
                visibility: VisibilityKind::Public,
                variants_count: 2,
                generic_params_count: 2,
                attributes: vec![],
                docstring: Some("Enum solely for testing lifetime generics."),
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
        row(
            "crate::enums::JustConstGeneric",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/enums.rs",
                ident: "JustConstGeneric",
                expected_path: &["crate", "enums"],
                item_kind: ItemKind::Enum,
                expected_cfg: None,
            },
            ExpectedEnumNode {
                name: "JustConstGeneric",
                visibility: VisibilityKind::Public,
                variants_count: 2,
                generic_params_count: 2,
                attributes: vec![],
                docstring: Some("Enum solely for testing const generics."),
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
        row(
            "crate::enums::JustWhereClause",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/enums.rs",
                ident: "JustWhereClause",
                expected_path: &["crate", "enums"],
                item_kind: ItemKind::Enum,
                expected_cfg: None,
            },
            ExpectedEnumNode {
                name: "JustWhereClause",
                visibility: VisibilityKind::Public,
                variants_count: 1,
                generic_params_count: 1, // NOTE: Where clause details are not checked by ExpectedEnumNode
                attributes: vec![],
                docstring: Some("Enum solely for testing a simple where clause."),
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
        // --- New Enums for Isolated Complex Field Testing ---
        row(
            "crate::enums::OnlyTupleVariants",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/enums.rs",
                ident: "OnlyTupleVariants",
                expected_path: &["crate", "enums"],
                item_kind: ItemKind::Enum,
                expected_cfg: None,
            },
            ExpectedEnumNode {
                name: "OnlyTupleVariants",
                visibility: VisibilityKind::Public,
                variants_count: 2,
                generic_params_count: 0,
                attributes: vec![],
                docstring: Some("Enum solely for testing multi-field tuple variants."),
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
        row(
            "crate::enums::OnlyStructVariants",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/enums.rs",
                ident: "OnlyStructVariants",
                expected_path: &["crate", "enums"],
                item_kind: ItemKind::Enum,
                expected_cfg: None,
            },
            ExpectedEnumNode {
                name: "OnlyStructVariants",
                visibility: VisibilityKind::Public,
                variants_count: 2,
                generic_params_count: 0,
                attributes: vec![],
                docstring: Some("Enum solely for testing multi-field struct variants."),
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
    ]
}
