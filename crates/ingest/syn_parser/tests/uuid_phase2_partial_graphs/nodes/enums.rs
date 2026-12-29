//! Tests for `EnumNode` parsing and field extraction.
//!
//! ## Test Coverage Analysis
//!
//! *   **Fixture:** `tests/fixture_crates/fixture_nodes/src/enums.rs`
//! *   **Tests:** `crates/ingest/syn_parser/tests/uuid_phase2_partial_graphs/nodes/enums.rs` (using `paranoid_test_fields_and_values!`)
//!
//! ### 1. Coverage of Fixture Items:
//!
//! The rows in `crates/test-tables/src/tables/enums.rs` cover the following enums from the fixture:
//!
//! *   **Basic Enums:**
//!     *   `SampleEnum1`: Simple public enum with unit variants.
//!     *   `EnumWithData`: Public enum with tuple variants.
//!     *   `DocumentedEnum`: Public enum with a doc comment.
//!     *   `SampleEnum`: Public enum with struct-like variants.
//! *   **Visibility:**
//!     *   `PrivateEnum`: Enum with default (private) visibility.
//!     *   `CrateEnum`: Enum with `pub(crate)` visibility.
//! *   **Generics:**
//!     *   `GenericEnum<'a, T: Default + Clone, const N: usize> where T: Send`: Public enum with lifetime, type, and const generic parameters, plus a `where` clause. Includes a variant with a doc comment, and one that a `#[cfg]` switches off.
//! *   **Attributes & Discriminants:**
//!     *   `EnumWithAttributesAndDiscriminants`: Public enum with `#[repr(u16)]` and explicit/implicit discriminants. Includes a variant with an attribute and another with a doc comment.
//! *   **CFG Attributes:**
//!     *   `CfgEnum`: (Currently not tested due to cfg/feature complexity in test setup) Public enum conditionally compiled with `#[cfg(feature = "enum_main_feature")]`. Includes a variant also conditionally compiled.
//! *   **Mixed Variants:**
//!     *   `EnumWithMixedVariants`: Public enum with simple, multi-field tuple, and multi-field struct variants. Includes a variant with a doc comment and a field with a `#[cfg]` attribute.
//! *   **Isolated Generic Property Tests:**
//!     *   `JustTypeGeneric<A, B>`: Tests type generics.
//!     *   `JustLifetimeGeneric<'x, 'y>`: Tests lifetime generics.
//!     *   `JustConstGeneric<const X: usize, const Y: usize>`: Tests const generics.
//!     *   `JustWhereClause<T> where T: Copy`: Tests a simple `where` clause.
//! *   **Isolated Complex Field Tests:**
//!     *   `OnlyTupleVariants`: Tests multi-field tuple variants.
//!     *   `OnlyStructVariants`: Tests multi-field struct variants.
//!
//! **Conclusion for Fixture Coverage:** Good. The expanded fixture and corresponding test data cover a diverse range of enum definitions, except an enum that a feature switches on (`CfgEnum`).
//!
//! ### 2. What is compared
//!
//! Every value of the enum, its variants, their fields and its generic parameters, except types, which
//! `type_relations_v2.rs` checks. `a_change_of_any_value_of_an_enum_is_reported` in `changes.rs` proves it. Rare forms,
//! such as parts with a `cfg` that is on, are in `fixture_rare_items/src/parts.rs`.
//!
//! Not in the nodes, and so not in the tables: docs of variants and fields, the default of a const parameter, and
//! bounds with only lifetimes (`T: 'a`).

#![cfg(test)]
use ploke_test_tables::paranoid_test_fields_and_values;
use ploke_test_tables::tables::ENUMS;
// TypeKind currently unused but kept for consistency
// For new_test on ID types

// macro-related imports

paranoid_test_fields_and_values!(
    test_generic_enum_fields_and_values,
    "crate::enums::GenericEnum",
    ENUMS
);

// NOTE: We aren't handling conditional compilation selection yet.
// paranoid_test_fields_and_values!(
//     test_cfg_enum_fields_and_values,
//     "crate::enums::CfgEnum",
//     EXPECTED_ENUMS_ARGS,
//     EXPECTED_ENUMS_DATA,
//     syn_parser::parser::nodes::EnumNode,
//     syn_parser::parser::nodes::ExpectedEnumNode,
//     as_enum,
//     LOG_TEST_ENUM
// );
//
// m.insert(
//     "crate::enums::CfgEnum", // Assuming feature "enum_main_feature" is NOT active by default for tests
//     ExpectedEnumNode {
//         name: "CfgEnum",
//         visibility: VisibilityKind::Public,
//         variants_count: 0, // If 'enum_main_feature' is off, the enum itself is gone.
//                            // If 'enum_main_feature' is on, then:
//                            // variants_count would be 1 (AlwaysPresent) if 'enum_variant_feature' is off,
//                            // or 2 (AlwaysPresent, SometimesPresent) if 'enum_variant_feature' is on.
//                            // This highlights the complexity of testing cfg'd items without feature control.
//                            // For now, we assume the item is NOT present if its top-level cfg is off.
//         generic_params_count: 0,
//         attributes: vec![],
//         docstring: Some("Enum that is conditionally compiled."), // Docstring is on the item regardless of cfg for parsing
//         tracking_hash_is_some: true, // Tracking hash is based on the item as if it exists
//         cfgs: vec!["feature = \"enum_main_feature\"".to_string()], // The cfg itself
//     },
// );
//
// m.insert(
//     "crate::enums::CfgEnum",
//     ParanoidArgs {
//         fixture: "fixture_nodes",
//         relative_file_path: "src/enums.rs",
//         ident: "CfgEnum",
//         expected_path: &["crate", "enums"],
//         item_kind: ItemKind::Enum,
//         expected_cfg: Some(&["feature = \"enum_main_feature\""]),
//     },
// );
//
//

paranoid_test_fields_and_values!(
    test_sample_enum_fields_and_values,
    "crate::enums::SampleEnum",
    ENUMS
);

paranoid_test_fields_and_values!(
    test_sample_enum1_fields_and_values,
    "crate::enums::SampleEnum1",
    ENUMS
);

paranoid_test_fields_and_values!(
    test_enum_with_data_fields_and_values,
    "crate::enums::EnumWithData",
    ENUMS
);

paranoid_test_fields_and_values!(
    test_documented_enum_fields_and_values,
    "crate::enums::DocumentedEnum",
    ENUMS
);

// --- New Tests ---
paranoid_test_fields_and_values!(
    test_private_enum_fields_and_values,
    "crate::enums::PrivateEnum",
    ENUMS
);

paranoid_test_fields_and_values!(
    test_crate_enum_fields_and_values,
    "crate::enums::CrateEnum",
    ENUMS
);

paranoid_test_fields_and_values!(
    test_enum_with_attributes_and_discriminants_fields_and_values,
    "crate::enums::EnumWithAttributesAndDiscriminants",
    ENUMS
);

paranoid_test_fields_and_values!(
    test_enum_with_mixed_variants_fields_and_values,
    "crate::enums::EnumWithMixedVariants",
    ENUMS
);

// --- Tests for New Enums for Isolated Generic Property Testing ---
paranoid_test_fields_and_values!(
    test_just_type_generic_fields_and_values,
    "crate::enums::JustTypeGeneric",
    ENUMS
);

paranoid_test_fields_and_values!(
    test_just_lifetime_generic_fields_and_values,
    "crate::enums::JustLifetimeGeneric",
    ENUMS
);

paranoid_test_fields_and_values!(
    test_just_const_generic_fields_and_values,
    "crate::enums::JustConstGeneric",
    ENUMS
);

paranoid_test_fields_and_values!(
    test_just_where_clause_fields_and_values,
    "crate::enums::JustWhereClause",
    ENUMS
);

// --- Tests for New Enums for Isolated Complex Field Testing ---
paranoid_test_fields_and_values!(
    test_only_tuple_variants_fields_and_values,
    "crate::enums::OnlyTupleVariants",
    ENUMS
);

paranoid_test_fields_and_values!(
    test_only_struct_variants_fields_and_values,
    "crate::enums::OnlyStructVariants",
    ENUMS
);
