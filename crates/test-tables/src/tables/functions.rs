//! Functions outside of impls and traits.

use std::sync::LazyLock;

use ploke_core::ItemKind;
use syn_parser::parser::nodes::{ExpectedFunctionNode, FunctionNode};
use syn_parser::parser::types::VisibilityKind;

use crate::ParanoidArgs;
use crate::table::{Row, Table, row};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 24] = [
    "fixture_types/src/lib.rs crate::duplicate_names::process_ref",
    "fixture_types/src/lib.rs crate::duplicate_names::process_mut_ref",
    "fixture_types/src/lib.rs crate::duplicate_names::process_const_ptr",
    "fixture_types/src/lib.rs crate::duplicate_names::process_mut_ptr",
    "fixture_types/src/lib.rs crate::duplicate_names::apply_op",
    "fixture_types/src/lib.rs crate::duplicate_names::draw_object",
    "fixture_types/src/lib.rs crate::duplicate_names::process_impl_trait_arg",
    "fixture_types/src/lib.rs crate::duplicate_names::create_impl_trait_return",
    "fixture_types/src/lib.rs crate::duplicate_names::inferred_type_example",
    "fixture_types/src/func/return_types.rs crate::func::return_types::restricted_duplicate::math_operation_consumer",
    "fixture_types/src/func/return_types.rs crate::func::return_types::restricted_duplicate::math_operation_producer",
    "fixture_nodes/src/const_static.rs crate::const_static::five",
    "fixture_nodes/src/const_static.rs crate::const_static::use_all_const_static",
    "fixture_nodes/src/enums.rs crate::enums::ensure_features #[cfg(test)]",
    "fixture_nodes/src/imports.rs crate::imports::sub_imports::tuple_struct_from_grandparent_import",
    "fixture_nodes/src/imports.rs crate::imports::renamed_local_struct_import_param",
    "fixture_nodes/src/imports.rs crate::imports::glob_imported_documented_trait_bound",
    "fixture_nodes/src/imports.rs crate::imports::multi_hop_reexport_trait_bound",
    "fixture_nodes/src/imports.rs crate::imports::crate_boundary_type_alias_param",
    "fixture_nodes/src/imports.rs crate::imports::use_imported_items",
    "fixture_nodes/src/new_test_module.rs crate::new_test_module::demonstrate_new_module",
    "fixture_nodes/src/new_test_module.rs crate::new_test_module::tests::test_struct_creation",
    "fixture_nodes/src/new_test_module.rs crate::new_test_module::tests::test_enum_description",
    "fixture_nodes/src/new_test_module.rs crate::new_test_module::tests::test_trait_implementation",
];

pub static FUNCTIONS: LazyLock<Table<FunctionNode>> =
    LazyLock::new(|| Table::new(&MISSING, rows()));

fn rows() -> Vec<Row<FunctionNode>> {
    vec![
        row(
            "crate::process_tuple",
            ParanoidArgs {
                fixture: "fixture_types",
                relative_file_path: "src/lib.rs",
                ident: "process_tuple",
                expected_cfg: None,
                expected_path: &["crate"],
                item_kind: ItemKind::Function,
            },
            ExpectedFunctionNode {
                name: "process_tuple",
                visibility: VisibilityKind::Public,
                attributes: vec![],
                docstring: None,
                cfgs: vec![],
                tracking_hash_is_some: true,
                parameters_count: 1,
                generic_params_count: 0,
                return_type_is_some: true,
                body_is_some: true,
            },
        ),
        row(
            "crate::process_slice",
            ParanoidArgs {
                fixture: "fixture_types",
                relative_file_path: "src/lib.rs",
                ident: "process_slice",
                expected_cfg: None,
                expected_path: &["crate"],
                item_kind: ItemKind::Function,
            },
            ExpectedFunctionNode {
                name: "process_slice",
                visibility: VisibilityKind::Public,
                attributes: vec![],
                docstring: None,
                cfgs: vec![],
                tracking_hash_is_some: true,
                parameters_count: 1,
                generic_params_count: 0,
                return_type_is_some: true,
                body_is_some: true,
            },
        ),
        row(
            "crate::process_array",
            ParanoidArgs {
                fixture: "fixture_types",
                relative_file_path: "src/lib.rs",
                ident: "process_array",
                expected_cfg: None,
                expected_path: &["crate"],
                item_kind: ItemKind::Function,
            },
            ExpectedFunctionNode {
                name: "process_array",
                visibility: VisibilityKind::Public,
                attributes: vec![],
                docstring: None,
                cfgs: vec![],
                tracking_hash_is_some: true,
                parameters_count: 1,
                generic_params_count: 0,
                return_type_is_some: true,
                body_is_some: true,
            },
        ),
        row(
            "crate::process_ref",
            ParanoidArgs {
                fixture: "fixture_types",
                relative_file_path: "src/lib.rs",
                ident: "process_ref",
                expected_cfg: None,
                expected_path: &["crate"],
                item_kind: ItemKind::Function,
            },
            ExpectedFunctionNode {
                name: "process_ref",
                visibility: VisibilityKind::Public,
                attributes: vec![],
                docstring: None,
                cfgs: vec![],
                tracking_hash_is_some: true,
                parameters_count: 1,
                generic_params_count: 0,
                return_type_is_some: true,
                body_is_some: true,
            },
        ),
        row(
            "crate::process_mut_ref",
            ParanoidArgs {
                fixture: "fixture_types",
                relative_file_path: "src/lib.rs",
                ident: "process_mut_ref",
                expected_cfg: None,
                expected_path: &["crate"],
                item_kind: ItemKind::Function,
            },
            ExpectedFunctionNode {
                name: "process_mut_ref",
                visibility: VisibilityKind::Public,
                attributes: vec![],
                docstring: None,
                cfgs: vec![],
                tracking_hash_is_some: true,
                parameters_count: 1,
                generic_params_count: 0,
                return_type_is_some: false, // Returns implicit unit
                body_is_some: true,
            },
        ),
        row(
            "crate::apply_op",
            ParanoidArgs {
                fixture: "fixture_types",
                relative_file_path: "src/lib.rs",
                ident: "apply_op",
                expected_cfg: None,
                expected_path: &["crate"],
                item_kind: ItemKind::Function,
            },
            ExpectedFunctionNode {
                name: "apply_op",
                visibility: VisibilityKind::Public,
                attributes: vec![],
                docstring: None,
                cfgs: vec![],
                tracking_hash_is_some: true,
                parameters_count: 3,
                generic_params_count: 0,
                return_type_is_some: true,
                body_is_some: true,
            },
        ),
        row(
            "crate::process_const_ptr",
            ParanoidArgs {
                fixture: "fixture_types",
                relative_file_path: "src/lib.rs",
                ident: "process_const_ptr",
                expected_cfg: None,
                expected_path: &["crate"],
                item_kind: ItemKind::Function,
            },
            ExpectedFunctionNode {
                name: "process_const_ptr",
                visibility: VisibilityKind::Inherited, // private
                attributes: vec![],
                docstring: None,
                cfgs: vec![],
                tracking_hash_is_some: true,
                parameters_count: 1,
                generic_params_count: 0,
                return_type_is_some: true,
                body_is_some: true,
            },
        ),
        row(
            "crate::process_mut_ptr",
            ParanoidArgs {
                fixture: "fixture_types",
                relative_file_path: "src/lib.rs",
                ident: "process_mut_ptr",
                expected_cfg: None,
                expected_path: &["crate"],
                item_kind: ItemKind::Function,
            },
            ExpectedFunctionNode {
                name: "process_mut_ptr",
                visibility: VisibilityKind::Inherited, // private
                attributes: vec![],
                docstring: None,
                cfgs: vec![],
                tracking_hash_is_some: true,
                parameters_count: 1,
                generic_params_count: 0,
                return_type_is_some: false, // Returns implicit unit
                body_is_some: true,
            },
        ),
        row(
            "crate::draw_object",
            ParanoidArgs {
                fixture: "fixture_types",
                relative_file_path: "src/lib.rs",
                ident: "draw_object",
                expected_cfg: None,
                expected_path: &["crate"],
                item_kind: ItemKind::Function,
            },
            ExpectedFunctionNode {
                name: "draw_object",
                visibility: VisibilityKind::Public,
                attributes: vec![],
                docstring: None,
                cfgs: vec![],
                tracking_hash_is_some: true,
                parameters_count: 1,
                generic_params_count: 0,
                return_type_is_some: false, // Returns implicit unit
                body_is_some: true,
            },
        ),
        row(
            "crate::process_impl_trait_arg",
            ParanoidArgs {
                fixture: "fixture_types",
                relative_file_path: "src/lib.rs",
                ident: "process_impl_trait_arg",
                expected_cfg: None,
                expected_path: &["crate"],
                item_kind: ItemKind::Function,
            },
            ExpectedFunctionNode {
                name: "process_impl_trait_arg",
                visibility: VisibilityKind::Public,
                attributes: vec![],
                docstring: None,
                cfgs: vec![],
                tracking_hash_is_some: true,
                parameters_count: 1,
                generic_params_count: 0,
                return_type_is_some: false, // Returns implicit unit
                body_is_some: true,
            },
        ),
        row(
            "crate::create_impl_trait_return",
            ParanoidArgs {
                fixture: "fixture_types",
                relative_file_path: "src/lib.rs",
                ident: "create_impl_trait_return",
                expected_cfg: None,
                expected_path: &["crate"],
                item_kind: ItemKind::Function,
            },
            ExpectedFunctionNode {
                name: "create_impl_trait_return",
                visibility: VisibilityKind::Public,
                attributes: vec![],
                docstring: None,
                cfgs: vec![],
                tracking_hash_is_some: true,
                parameters_count: 0,
                generic_params_count: 0,
                return_type_is_some: true,
                body_is_some: true,
            },
        ),
        row(
            "crate::inferred_type_example",
            ParanoidArgs {
                fixture: "fixture_types",
                relative_file_path: "src/lib.rs",
                ident: "inferred_type_example",
                expected_cfg: None,
                expected_path: &["crate"],
                item_kind: ItemKind::Function,
            },
            ExpectedFunctionNode {
                name: "inferred_type_example",
                visibility: VisibilityKind::Public,
                attributes: vec![],
                docstring: None,
                cfgs: vec![],
                tracking_hash_is_some: true,
                parameters_count: 0,
                generic_params_count: 0,
                return_type_is_some: false, // Returns implicit unit
                body_is_some: true,
            },
        ),
        // consumes_point in src/func/return_types.rs
        // Functions in src/func/return_types.rs
        row(
            "crate::func::return_types::consumes_point",
            ParanoidArgs {
                fixture: "fixture_types",
                relative_file_path: "src/func/return_types.rs",
                ident: "consumes_point", // Corresponds to DATA key
                expected_cfg: None,
                expected_path: &["crate", "func", "return_types"],
                item_kind: ItemKind::Function,
            },
            ExpectedFunctionNode {
                // Renamed key to be unique
                name: "consumes_point",
                visibility: VisibilityKind::Crate, // pub(crate)
                attributes: vec![],
                docstring: None,
                cfgs: vec![],
                tracking_hash_is_some: true,
                parameters_count: 1,
                generic_params_count: 0,
                return_type_is_some: true, // returns bool
                body_is_some: true,
            },
        ),
        // generic_func in src/func/return_types.rs
        row(
            "crate::func::return_types::generic_func",
            ParanoidArgs {
                fixture: "fixture_types",
                relative_file_path: "src/func/return_types.rs",
                ident: "generic_func", // Corresponds to DATA key
                expected_cfg: None,
                expected_path: &["crate", "func", "return_types"],
                item_kind: ItemKind::Function,
            },
            ExpectedFunctionNode {
                // Renamed key
                name: "generic_func",
                visibility: VisibilityKind::Crate, // pub(crate)
                attributes: vec![],
                docstring: None,
                cfgs: vec![],
                tracking_hash_is_some: true,
                parameters_count: 2,
                generic_params_count: 2,
                return_type_is_some: true, // returns T
                body_is_some: true,
            },
        ),
        // math_operation_consumer in src/func/return_types.rs
        row(
            "crate::func::return_types::math_operation_consumer",
            ParanoidArgs {
                fixture: "fixture_types",
                relative_file_path: "src/func/return_types.rs",
                ident: "math_operation_consumer",
                expected_cfg: None,
                expected_path: &["crate", "func", "return_types"],
                item_kind: ItemKind::Function,
            },
            ExpectedFunctionNode {
                name: "math_operation_consumer",
                visibility: VisibilityKind::Inherited, // private
                attributes: vec![],
                docstring: None,
                cfgs: vec![],
                tracking_hash_is_some: true,
                parameters_count: 3,
                generic_params_count: 0,
                return_type_is_some: true, // returns i32
                body_is_some: true,
            },
        ),
        // math_operation_producer in src/func/return_types.rs
        row(
            "crate::func::return_types::math_operation_producer",
            ParanoidArgs {
                fixture: "fixture_types",
                relative_file_path: "src/func/return_types.rs",
                ident: "math_operation_producer",
                expected_cfg: None,
                expected_path: &["crate", "func", "return_types"],
                item_kind: ItemKind::Function,
            },
            ExpectedFunctionNode {
                name: "math_operation_producer",
                visibility: VisibilityKind::Inherited, // private
                attributes: vec![],
                docstring: None,
                cfgs: vec![],
                tracking_hash_is_some: true,
                parameters_count: 0,
                generic_params_count: 0,
                return_type_is_some: true, // returns MathOperation
                body_is_some: true,
            },
        ),
        // consumes_point in src/func/return_types.rs/restricted_duplicate
        // Functions in src/func/return_types.rs/restricted_duplicate
        row(
            "crate::func::return_types::restricted_duplicate::consumes_point",
            ParanoidArgs {
                fixture: "fixture_types",
                relative_file_path: "src/func/return_types.rs", // File is still return_types.rs
                ident: "consumes_point",                        // Corresponds to DATA key
                expected_cfg: None,
                expected_path: &["crate", "func", "return_types", "restricted_duplicate"],
                item_kind: ItemKind::Function,
            },
            ExpectedFunctionNode {
                name: "consumes_point",
                visibility: VisibilityKind::Crate, // pub(crate)
                attributes: vec![],
                docstring: None,
                cfgs: vec![],
                tracking_hash_is_some: true,
                parameters_count: 1,
                generic_params_count: 0,
                return_type_is_some: true, // returns bool
                body_is_some: true,
            },
        ),
        // generic_func in src/func/return_types.rs/restricted_duplicate
        row(
            "crate::func::return_types::restricted_duplicate::generic_func",
            ParanoidArgs {
                fixture: "fixture_types",
                relative_file_path: "src/func/return_types.rs", // File is still return_types.rs
                ident: "generic_func",                          // Corresponds to DATA key
                expected_cfg: None,
                expected_path: &["crate", "func", "return_types", "restricted_duplicate"],
                item_kind: ItemKind::Function,
            },
            ExpectedFunctionNode {
                name: "generic_func",
                visibility: VisibilityKind::Crate, // pub(crate)
                attributes: vec![],
                docstring: None,
                cfgs: vec![],
                tracking_hash_is_some: true,
                parameters_count: 2,
                generic_params_count: 2,
                return_type_is_some: true, // returns T
                body_is_some: true,
            },
        ),
        // process_tuple in src/lib.rs/duplicate_names
        // Functions in src/lib.rs/duplicate_names
        row(
            "crate::duplicate_names::process_tuple",
            ParanoidArgs {
                fixture: "fixture_types",
                relative_file_path: "src/lib.rs",
                ident: "process_tuple", // Corresponds to DATA key
                expected_cfg: None,
                expected_path: &["crate", "duplicate_names"],
                item_kind: ItemKind::Function,
            },
            ExpectedFunctionNode {
                // Renamed key
                name: "process_tuple",
                visibility: VisibilityKind::Public,
                attributes: vec![],
                docstring: None,
                cfgs: vec![],
                tracking_hash_is_some: true,
                parameters_count: 1,
                generic_params_count: 0,
                return_type_is_some: true,
                body_is_some: true,
            },
        ),
        // process_slice in src/lib.rs/duplicate_names
        row(
            "crate::duplicate_names::process_slice",
            ParanoidArgs {
                fixture: "fixture_types",
                relative_file_path: "src/lib.rs",
                ident: "process_slice", // Corresponds to DATA key
                expected_cfg: None,
                expected_path: &["crate", "duplicate_names"],
                item_kind: ItemKind::Function,
            },
            ExpectedFunctionNode {
                // Renamed key
                name: "process_slice",
                visibility: VisibilityKind::Public,
                attributes: vec![],
                docstring: None,
                cfgs: vec![],
                tracking_hash_is_some: true,
                parameters_count: 1,
                generic_params_count: 0,
                return_type_is_some: true,
                body_is_some: true,
            },
        ),
        // process_array in src/lib.rs/duplicate_names
        row(
            "crate::duplicate_names::process_array",
            ParanoidArgs {
                fixture: "fixture_types",
                relative_file_path: "src/lib.rs",
                ident: "process_array", // Corresponds to DATA key
                expected_cfg: None,
                expected_path: &["crate", "duplicate_names"],
                item_kind: ItemKind::Function,
            },
            ExpectedFunctionNode {
                // Renamed key
                name: "process_array",
                visibility: VisibilityKind::Public,
                attributes: vec![],
                docstring: None,
                cfgs: vec![],
                tracking_hash_is_some: true,
                parameters_count: 1,
                generic_params_count: 0,
                return_type_is_some: true,
                body_is_some: true,
            },
        ),
    ]
}
