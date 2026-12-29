//! Structs.

use std::sync::LazyLock;

use ploke_core::ItemKind;
use syn_parser::parser::expect::{ExpectedGenericParam, HashOf, Src};
use syn_parser::parser::nodes::{Attribute, ExpectedFieldNode, ExpectedStructNode, StructNode};
use syn_parser::parser::types::VisibilityKind;

use super::parts::{
    bound_predicate, const_param, default_const, lifetime_param, outlives, type_param,
    where_predicate,
};
use crate::ParanoidArgs;
use crate::table::{Row, Table, row};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 0] = [];

pub static STRUCTS: LazyLock<Table<StructNode>> = LazyLock::new(|| Table::new(&MISSING, rows()));

const QUALIFIERS: ParanoidArgs = ParanoidArgs {
    fixture: "fixture_rare_items",
    relative_file_path: "src/qualifiers.rs",
    ident: "",
    expected_path: &["crate", "qualifiers"],
    item_kind: ItemKind::Struct,
    expected_cfg: None,
};

/// A field without attributes and conditions.
fn plain_field(name: Option<&'static str>, visibility: VisibilityKind) -> ExpectedFieldNode {
    ExpectedFieldNode {
        name,
        visibility,
        attributes: vec![],
        cfgs: vec![],
    }
}

fn rows() -> Vec<Row<StructNode>> {
    vec![
        row(
            "crate::structs::SampleStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/structs.rs",
                ident: "SampleStruct",
                expected_path: &["crate", "structs"],
                item_kind: ItemKind::Struct,
                expected_cfg: None,
            },
            ExpectedStructNode {
                name: "SampleStruct",
                span: Src::Whole("pub struct SampleStruct {\n    pub field: String,\n}"),
                visibility: VisibilityKind::Public,
                fields: vec![plain_field(Some("field"), VisibilityKind::Public)],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::structs::TupleStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/structs.rs",
                ident: "TupleStruct",
                expected_path: &["crate", "structs"],
                item_kind: ItemKind::Struct,
                expected_cfg: None,
            },
            ExpectedStructNode {
                name: "TupleStruct",
                span: Src::Whole("pub struct TupleStruct(pub i32, pub i32);"),
                visibility: VisibilityKind::Public,
                fields: vec![
                    plain_field(None, VisibilityKind::Public),
                    plain_field(None, VisibilityKind::Public),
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
            "crate::structs::UnitStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/structs.rs",
                ident: "UnitStruct",
                expected_path: &["crate", "structs"],
                item_kind: ItemKind::Struct,
                expected_cfg: None,
            },
            ExpectedStructNode {
                name: "UnitStruct",
                span: Src::Whole("pub struct UnitStruct;"),
                visibility: VisibilityKind::Public,
                fields: vec![],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::structs::GenericStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/structs.rs",
                ident: "GenericStruct",
                expected_path: &["crate", "structs"],
                item_kind: ItemKind::Struct,
                expected_cfg: None,
            },
            ExpectedStructNode {
                name: "GenericStruct",
                span: Src::Whole("pub struct GenericStruct<T> {\n    pub field: T,\n}"),
                visibility: VisibilityKind::Public,
                fields: vec![plain_field(Some("field"), VisibilityKind::Public)],
                generic_params: vec![ExpectedGenericParam::Type {
                    name: "T",
                    bounds_count: 0,
                    default_is_some: false,
                }],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::structs::AttributedStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/structs.rs",
                ident: "AttributedStruct",
                expected_path: &["crate", "structs"],
                item_kind: ItemKind::Struct,
                expected_cfg: None,
            },
            ExpectedStructNode {
                name: "AttributedStruct",
                span: Src::Whole(
                    "#[derive(Debug)]\npub struct AttributedStruct {\n    pub field: String,\n}",
                ),
                visibility: VisibilityKind::Public,
                fields: vec![plain_field(Some("field"), VisibilityKind::Public)],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![Attribute {
                    name: "derive".to_string(),
                    args: vec!["Debug".to_string()],
                    value: None,
                }],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::structs::DocumentedStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/structs.rs",
                ident: "DocumentedStruct",
                expected_path: &["crate", "structs"],
                item_kind: ItemKind::Struct,
                expected_cfg: None,
            },
            ExpectedStructNode {
                name: "DocumentedStruct",
                span: Src::Whole(
                    "/// This is a documented struct\npub struct DocumentedStruct {\n    pub field: String,\n}",
                ),
                visibility: VisibilityKind::Public,
                fields: vec![plain_field(Some("field"), VisibilityKind::Public)],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: Some("This is a documented struct"),
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        // Attributes on the struct and on a field, a private field, and comments inside.
        row(
            "crate::structs::CfgOnlyStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/structs.rs",
                ident: "CfgOnlyStruct",
                expected_path: &["crate", "structs"],
                item_kind: ItemKind::Struct,
                expected_cfg: None,
            },
            ExpectedStructNode {
                name: "CfgOnlyStruct",
                span: Src::Whole(
                    "/// Struct used for cfg-gated import coverage.\npub struct CfgOnlyStruct;",
                ),
                visibility: VisibilityKind::Public,
                fields: vec![],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: Some("Struct used for cfg-gated import coverage."),
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::const_static::SimpleStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/const_static.rs",
                ident: "SimpleStruct",
                expected_path: &["crate", "const_static"],
                item_kind: ItemKind::Struct,
                expected_cfg: None,
            },
            ExpectedStructNode {
                name: "SimpleStruct",
                span: Src::Whole("struct SimpleStruct {\n    x: i32,\n    y: bool,\n}"),
                visibility: VisibilityKind::Inherited,
                fields: vec![
                    plain_field(Some("x"), VisibilityKind::Inherited),
                    plain_field(Some("y"), VisibilityKind::Inherited),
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
            "crate::const_static::Container",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/const_static.rs",
                ident: "Container",
                expected_path: &["crate", "const_static"],
                item_kind: ItemKind::Struct,
                expected_cfg: None,
            },
            ExpectedStructNode {
                name: "Container",
                span: Src::Whole("struct Container;"),
                visibility: VisibilityKind::Inherited,
                fields: vec![],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::impls::SimpleStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/impls.rs",
                ident: "SimpleStruct",
                expected_path: &["crate", "impls"],
                item_kind: ItemKind::Struct,
                expected_cfg: None,
            },
            ExpectedStructNode {
                name: "SimpleStruct",
                span: Src::Whole("pub struct SimpleStruct {\n    pub data: i32,\n}"),
                visibility: VisibilityKind::Public,
                fields: vec![plain_field(Some("data"), VisibilityKind::Public)],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::impls::PrivateStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/impls.rs",
                ident: "PrivateStruct",
                expected_path: &["crate", "impls"],
                item_kind: ItemKind::Struct,
                expected_cfg: None,
            },
            ExpectedStructNode {
                name: "PrivateStruct",
                span: Src::Whole("struct PrivateStruct {\n    secret: String,\n}"),
                visibility: VisibilityKind::Inherited,
                fields: vec![plain_field(Some("secret"), VisibilityKind::Inherited)],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::impls::GenericStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/impls.rs",
                ident: "GenericStruct",
                expected_path: &["crate", "impls"],
                item_kind: ItemKind::Struct,
                expected_cfg: None,
            },
            ExpectedStructNode {
                name: "GenericStruct",
                span: Src::Whole("pub struct GenericStruct<T> {\n    pub value: T,\n}"),
                visibility: VisibilityKind::Public,
                fields: vec![plain_field(Some("value"), VisibilityKind::Public)],
                generic_params: vec![ExpectedGenericParam::Type {
                    name: "T",
                    bounds_count: 0,
                    default_is_some: false,
                }],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::impls::inner::InnerStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/impls.rs",
                ident: "InnerStruct",
                expected_path: &["crate", "impls", "inner"],
                item_kind: ItemKind::Struct,
                expected_cfg: None,
            },
            ExpectedStructNode {
                name: "InnerStruct",
                span: Src::Whole("struct InnerStruct;"),
                visibility: VisibilityKind::Inherited,
                fields: vec![],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::imports::sub_imports::SubItem",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/imports.rs",
                ident: "SubItem",
                expected_path: &["crate", "imports", "sub_imports"],
                item_kind: ItemKind::Struct,
                expected_cfg: None,
            },
            ExpectedStructNode {
                name: "SubItem",
                span: Src::Whole("pub struct SubItem;"),
                visibility: VisibilityKind::Public,
                fields: vec![],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::imports::sub_imports::nested_sub::NestedItem",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/imports.rs",
                ident: "NestedItem",
                expected_path: &["crate", "imports", "sub_imports", "nested_sub"],
                item_kind: ItemKind::Struct,
                expected_cfg: None,
            },
            ExpectedStructNode {
                name: "NestedItem",
                span: Src::Whole("pub struct NestedItem;"),
                visibility: VisibilityKind::Public,
                fields: vec![],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::new_test_module::NewTestStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/new_test_module.rs",
                ident: "NewTestStruct",
                expected_path: &["crate", "new_test_module"],
                item_kind: ItemKind::Struct,
                expected_cfg: None,
            },
            ExpectedStructNode {
                name: "NewTestStruct",
                span: Src::Whole(
                    "/// A new public struct created via the code creation tool\n#[derive(Debug, Clone, PartialEq)]\npub struct NewTestStruct {\n    /// A test field with String type\n    pub content: String,\n    /// A numeric field for testing purposes\n    pub priority: u32,\n}",
                ),
                visibility: VisibilityKind::Public,
                fields: vec![
                    plain_field(Some("content"), VisibilityKind::Public),
                    plain_field(Some("priority"), VisibilityKind::Public),
                ],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![Attribute {
                    name: "derive".to_string(),
                    args: vec![
                        "Debug".to_string(),
                        "Clone".to_string(),
                        "PartialEq".to_string(),
                    ],
                    value: None,
                }],
                docstring: Some("A new public struct created via the code creation tool"),
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "fixture_attributes::StandardAttrs",
            ParanoidArgs {
                fixture: "fixture_attributes",
                relative_file_path: "src/lib.rs",
                ident: "StandardAttrs",
                expected_path: &["crate"],
                item_kind: ItemKind::Struct,
                expected_cfg: None,
            },
            ExpectedStructNode {
                name: "StandardAttrs",
                span: Src::Ends {
                    first: "#[derive(Debug, Clone, Copy)] // derive attribute\npub struct StandardAttrs {",
                    last: "}",
                    lines: 5,
                },
                visibility: VisibilityKind::Public,
                fields: vec![ExpectedFieldNode {
                    name: Some("field"),
                    visibility: VisibilityKind::Inherited,
                    attributes: vec![Attribute {
                        name: "allow".to_string(),
                        args: vec!["dead_code".to_string()],
                        value: None,
                    }],
                    cfgs: vec![],
                }],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![Attribute {
                    name: "derive".to_string(),
                    args: vec!["Debug".to_string(), "Clone".to_string(), "Copy".to_string()],
                    value: None,
                }],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        // All three kinds of generic parameters.
        row(
            "fixture_generics::ComplexGenericStruct",
            ParanoidArgs {
                fixture: "fixture_generics",
                relative_file_path: "src/lib.rs",
                ident: "ComplexGenericStruct",
                expected_path: &["crate"],
                item_kind: ItemKind::Struct,
                expected_cfg: None,
            },
            ExpectedStructNode {
                name: "ComplexGenericStruct",
                span: Src::Ends {
                    first: "pub struct ComplexGenericStruct<'a, T: Display + Clone, const N: usize> {",
                    last: "}",
                    lines: 5,
                },
                visibility: VisibilityKind::Public,
                fields: vec![
                    plain_field(Some("field"), VisibilityKind::Inherited),
                    plain_field(Some("reference"), VisibilityKind::Inherited),
                    plain_field(Some("array"), VisibilityKind::Inherited),
                ],
                generic_params: vec![
                    ExpectedGenericParam::Lifetime {
                        name: "a",
                        bounds: vec![],
                    },
                    ExpectedGenericParam::Type {
                        name: "T",
                        bounds_count: 2,
                        default_is_some: false,
                    },
                    const_param("N"),
                ],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "fixture_type_resolution_v2::GenericDefault",
            ParanoidArgs {
                fixture: "fixture_type_resolution_v2",
                relative_file_path: "src/lib.rs",
                ident: "GenericDefault",
                expected_path: &["crate"],
                item_kind: ItemKind::Struct,
                expected_cfg: None,
            },
            ExpectedStructNode {
                name: "GenericDefault",
                span: Src::Whole("pub struct GenericDefault<T = LocalType>(T);"),
                visibility: VisibilityKind::Public,
                fields: vec![plain_field(None, VisibilityKind::Inherited)],
                generic_params: vec![ExpectedGenericParam::Type {
                    name: "T",
                    bounds_count: 0,
                    default_is_some: true,
                }],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        // One predicate with two bounds.
        row(
            "fixture_type_resolution_v2::WhereMultiBound",
            ParanoidArgs {
                fixture: "fixture_type_resolution_v2",
                relative_file_path: "src/lib.rs",
                ident: "WhereMultiBound",
                expected_path: &["crate"],
                item_kind: ItemKind::Struct,
                expected_cfg: None,
            },
            ExpectedStructNode {
                name: "WhereMultiBound",
                span: Src::Whole(
                    "pub struct WhereMultiBound<T>(T)\nwhere\n    T: LocalTrait + ExtraTrait;",
                ),
                visibility: VisibilityKind::Public,
                fields: vec![plain_field(None, VisibilityKind::Inherited)],
                generic_params: vec![ExpectedGenericParam::Type {
                    name: "T",
                    bounds_count: 0,
                    default_is_some: false,
                }],
                where_predicates: vec![where_predicate(2)],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        // Two predicates with one bound each.
        row(
            "fixture_type_resolution_v2::WhereMultiPredicate",
            ParanoidArgs {
                fixture: "fixture_type_resolution_v2",
                relative_file_path: "src/lib.rs",
                ident: "WhereMultiPredicate",
                expected_path: &["crate"],
                item_kind: ItemKind::Struct,
                expected_cfg: None,
            },
            ExpectedStructNode {
                name: "WhereMultiPredicate",
                span: Src::Whole(
                    "pub struct WhereMultiPredicate<T, U>(T, U)\nwhere\n    T: LocalTrait,\n    U: ExtraTrait;",
                ),
                visibility: VisibilityKind::Public,
                fields: vec![
                    plain_field(None, VisibilityKind::Inherited),
                    plain_field(None, VisibilityKind::Inherited),
                ],
                generic_params: vec![
                    ExpectedGenericParam::Type {
                        name: "T",
                        bounds_count: 0,
                        default_is_some: false,
                    },
                    ExpectedGenericParam::Type {
                        name: "U",
                        bounds_count: 0,
                        default_is_some: false,
                    },
                ],
                where_predicates: vec![where_predicate(1), where_predicate(1)],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        // `feature_a` is on by default. A second struct of this name, for when it is off, is not in the graph.
        row(
            "fixture_conflation::CfgGatedStruct",
            ParanoidArgs {
                fixture: "fixture_conflation",
                relative_file_path: "src/lib.rs",
                ident: "CfgGatedStruct",
                expected_path: &["crate"],
                item_kind: ItemKind::Struct,
                expected_cfg: Some(&["feature = \"feature_a\""]),
            },
            ExpectedStructNode {
                name: "CfgGatedStruct",
                span: Src::Ends {
                    first: "#[cfg(feature = \"feature_a\")]\npub struct CfgGatedStruct {",
                    last: "}",
                    lines: 5,
                },
                visibility: VisibilityKind::Public,
                fields: vec![plain_field(Some("field_a"), VisibilityKind::Public)],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec!["feature = \"feature_a\""],
            },
        ),
        // The second field is switched off. It is no part of the node, but its text belongs to the span and the hash.
        row(
            "fixture_conflation::CfgGatedFieldsStruct",
            ParanoidArgs {
                fixture: "fixture_conflation",
                relative_file_path: "src/lib.rs",
                ident: "CfgGatedFieldsStruct",
                expected_path: &["crate"],
                item_kind: ItemKind::Struct,
                expected_cfg: None,
            },
            ExpectedStructNode {
                name: "CfgGatedFieldsStruct",
                span: Src::Ends {
                    first: "pub struct CfgGatedFieldsStruct {",
                    last: "}",
                    lines: 6,
                },
                visibility: VisibilityKind::Public,
                fields: vec![ExpectedFieldNode {
                    name: Some("gated_field"),
                    visibility: VisibilityKind::Public,
                    attributes: vec![],
                    cfgs: vec!["feature = \"feature_a\""],
                }],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "fixture_rare_items::Borrowed",
            ParanoidArgs {
                ident: "Borrowed",
                ..QUALIFIERS
            },
            ExpectedStructNode {
                name: "Borrowed",
                span: Src::Ends {
                    first: "/// Every kind of predicate.",
                    last: "F: 'c;",
                    lines: 8,
                },
                visibility: VisibilityKind::Public,
                fields: vec![plain_field(None, VisibilityKind::Inherited); 4],
                generic_params: vec![
                    lifetime_param("a", vec![]),
                    lifetime_param("b", vec![]),
                    lifetime_param("c", vec![]),
                    type_param("F", 0),
                ],
                where_predicates: vec![
                    outlives("a", vec!["b", "c"]),
                    bound_predicate(vec!["x", "y"], 1),
                    where_predicate(1),
                    outlives("b", vec![]),
                    where_predicate(1),
                ],
                attributes: vec![],
                docstring: Some("Every kind of predicate."),
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "fixture_rare_items::Computed",
            ParanoidArgs {
                ident: "Computed",
                ..QUALIFIERS
            },
            ExpectedStructNode {
                name: "Computed",
                span: Src::Whole("pub struct Computed<const N: usize = { 1 + 2 }>([u8; N]);"),
                visibility: VisibilityKind::Public,
                fields: vec![plain_field(None, VisibilityKind::Inherited)],
                generic_params: vec![default_const("N", "{ 1 + 2 }")],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "fixture_rare_items::Pointer",
            ParanoidArgs {
                ident: "Pointer",
                ..QUALIFIERS
            },
            ExpectedStructNode {
                name: "Pointer",
                span: Src::Whole("pub struct Pointer(*const u8);"),
                visibility: VisibilityKind::Public,
                fields: vec![plain_field(None, VisibilityKind::Inherited)],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
    ]
}
