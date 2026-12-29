//! Enums.

use std::sync::LazyLock;

use ploke_core::ItemKind;
use syn_parser::parser::expect::{ExpectedGenericParam, HashOf, Src};
use syn_parser::parser::nodes::{
    Attribute, EnumNode, ExpectedEnumNode, ExpectedFieldNode, ExpectedVariantNode,
};
use syn_parser::parser::types::VisibilityKind::*;

use super::parts::{
    const_param, default_const, field, lifetime_param, outlives, type_param, unnamed_field,
    variant, where_predicate,
};
use crate::ParanoidArgs;
use crate::table::{Row, Table, row};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 0] = [];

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
                span: Src::Whole(
                    "/// An enum demonstrating struct-like variants.\npub enum SampleEnum {\n    Variant1,\n    Variant2 { value: i32 },\n    Variant3,\n}",
                ),
                visibility: Public,
                variants: vec![
                    variant("Variant1", vec![]),
                    variant("Variant2", vec![field("value", Inherited)]),
                    variant("Variant3", vec![]),
                ],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: Some("An enum demonstrating struct-like variants."),
                tracking_hash: Some(HashOf::Source),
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
                span: Src::Whole(
                    "/// A simple public enum with unit-like variants.\npub enum SampleEnum1 {\n    Variant1,\n    Variant2,\n}",
                ),
                visibility: Public,
                variants: vec![variant("Variant1", vec![]), variant("Variant2", vec![])],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: Some("A simple public enum with unit-like variants."),
                tracking_hash: Some(HashOf::Source),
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
                span: Src::Whole(
                    "/// An enum demonstrating variants with unnamed (tuple) data.\npub enum EnumWithData {\n    Variant1(i32),\n    Variant2(String),\n}",
                ),
                visibility: Public,
                variants: vec![
                    variant("Variant1", vec![unnamed_field(Inherited)]),
                    variant("Variant2", vec![unnamed_field(Inherited)]),
                ],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: Some("An enum demonstrating variants with unnamed (tuple) data."),
                tracking_hash: Some(HashOf::Source),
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
                span: Src::Whole(
                    "/// An enum with a doc comment.\n/// This is a documented enum\npub enum DocumentedEnum {\n    Variant1,\n    Variant2,\n}",
                ),
                visibility: Public,
                variants: vec![variant("Variant1", vec![]), variant("Variant2", vec![])],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: Some("An enum with a doc comment.\nThis is a documented enum"),
                tracking_hash: Some(HashOf::Source),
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
                span: Src::Whole("enum PrivateEnum {\n    A,\n}"),
                visibility: Inherited, // Default visibility
                variants: vec![variant("A", vec![])],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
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
                span: Src::Whole("pub(crate) enum CrateEnum {\n    B,\n}"),
                visibility: Crate,
                variants: vec![variant("B", vec![])],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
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
                span: Src::Whole(
                    "/// Enum with `#[repr]` attribute and explicit discriminants.\n#[repr(u16)]\npub enum EnumWithAttributesAndDiscriminants {\n    Up = 1,\n    #[allow(dead_code)] // Attribute on a variant\n    Down, // Implicitly 2\n    Left = 10,\n    /// Doc comment on a variant with an implicit discriminant.\n    Right, // Implicitly 11\n}",
                ),
                visibility: Public,
                variants: vec![
                    ExpectedVariantNode {
                        discriminant: Some("1"),
                        ..variant("Up", vec![])
                    },
                    ExpectedVariantNode {
                        attributes: vec![Attribute {
                            name: "allow".to_string(),
                            args: vec!["dead_code".to_string()],
                            value: None,
                        }],
                        ..variant("Down", vec![])
                    },
                    ExpectedVariantNode {
                        discriminant: Some("10"),
                        ..variant("Left", vec![])
                    },
                    variant("Right", vec![]),
                ],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![Attribute {
                    name: "repr".to_string(),
                    args: vec!["u16".to_string()],
                    value: None,
                }],
                docstring: Some("Enum with `#[repr]` attribute and explicit discriminants."),
                tracking_hash: Some(HashOf::Source),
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
                span: Src::Whole(
                    "/// Enum with various variant kinds for detailed field parsing (though not fully checked by ExpectedEnumNode yet).\npub enum EnumWithMixedVariants {\n    Simple,\n    TupleMulti(i32, String, bool),\n    StructMulti {\n        id: u32,\n        #[cfg(feature = \"enum_field_feature\")]\n        name: String,\n        active: bool,\n    },\n    /// Doc on a unit variant within a mixed enum.\n    UnitWithDoc,\n}",
                ),
                visibility: Public,
                // The feature `enum_field_feature` is off, so the field `name` does not exist.
                variants: vec![
                    variant("Simple", vec![]),
                    variant(
                        "TupleMulti",
                        vec![
                            unnamed_field(Inherited),
                            unnamed_field(Inherited),
                            unnamed_field(Inherited),
                        ],
                    ),
                    variant(
                        "StructMulti",
                        vec![field("id", Inherited), field("active", Inherited)],
                    ),
                    variant("UnitWithDoc", vec![]),
                ],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: Some(
                    "Enum with various variant kinds for detailed field parsing (though not fully checked by ExpectedEnumNode yet).",
                ),
                tracking_hash: Some(HashOf::Source),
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
                span: Src::Whole(
                    "/// Enum solely for testing type generics.\npub enum JustTypeGeneric<A, B> {\n    VariantA(A),\n    VariantB(B),\n}",
                ),
                visibility: Public,
                variants: vec![
                    variant("VariantA", vec![unnamed_field(Inherited)]),
                    variant("VariantB", vec![unnamed_field(Inherited)]),
                ],
                generic_params: vec![type_param("A", 0), type_param("B", 0)],
                where_predicates: vec![],
                attributes: vec![],
                docstring: Some("Enum solely for testing type generics."),
                tracking_hash: Some(HashOf::Source),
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
                span: Src::Whole(
                    "/// Enum solely for testing lifetime generics.\npub enum JustLifetimeGeneric<'x, 'y> {\n    VariantX(&'x i32),\n    VariantY(&'y str),\n}",
                ),
                visibility: Public,
                variants: vec![
                    variant("VariantX", vec![unnamed_field(Inherited)]),
                    variant("VariantY", vec![unnamed_field(Inherited)]),
                ],
                generic_params: vec![lifetime_param("x", vec![]), lifetime_param("y", vec![])],
                where_predicates: vec![],
                attributes: vec![],
                docstring: Some("Enum solely for testing lifetime generics."),
                tracking_hash: Some(HashOf::Source),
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
                span: Src::Whole(
                    "/// Enum solely for testing const generics.\npub enum JustConstGeneric<const X: usize, const Y: usize> {\n    VariantX([u8; X]),\n    VariantY([u16; Y]),\n}",
                ),
                visibility: Public,
                variants: vec![
                    variant("VariantX", vec![unnamed_field(Inherited)]),
                    variant("VariantY", vec![unnamed_field(Inherited)]),
                ],
                generic_params: vec![const_param("X"), const_param("Y")],
                where_predicates: vec![],
                attributes: vec![],
                docstring: Some("Enum solely for testing const generics."),
                tracking_hash: Some(HashOf::Source),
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
                span: Src::Whole(
                    "/// Enum solely for testing a simple where clause.\npub enum JustWhereClause<T>\nwhere\n    T: Copy,\n{\n    Data(T),\n}",
                ),
                visibility: Public,
                variants: vec![variant("Data", vec![unnamed_field(Inherited)])],
                generic_params: vec![type_param("T", 0)],
                where_predicates: vec![where_predicate(1)],
                attributes: vec![],
                docstring: Some("Enum solely for testing a simple where clause."),
                tracking_hash: Some(HashOf::Source),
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
                span: Src::Whole(
                    "/// Enum solely for testing multi-field tuple variants.\npub enum OnlyTupleVariants {\n    Point(i32, i32, i32),\n    Color(u8, u8, u8, u8),\n}",
                ),
                visibility: Public,
                variants: vec![
                    variant(
                        "Point",
                        vec![
                            unnamed_field(Inherited),
                            unnamed_field(Inherited),
                            unnamed_field(Inherited),
                        ],
                    ),
                    variant(
                        "Color",
                        vec![
                            unnamed_field(Inherited),
                            unnamed_field(Inherited),
                            unnamed_field(Inherited),
                            unnamed_field(Inherited),
                        ],
                    ),
                ],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: Some("Enum solely for testing multi-field tuple variants."),
                tracking_hash: Some(HashOf::Source),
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
                span: Src::Whole(
                    "/// Enum solely for testing multi-field struct variants.\npub enum OnlyStructVariants {\n    User { id: u64, username: String },\n    Product { sku: String, price: f32, in_stock: bool },\n}",
                ),
                visibility: Public,
                variants: vec![
                    variant(
                        "User",
                        vec![field("id", Inherited), field("username", Inherited)],
                    ),
                    variant(
                        "Product",
                        vec![
                            field("sku", Inherited),
                            field("price", Inherited),
                            field("in_stock", Inherited),
                        ],
                    ),
                ],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: Some("Enum solely for testing multi-field struct variants."),
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::enums::GenericEnum",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/enums.rs",
                ident: "GenericEnum",
                expected_path: &["crate", "enums"],
                item_kind: ItemKind::Enum,
                expected_cfg: None,
            },
            ExpectedEnumNode {
                name: "GenericEnum",
                span: Src::Whole(
                    "/// Enum with lifetime, type, and const generic parameters, and a where clause.\n#[derive(Debug, Clone)] // Attribute for testing\npub enum GenericEnum<'a, T: Default + Clone, const N: usize>\nwhere\n    T: Send, // Where clause\n{\n    /// Doc comment on a generic variant.\n    GenericVariant(T),\n    LifetimeVariant(&'a str),\n    ConstGenericVariant([u8; N]),\n    #[cfg(feature = \"enum_feature_one\")] // CFG on a variant\n    ConditionalGeneric(Option<T>),\n}",
                ),
                visibility: Public,
                // The feature `enum_feature_one` is off, so the variant `ConditionalGeneric` does not exist.
                variants: vec![
                    variant("GenericVariant", vec![unnamed_field(Inherited)]),
                    variant("LifetimeVariant", vec![unnamed_field(Inherited)]),
                    variant("ConstGenericVariant", vec![unnamed_field(Inherited)]),
                ],
                generic_params: vec![
                    lifetime_param("a", vec![]),
                    type_param("T", 2),
                    const_param("N"),
                ],
                where_predicates: vec![where_predicate(1)],
                attributes: vec![Attribute {
                    name: "derive".to_string(),
                    args: vec!["Debug".to_string(), "Clone".to_string()],
                    value: None,
                }],
                docstring: Some(
                    "Enum with lifetime, type, and const generic parameters, and a where clause.",
                ),
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::new_test_module::NewTestEnum",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/new_test_module.rs",
                ident: "NewTestEnum",
                expected_path: &["crate", "new_test_module"],
                item_kind: ItemKind::Enum,
                expected_cfg: None,
            },
            ExpectedEnumNode {
                name: "NewTestEnum",
                span: Src::Whole(
                    "/// A new enum for testing pattern matching\n#[derive(Debug)]\npub enum NewTestEnum {\n    /// Simple variant with no data\n    Empty,\n    /// Variant with string data\n    WithData(String),\n    /// Variant with tuple data\n    WithTuple(u32, String),\n    /// Nested struct variant\n    Complex { \n        label: String, \n        value: i64 \n    },\n}",
                ),
                visibility: Public,
                variants: vec![
                    variant("Empty", vec![]),
                    variant("WithData", vec![unnamed_field(Inherited)]),
                    variant(
                        "WithTuple",
                        vec![unnamed_field(Inherited), unnamed_field(Inherited)],
                    ),
                    variant(
                        "Complex",
                        vec![field("label", Inherited), field("value", Inherited)],
                    ),
                ],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![Attribute {
                    name: "derive".to_string(),
                    args: vec!["Debug".to_string()],
                    value: None,
                }],
                docstring: Some("A new enum for testing pattern matching"),
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        // The value of a discriminant is the text of its expression, with the spaces of `quote`.
        row(
            "fixture_rare_items::Discriminants",
            ParanoidArgs {
                fixture: "fixture_rare_items",
                relative_file_path: "src/parts.rs",
                ident: "Discriminants",
                expected_path: &["crate", "parts"],
                item_kind: ItemKind::Enum,
                expected_cfg: None,
            },
            ExpectedEnumNode {
                name: "Discriminants",
                span: Src::Whole(
                    "/// Discriminants that are more than a number.\n#[repr(i8)]\npub enum Discriminants {\n    Negative = -1,\n    Shifted = 1 << 2,\n    Named = LIMIT,\n    Next,\n}",
                ),
                visibility: Public,
                variants: vec![
                    ExpectedVariantNode {
                        discriminant: Some("- 1"),
                        ..variant("Negative", vec![])
                    },
                    ExpectedVariantNode {
                        discriminant: Some("1 << 2"),
                        ..variant("Shifted", vec![])
                    },
                    ExpectedVariantNode {
                        discriminant: Some("LIMIT"),
                        ..variant("Named", vec![])
                    },
                    variant("Next", vec![]),
                ],
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![Attribute {
                    name: "repr".to_string(),
                    args: vec!["i8".to_string()],
                    value: None,
                }],
                docstring: Some("Discriminants that are more than a number."),
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        // The parts with `cfg(feature = "absent")` do not exist, and do not count in the ID of an unnamed field.
        row(
            "fixture_rare_items::Parts",
            ParanoidArgs {
                fixture: "fixture_rare_items",
                relative_file_path: "src/parts.rs",
                ident: "Parts",
                expected_path: &["crate", "parts"],
                item_kind: ItemKind::Enum,
                expected_cfg: Some(&["not (feature = \"absent\")"]),
            },
            ExpectedEnumNode {
                name: "Parts",
                span: Src::Ends {
                    first: "/// Generic parameters, conditions and attributes, on the enum, its variants and their fields.\n#[derive(Clone)]",
                    last: "}",
                    lines: 29,
                },
                visibility: Public,
                variants: vec![
                    ExpectedVariantNode {
                        attributes: vec![Attribute {
                            name: "deprecated".to_string(),
                            args: vec!["note = \"use `Second`\"".to_string()],
                            value: None,
                        }],
                        cfgs: vec!["not (feature = \"absent\")"],
                        ..variant(
                            "First",
                            vec![
                                ExpectedFieldNode {
                                    attributes: vec![Attribute {
                                        name: "allow".to_string(),
                                        args: vec!["unused".to_string()],
                                        value: None,
                                    }],
                                    cfgs: vec!["not (feature = \"absent\")"],
                                    ..unnamed_field(Inherited)
                                },
                                unnamed_field(Inherited),
                            ],
                        )
                    },
                    variant(
                        "Second",
                        vec![
                            ExpectedFieldNode {
                                attributes: vec![Attribute {
                                    name: "allow".to_string(),
                                    args: vec!["unused".to_string()],
                                    value: None,
                                }],
                                cfgs: vec!["not (feature = \"absent\")"],
                                ..field("list", Inherited)
                            },
                            field("size", Inherited),
                        ],
                    ),
                    variant("Third", vec![]),
                ],
                // `T: Clone + 'a` has one trait.
                generic_params: vec![
                    lifetime_param("a", vec![]),
                    lifetime_param("b", vec!["a"]),
                    ExpectedGenericParam::Type {
                        name: "T",
                        // `Clone + 'a`.
                        bounds_count: 2,
                        default_is_some: true,
                    },
                    default_const("N", "2"),
                ],
                // `T: Debug + Display`, `Option<T>: Clone` and `'b: 'a`.
                where_predicates: vec![
                    where_predicate(2),
                    where_predicate(1),
                    outlives("b", vec!["a"]),
                ],
                attributes: vec![
                    Attribute {
                        name: "derive".to_string(),
                        args: vec!["Clone".to_string()],
                        value: None,
                    },
                    Attribute {
                        name: "non_exhaustive".to_string(),
                        args: vec![],
                        value: None,
                    },
                ],
                docstring: Some(
                    "Generic parameters, conditions and attributes, on the enum, its variants and their fields.",
                ),
                tracking_hash: Some(HashOf::Source),
                cfgs: vec!["not (feature = \"absent\")"],
            },
        ),
    ]
}
