//! Tests for `FunctionNode` parsing and field extraction.
//!
//! ## Test Coverage Analysis
//!
//! *   **Fixture:** `tests/fixture_crates/fixture_types/src/lib.rs` and `tests/fixture_crates/fixture_types/src/func/return_types.rs`
//! *   **Tests:** `crates/ingest/syn_parser/tests/uuid_phase2_partial_graphs/nodes/functions.rs` (using `paranoid_test_fields_and_values!`)
//!
//! ### 1. Coverage of Fixture Items:
//!
//! The `EXPECTED_FUNCTIONS_DATA` and `EXPECTED_FUNCTIONS_ARGS` maps cover 21 distinct standalone function items from the `fixture_types` crate. This includes:
//! *   Functions at the crate root (`src/lib.rs`).
//! *   Functions within the `func::return_types` module.
//! *   Functions within the `func::return_types::restricted_duplicate` nested module.
//! *   Functions within the `duplicate_names` module in `src/lib.rs`.
//!
//! The covered functions test a variety of signatures, visibilities, parameter types (including tuples, slices, arrays, references, function pointers, trait objects, impl Trait), and return types.
//!
//! **Conclusion for Fixture Coverage:** Excellent. All standalone functions from the specified fixture files are covered by the `paranoid_test_fields_and_values!` tests.
//!
//! ### 2. Coverage of `FunctionNode` Property Variations:
//!
//! Based on the 21 items covered:
//!
//! *   `id: FunctionNodeId`: Implicitly covered by ID generation and lookup.
//! *   `name: String`: Excellent coverage (various unique names, including duplicates in different modules).
//! *   `span: (usize, usize)`: Not directly asserted by value in the new tests.
//! *   `visibility: VisibilityKind`: Excellent coverage (`Public`, `Inherited` (private), `Crate`).
//! *   `parameters: Vec<ParamData>`: Tested via `parameter_count`. Detailed `ParamData` (name, type_id, mutability, self) checks are not part of `ExpectedFunctionNode` but are implicitly part of `TypeId` generation for function signatures.
//! *   `return_type: Option<TypeId>`: Tested via `return_type_is_some`. The actual `TypeId` is not directly compared, but its presence/absence is.
//! *   `generic_params: Vec<GenericParamNode>`: Tested via `generic_param_count`. Detailed `GenericParamNode` checks are not part of `ExpectedFunctionNode`.
//! *   `attributes: Vec<Attribute>`: Good coverage (all tested functions currently have no attributes, so `vec![]` is consistently checked).
//! *   `docstring: Option<String>`: Good coverage (all tested functions currently have no docstrings, so `None` is consistently checked).
//! *   `body: Option<String>`: Tested via `body_is_some`. All tested functions have bodies.
//! *   `tracking_hash: Option<TrackingHash>`: Tested via `tracking_hash_check: true`, ensuring presence.
//! *   `cfgs: Vec<String>`: Poor coverage (all tested functions currently have no `cfg` attributes, so `vec![]` is consistently checked).
//!
//! **Conclusion for Property Variation Coverage:**
//! *   **Excellent:** `name`, `visibility`, `parameter_count`, `generic_param_count`, `return_type_is_some`, `body_is_some`, `tracking_hash_check`.
//! *   **Good (but limited variety):** `attributes` (only empty), `docstring` (only `None`).
//! *   **Poor:** `cfgs` (only empty).
//! *   **Not Directly Tested by `ExpectedFunctionNode`:** Specific details of `parameters` (like `ParamData` fields) and `generic_params` (like `GenericParamNode` fields), and the actual `TypeId` of `return_type`. These are indirectly involved in ID generation and type resolution but not asserted field-by-field in these tests.
//!
//! ### 3. Differences in Testing `FunctionNode` vs. Other Nodes:
//!
//! Testing `FunctionNode` focuses on:
//! *   Signature elements: Presence and count of parameters and generic parameters, and presence of a return type.
//! *   Basic metadata: Name, visibility, attributes, docstrings, CFGs.
//! *   The `body_is_some` check confirms the function has a definition.
//!
//! Unlike `ConstNode` or `StaticNode`, there's no `value` to check. Unlike `ImportNode`, there's no complex path or renaming logic.
//!
//! ### 4. Lost Coverage from Old Tests (and `cfg`-gated tests):
//!
//! The `cfg`-gated tests (`test_function_node_consumes_point_in_restricted_duplicate` and `test_function_node_generic_func_in_restricted_duplicate`) performed more detailed checks on:
//! *   Specific `TypeId`s of parameters and return types by looking them up in the `graph.type_graph` and asserting their `TypeKind`.
//! *   Specific names of parameters.
//! *   Specific names of generic type parameters (though not their bounds in detail).
//!
//! This level of detail for `TypeId` and parameter/generic names is **not currently replicated** by the `paranoid_test_fields_and_values!` macro for `FunctionNode`, as `ExpectedFunctionNode` only checks counts and presence.
//!
//! ### 5. Suggestions for Future Inclusions/Improvements:
//!
//! *   **Attributes & Docstrings:** Add fixture functions with attributes and docstrings to improve coverage for these fields.
//! *   **CFGs:** Add fixture functions with `#[cfg(...)]` attributes.
//! *   **Detailed Parameter/Generic/Return Type Checks:**
//!     *   Consider expanding `ExpectedFunctionNode` (and the derive macro) to optionally include expected `TypeId`s or `TypeKind` representations for parameters and return types. This would be a significant enhancement.
//!     *   Alternatively, create separate, more targeted tests (perhaps not using the `paranoid_test_fields_and_values!` macro) for verifying the detailed structure of `ParamData` and `GenericParamNode` for selected complex functions, similar to what the old `cfg`-gated tests were attempting.
//! *   **No-Body Functions:** Add tests for functions declared in traits or `extern` blocks that have no body (`body_is_some: false`).
//! *   **Async/Const/Unsafe Functions:** The current fixture doesn't heavily feature these. While the parser should handle them, specific tests could verify if any unique metadata related to these keywords (if stored on `FunctionNode`) is captured.

#![cfg(test)]

use crate::common::ParanoidArgs;
use crate::common::paranoid_test_fields_and_values; // For EXPECTED_FUNCTIONS_ARGS
use crate::common::rows::*;
use crate::common::run_phases_and_collect;
use lazy_static::lazy_static;
use ploke_core::IdTrait;
use ploke_core::ItemKind;
use std::collections::HashMap;
use syn_parser::TestIds;
use syn_parser::error::SynParserError; // Import ItemKind and TypeKind from ploke_core
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::nodes::ExpectedFunctionNode; // For ExpectedFunctionNode and Attribute
use syn_parser::parser::nodes::FunctionNode;
use syn_parser::parser::nodes::ModuleNodeId;
use syn_parser::parser::nodes::PrimaryNodeIdTrait;
use syn_parser::parser::nodes::ToUuidString;
use syn_parser::parser::types::GenericParamKind;
use syn_parser::parser::types::VisibilityKind;
// Remove TypeKind from here, already imported from ploke_core

pub const LOG_TEST_FUNCTION: &str = "log_test_function";

lazy_static! {
    static ref EXPECTED_FUNCTIONS_DATA: HashMap<&'static str, ExpectedFunctionNode> = {
        let mut m = HashMap::new();

        m.insert("crate::process_tuple", ExpectedFunctionNode {
            header: plain_header(),
            variadic: None,
            name: "process_tuple",
            visibility: VisibilityKind::Public,
            attributes: vec![],
            docstring: None,
            cfgs: vec![],
            text: text("pub fn process_tuple(p: Point) -> i32 {", "\n}"),
            parameters: vec![param("p")],
            generic_params: vec![],
            where_bounds: vec![],
            return_type_is_some: true,
            body_is_some: true,
        });
        m.insert("crate::process_slice", ExpectedFunctionNode {
            header: plain_header(),
            variadic: None,
            name: "process_slice",
            visibility: VisibilityKind::Public,
            attributes: vec![],
            docstring: None,
            cfgs: vec![],
            text: text("pub fn process_slice(s: &[u8]) -> usize {", "\n}"),
            parameters: vec![param("s")],
            generic_params: vec![],
            where_bounds: vec![],
            return_type_is_some: true,
            body_is_some: true,
        });
        m.insert("crate::process_array", ExpectedFunctionNode {
            header: plain_header(),
            variadic: None,
            name: "process_array",
            visibility: VisibilityKind::Public,
            attributes: vec![],
            docstring: None,
            cfgs: vec![],
            text: text("pub fn process_array(a: Buffer) -> u8 {", "\n}"),
            parameters: vec![param("a")],
            generic_params: vec![],
            where_bounds: vec![],
            return_type_is_some: true,
            body_is_some: true,
        });
        m.insert("crate::process_ref", ExpectedFunctionNode {
            header: plain_header(),
            variadic: None,
            name: "process_ref",
            visibility: VisibilityKind::Public,
            attributes: vec![],
            docstring: None,
            cfgs: vec![],
            text: text("pub fn process_ref(r: &String) -> usize {", "\n}"),
            parameters: vec![param("r")],
            generic_params: vec![],
            where_bounds: vec![],
            return_type_is_some: true,
            body_is_some: true,
        });
        m.insert("crate::process_mut_ref", ExpectedFunctionNode {
            header: plain_header(),
            variadic: None,
            name: "process_mut_ref",
            visibility: VisibilityKind::Public,
            attributes: vec![],
            docstring: None,
            cfgs: vec![],
            text: text("pub fn process_mut_ref(r: &mut String) {", "\n}"),
            parameters: vec![param("r")],
            generic_params: vec![],
            where_bounds: vec![],
            return_type_is_some: false, // Returns implicit unit
            body_is_some: true,
        });
        m.insert("crate::apply_op", ExpectedFunctionNode {
            header: plain_header(),
            variadic: None,
            name: "apply_op",
            visibility: VisibilityKind::Public,
            attributes: vec![],
            docstring: None,
            cfgs: vec![],
            text: text("pub fn apply_op(a: i32, b: i32, op: MathOperation) -> i32 {", "\n}"),
            parameters: vec![param("a"), param("b"), param("op")],
            generic_params: vec![],
            where_bounds: vec![],
            return_type_is_some: true,
            body_is_some: true,
        });
        m.insert("crate::process_const_ptr", ExpectedFunctionNode {
            header: plain_header(),
            variadic: None,
            name: "process_const_ptr",
            visibility: VisibilityKind::Inherited, // private
            attributes: vec![],
            docstring: None,
            cfgs: vec![],
            text: text("fn process_const_ptr(p: *const i32) -> i32 {", "\n}"),
            parameters: vec![param("p")],
            generic_params: vec![],
            where_bounds: vec![],
            return_type_is_some: true,
            body_is_some: true,
        });
        m.insert("crate::process_mut_ptr", ExpectedFunctionNode {
            header: plain_header(),
            variadic: None,
            name: "process_mut_ptr",
            visibility: VisibilityKind::Inherited, // private
            attributes: vec![],
            docstring: None,
            cfgs: vec![],
            text: text("fn process_mut_ptr(p: *mut i32) {", "\n}"),
            parameters: vec![param("p")],
            generic_params: vec![],
            where_bounds: vec![],
            return_type_is_some: false, // Returns implicit unit
            body_is_some: true,
        });
        m.insert("crate::draw_object", ExpectedFunctionNode {
            header: plain_header(),
            variadic: None,
            name: "draw_object",
            visibility: VisibilityKind::Public,
            attributes: vec![],
            docstring: None,
            cfgs: vec![],
            text: text("pub fn draw_object(obj: &dyn Drawable) {", "\n}"),
            parameters: vec![param("obj")],
            generic_params: vec![],
            where_bounds: vec![],
            return_type_is_some: false, // Returns implicit unit
            body_is_some: true,
        });
        m.insert("crate::process_impl_trait_arg", ExpectedFunctionNode {
            header: plain_header(),
            variadic: None,
            name: "process_impl_trait_arg",
            visibility: VisibilityKind::Public,
            attributes: vec![],
            docstring: None,
            cfgs: vec![],
            text: text("pub fn process_impl_trait_arg(arg: impl Debug) {", "\n}"),
            parameters: vec![param("arg")],
            generic_params: vec![],
            where_bounds: vec![],
            return_type_is_some: false, // Returns implicit unit
            body_is_some: true,
        });
        m.insert("crate::create_impl_trait_return", ExpectedFunctionNode {
            header: plain_header(),
            variadic: None,
            name: "create_impl_trait_return",
            visibility: VisibilityKind::Public,
            attributes: vec![],
            docstring: None,
            cfgs: vec![],
            text: text("pub fn create_impl_trait_return() -> impl Debug {", "\n}"),
            parameters: vec![],
            generic_params: vec![],
            where_bounds: vec![],
            return_type_is_some: true,
            body_is_some: true,
        });
        m.insert("crate::inferred_type_example", ExpectedFunctionNode {
            header: plain_header(),
            variadic: None,
            name: "inferred_type_example",
            visibility: VisibilityKind::Public,
            attributes: vec![],
            docstring: None,
            cfgs: vec![],
            text: text("pub fn inferred_type_example() {", "\n}"),
            parameters: vec![],
            generic_params: vec![],
            where_bounds: vec![],
            return_type_is_some: false, // Returns implicit unit
            body_is_some: true,
        });
        // consumes_point in src/func/return_types.rs
        m.insert("crate::func::return_types::consumes_point", ExpectedFunctionNode { // Renamed key to be unique
            header: plain_header(),
            variadic: None,
            name: "consumes_point",
            visibility: VisibilityKind::Crate, // pub(crate)
            attributes: vec![],
            docstring: None,
            cfgs: vec![],
            text: text("pub(crate) fn consumes_point(point: Point) -> bool {", "\n}"),
            parameters: vec![param("point")],
            generic_params: vec![],
            where_bounds: vec![],
            return_type_is_some: true, // returns bool
            body_is_some: true,
        });
        // generic_func in src/func/return_types.rs
        m.insert("crate::func::return_types::generic_func", ExpectedFunctionNode { // Renamed key
            header: plain_header(),
            variadic: None,
            name: "generic_func",
            visibility: VisibilityKind::Crate, // pub(crate)
            attributes: vec![],
            docstring: None,
            cfgs: vec![],
            text: text("pub(crate) fn generic_func<T: Display + Clone, S: Send + Sync>(first: T, unused_param: S) -> T {", "\n}"),
            parameters: vec![param("first"), param("unused_param")],
            generic_params: vec![type_param("T", 2), type_param("S", 2)],
            where_bounds: vec![],
            return_type_is_some: true, // returns T
            body_is_some: true,
        });
        // math_operation_consumer in src/func/return_types.rs
        m.insert("crate::func::return_types::math_operation_consumer", ExpectedFunctionNode {
            header: plain_header(),
            variadic: None,
            name: "math_operation_consumer",
            visibility: VisibilityKind::Inherited, // private
            attributes: vec![],
            docstring: None,
            cfgs: vec![],
            text: text("fn math_operation_consumer(func_param: MathOperation, x: i32, y: i32) -> i32 {", "\n}"),
            parameters: vec![param("func_param"), param("x"), param("y")],
            generic_params: vec![],
            where_bounds: vec![],
            return_type_is_some: true, // returns i32
            body_is_some: true,
        });
        // math_operation_producer in src/func/return_types.rs
        m.insert("crate::func::return_types::math_operation_producer", ExpectedFunctionNode {
            header: plain_header(),
            variadic: None,
            name: "math_operation_producer",
            visibility: VisibilityKind::Inherited, // private
            attributes: vec![],
            docstring: None,
            cfgs: vec![],
            text: text("fn math_operation_producer() -> MathOperation {", "\n}"),
            parameters: vec![],
            generic_params: vec![],
            where_bounds: vec![],
            return_type_is_some: true, // returns MathOperation
            body_is_some: true,
        });
        // consumes_point in src/func/return_types.rs/restricted_duplicate
        m.insert("crate::func::return_types::restricted_duplicate::consumes_point", ExpectedFunctionNode {
            header: plain_header(),
            variadic: None,
            name: "consumes_point",
            visibility: VisibilityKind::Crate, // pub(crate)
            attributes: vec![],
            docstring: None,
            cfgs: vec![],
            text: text("pub(crate) fn consumes_point(point: Point) -> bool {", "\n    }").after("pub(in crate::func) mod restricted_duplicate {"),
            parameters: vec![param("point")],
            generic_params: vec![],
            where_bounds: vec![],
            return_type_is_some: true, // returns bool
            body_is_some: true,
        });
        // generic_func in src/func/return_types.rs/restricted_duplicate
        m.insert("crate::func::return_types::restricted_duplicate::generic_func", ExpectedFunctionNode {
            header: plain_header(),
            variadic: None,
            name: "generic_func",
            visibility: VisibilityKind::Crate, // pub(crate)
            attributes: vec![],
            docstring: None,
            cfgs: vec![],
            text: text("pub(crate) fn generic_func<T: Display + Clone, S: Send + Sync>(first: T, unused_param: S) -> T {", "\n    }").after("pub(in crate::func) mod restricted_duplicate {"),
            parameters: vec![param("first"), param("unused_param")],
            generic_params: vec![type_param("T", 2), type_param("S", 2)],
            where_bounds: vec![],
            return_type_is_some: true, // returns T
            body_is_some: true,
        });
        // process_tuple in src/lib.rs/duplicate_names
        m.insert("crate::duplicate_names::process_tuple", ExpectedFunctionNode { // Renamed key
            header: plain_header(),
            variadic: None,
            name: "process_tuple",
            visibility: VisibilityKind::Public,
            attributes: vec![],
            docstring: None,
            cfgs: vec![],
            text: text("pub fn process_tuple(p: Point) -> i32 {", "\n    }").after("mod duplicate_names {"),
            parameters: vec![param("p")],
            generic_params: vec![],
            where_bounds: vec![],
            return_type_is_some: true,
            body_is_some: true,
        });
        // process_slice in src/lib.rs/duplicate_names
        m.insert("crate::duplicate_names::process_slice", ExpectedFunctionNode { // Renamed key
            header: plain_header(),
            variadic: None,
            name: "process_slice",
            visibility: VisibilityKind::Public,
            attributes: vec![],
            docstring: None,
            cfgs: vec![],
            text: text("pub fn process_slice(s: &[u8]) -> usize {", "\n    }").after("mod duplicate_names {"),
            parameters: vec![param("s")],
            generic_params: vec![],
            where_bounds: vec![],
            return_type_is_some: true,
            body_is_some: true,
        });
        // process_array in src/lib.rs/duplicate_names
        m.insert("crate::duplicate_names::process_array", ExpectedFunctionNode { // Renamed key
            header: plain_header(),
            variadic: None,
            name: "process_array",
            visibility: VisibilityKind::Public,
            attributes: vec![],
            docstring: None,
            cfgs: vec![],
            text: text("pub fn process_array(a: Buffer) -> u8 {", "\n    }").after("mod duplicate_names {"),
            parameters: vec![param("a")],
            generic_params: vec![],
            where_bounds: vec![],
            return_type_is_some: true,
            body_is_some: true,
        });
        m
    };

    pub static ref EXPECTED_FUNCTIONS_ARGS: HashMap<&'static str, ParanoidArgs<'static>> = {
        let mut m = HashMap::new();
        m.insert("crate::process_tuple", ParanoidArgs {
            fixture: "fixture_types",
            relative_file_path: "src/lib.rs",
            ident: "process_tuple",
            expected_cfg: None,
            expected_path: &["crate"],
            item_kind: ItemKind::Function,
        });
        m.insert("crate::process_slice", ParanoidArgs {
            fixture: "fixture_types",
            relative_file_path: "src/lib.rs",
            ident: "process_slice",
            expected_cfg: None,
            expected_path: &["crate"],
            item_kind: ItemKind::Function,
        });
        m.insert("crate::process_array", ParanoidArgs {
            fixture: "fixture_types",
            relative_file_path: "src/lib.rs",
            ident: "process_array",
            expected_cfg: None,
            expected_path: &["crate"],
            item_kind: ItemKind::Function,
        });
        m.insert("crate::process_ref", ParanoidArgs {
            fixture: "fixture_types",
            relative_file_path: "src/lib.rs",
            ident: "process_ref",
            expected_cfg: None,
            expected_path: &["crate"],
            item_kind: ItemKind::Function,
        });
        m.insert("crate::process_mut_ref", ParanoidArgs {
            fixture: "fixture_types",
            relative_file_path: "src/lib.rs",
            ident: "process_mut_ref",
            expected_cfg: None,
            expected_path: &["crate"],
            item_kind: ItemKind::Function,
        });
        m.insert("crate::apply_op", ParanoidArgs {
            fixture: "fixture_types",
            relative_file_path: "src/lib.rs",
            ident: "apply_op",
            expected_cfg: None,
            expected_path: &["crate"],
            item_kind: ItemKind::Function,
        });
        m.insert("crate::process_const_ptr", ParanoidArgs {
            fixture: "fixture_types",
            relative_file_path: "src/lib.rs",
            ident: "process_const_ptr",
            expected_cfg: None,
            expected_path: &["crate"],
            item_kind: ItemKind::Function,
        });
        m.insert("crate::process_mut_ptr", ParanoidArgs {
            fixture: "fixture_types",
            relative_file_path: "src/lib.rs",
            ident: "process_mut_ptr",
            expected_cfg: None,
            expected_path: &["crate"],
            item_kind: ItemKind::Function,
        });
        m.insert("crate::draw_object", ParanoidArgs {
            fixture: "fixture_types",
            relative_file_path: "src/lib.rs",
            ident: "draw_object",
            expected_cfg: None,
            expected_path: &["crate"],
            item_kind: ItemKind::Function,
        });
        m.insert("crate::process_impl_trait_arg", ParanoidArgs {
            fixture: "fixture_types",
            relative_file_path: "src/lib.rs",
            ident: "process_impl_trait_arg",
            expected_cfg: None,
            expected_path: &["crate"],
            item_kind: ItemKind::Function,
        });
        m.insert("crate::create_impl_trait_return", ParanoidArgs {
            fixture: "fixture_types",
            relative_file_path: "src/lib.rs",
            ident: "create_impl_trait_return",
            expected_cfg: None,
            expected_path: &["crate"],
            item_kind: ItemKind::Function,
        });
        m.insert("crate::inferred_type_example", ParanoidArgs {
            fixture: "fixture_types",
            relative_file_path: "src/lib.rs",
            ident: "inferred_type_example",
            expected_cfg: None,
            expected_path: &["crate"],
            item_kind: ItemKind::Function,
        });
        // Functions in src/func/return_types.rs
        m.insert("crate::func::return_types::consumes_point", ParanoidArgs {
            fixture: "fixture_types",
            relative_file_path: "src/func/return_types.rs",
            ident: "consumes_point", // Corresponds to DATA key
            expected_cfg: None,
            expected_path: &["crate", "func", "return_types"],
            item_kind: ItemKind::Function,
        });
        m.insert("crate::func::return_types::generic_func", ParanoidArgs {
            fixture: "fixture_types",
            relative_file_path: "src/func/return_types.rs",
            ident: "generic_func", // Corresponds to DATA key
            expected_cfg: None,
            expected_path: &["crate", "func", "return_types"],
            item_kind: ItemKind::Function,
        });
        m.insert("crate::func::return_types::math_operation_consumer", ParanoidArgs {
            fixture: "fixture_types",
            relative_file_path: "src/func/return_types.rs",
            ident: "math_operation_consumer",
            expected_cfg: None,
            expected_path: &["crate", "func", "return_types"],
            item_kind: ItemKind::Function,
        });
        m.insert("crate::func::return_types::math_operation_producer", ParanoidArgs {
            fixture: "fixture_types",
            relative_file_path: "src/func/return_types.rs",
            ident: "math_operation_producer",
            expected_cfg: None,
            expected_path: &["crate", "func", "return_types"],
            item_kind: ItemKind::Function,
        });
        // Functions in src/func/return_types.rs/restricted_duplicate
        m.insert("crate::func::return_types::restricted_duplicate::consumes_point", ParanoidArgs {
            fixture: "fixture_types",
            relative_file_path: "src/func/return_types.rs", // File is still return_types.rs
            ident: "consumes_point", // Corresponds to DATA key
            expected_cfg: None,
            expected_path: &["crate", "func", "return_types", "restricted_duplicate"],
            item_kind: ItemKind::Function,
        });
        m.insert("crate::func::return_types::restricted_duplicate::generic_func", ParanoidArgs {
            fixture: "fixture_types",
            relative_file_path: "src/func/return_types.rs", // File is still return_types.rs
            ident: "generic_func", // Corresponds to DATA key
            expected_cfg: None,
            expected_path: &["crate", "func", "return_types", "restricted_duplicate"],
            item_kind: ItemKind::Function,
        });
        // Functions in src/lib.rs/duplicate_names
        m.insert("crate::duplicate_names::process_tuple", ParanoidArgs {
            fixture: "fixture_types",
            relative_file_path: "src/lib.rs",
            ident: "process_tuple", // Corresponds to DATA key
            expected_cfg: None,
            expected_path: &["crate", "duplicate_names"],
            item_kind: ItemKind::Function,
        });
        m.insert("crate::duplicate_names::process_slice", ParanoidArgs {
            fixture: "fixture_types",
            relative_file_path: "src/lib.rs",
            ident: "process_slice", // Corresponds to DATA key
            expected_cfg: None,
            expected_path: &["crate", "duplicate_names"],
            item_kind: ItemKind::Function,
        });
        m.insert("crate::duplicate_names::process_array", ParanoidArgs {
            fixture: "fixture_types",
            relative_file_path: "src/lib.rs",
            ident: "process_array", // Corresponds to DATA key
            expected_cfg: None,
            expected_path: &["crate", "duplicate_names"],
            item_kind: ItemKind::Function,
        });
        m
    };
}
// -- new test for functions
// basic sanity check that the macro logic is working correctly.
// DO NOT REMOVE
#[test]
fn test_function_node_standard() -> Result<(), SynParserError> {
    let _ = env_logger::builder()
        .is_test(true)
        .format_timestamp(None) // Disable timestamps
        .try_init();
    // NOTE: Our current macro doesn't do a very good job of distinguishing between two identical
    // Original was Result<()> which is FixtureError
    // Collect successful graphs
    let successful_graphs = run_phases_and_collect("fixture_types");

    // Use ParanoidArgs to find the node
    let data_key = "crate::duplicate_names::process_tuple";
    let args = EXPECTED_FUNCTIONS_ARGS.get(data_key).unwrap_or_else(|| {
        panic!("ParanoidArgs not found for key: {}", data_key);
    });
    let exp_func = EXPECTED_FUNCTIONS_DATA.get(data_key).unwrap();

    // Generate the expected PrimaryNodeId using the method on ParanoidArgs
    let test_info = args.generate_pid(&successful_graphs).inspect_err(|e| {
        log::warn!(target: LOG_TEST_FUNCTION, "PID generation failed for '{}' (Error: {:?}). Running direct value checks:", args.ident, e);
        let target_graph = successful_graphs
            .iter()
            .find(|pg| pg.file_path.ends_with(args.relative_file_path))
            .unwrap_or_else(|| panic!("Target graph '{}' not found for value checks after PID generation failure for '{}'.", args.relative_file_path, args.ident));

        let _ = args.check_graph(target_graph);
    })?;

    // Find the node using the generated ID within the correct graph
    let node = test_info
        .target_data() // This is &ParsedCodeGraph
        .find_node_unique(test_info.test_pid().into()) // Uses the generated PID
        .inspect_err(|e| {
            let target_graph = test_info.target_data();
            let _ = args.check_graph(target_graph);
            log::warn!(target: LOG_TEST_FUNCTION, "Node lookup by PID '{}' failed for '{}' (Error: {:?})", test_info.test_pid(), args.ident, e);
        })?;

    assert_eq!(
        node.name(), // Use the GraphNode trait method
        args.ident,
        "Mismatch for name field. Expected: '{}', Actual: '{}'",
        args.ident,
        node.name()
    );

    let node = node.as_function().unwrap();
    assert_eq!(exp_func.mismatches(node), []);
    Ok(())
}

#[test]
fn test_function_node_all() -> Result<(), SynParserError> {
    let _ = env_logger::builder()
        .is_test(true)
        .format_timestamp(None) // Disable timestamps
        .try_init();
    // NOTE: Our current macro doesn't do a very good job of distinguishing between two identical
    // Original was Result<()> which is FixtureError
    // Collect successful graphs
    let successful_graphs = run_phases_and_collect("fixture_types");

    // Use ParanoidArgs to find the node
    for (data_key, args) in EXPECTED_FUNCTIONS_ARGS.iter() {
        if let Some(exp_func) = EXPECTED_FUNCTIONS_DATA.get(data_key) {
            // Generate the expected PrimaryNodeId using the method on ParanoidArgs
            let test_info = args.generate_pid(&successful_graphs).inspect_err(|e| {
                log::warn!(target: LOG_TEST_FUNCTION, "PID generation failed for '{}' (Error: {:?}). Running direct value checks:", args.ident, e);
                let target_graph = successful_graphs
                    .iter()
                    .find(|pg| pg.file_path.ends_with(args.relative_file_path))
                    .unwrap_or_else(|| panic!("Target graph '{}' not found for value checks after PID generation failure for '{}'.", args.relative_file_path, args.ident));

                let _ = args.check_graph(target_graph);
            })?;

            // Find the node using the generated ID within the correct graph
            let node = test_info
                .target_data() // This is &ParsedCodeGraph
                .find_node_unique(test_info.test_pid().into()) // Uses the generated PID
                .inspect_err(|e| {
                    let target_graph = test_info.target_data();
                    let _ = args.check_graph(target_graph);
                    log::warn!(target: LOG_TEST_FUNCTION, "Node lookup by PID '{}' failed for '{}' (Error: {:?})", test_info.test_pid(), args.ident, e);
            })?;

            assert_eq!(
                node.name(), // Use the GraphNode trait method
                args.ident,
                "Mismatch for name field. Expected: '{}', Actual: '{}'",
                args.ident,
                node.name()
            );

            let node = node.as_function().unwrap_or_else(|| {
                node.log_node_error();
                panic!()
            });
            assert_eq!(exp_func.mismatches(node), []);
            let module_id = test_info
                .target_data()
                .find_containing_mod_id(node.id.to_pid())
                .unwrap();
            println!("{}", print_cozo_batch_insert(&[node.to_owned()], module_id));
        }
    }
    Ok(())
}

use std::fmt::Write;

#[allow(dead_code)]
pub fn print_for_cozo(node: &FunctionNode) -> String {
    let mut output = String::new();

    // Generate function insertion
    writeln!(output, ":put function {{").unwrap();
    writeln!(output, "  id: '{:?}',", node.id.base_tid().uuid()).unwrap();
    writeln!(output, "  name: '{}',", escape_str(&node.name)).unwrap();
    writeln!(
        output,
        "  span: {:?},",
        node.span.written().map(|range| [range.start, range.end])
    )
    .unwrap();
    writeln!(output, "  visibility: '{}',", node.visibility).unwrap();
    if let Some(rt) = &node.return_type {
        writeln!(output, "  return_type: '{}',", rt).unwrap();
    }
    if !node.attributes.is_empty() {
        writeln!(
            output,
            "  attributes: [{}],",
            node.attributes
                .iter()
                .map(|a| format!("'{}'", escape_str(format!("{:?}", a).as_str())))
                .collect::<Vec<_>>()
                .join(", ")
        )
        .unwrap();
    }
    if let Some(doc) = &node.docstring {
        writeln!(output, "  docstring: '{}',", escape_str(doc)).unwrap();
    }
    if let Some(body) = &node.body {
        writeln!(output, "  body: '{}',", escape_str(body)).unwrap();
    }
    if let Some(hash) = &node.tracking_hash {
        writeln!(output, "  tracking_hash: '{:?}',", hash.0).unwrap();
    }
    if !node.cfgs.is_empty() {
        writeln!(
            output,
            "  cfgs: [{}]",
            node.cfgs
                .iter()
                .map(|c| format!("'{}'", escape_str(c)))
                .collect::<Vec<_>>()
                .join(", ")
        )
        .unwrap();
    }
    writeln!(output, "}}\n").unwrap();

    // Generate parameters
    for (i, param) in node.parameters.iter().enumerate() {
        writeln!(output, ":put function_param {{").unwrap();
        writeln!(output, "  id: '{:?}',", &param.type_id.uuid()).unwrap();
        writeln!(output, "  function_id: '{}',", node.id).unwrap();
        if let Some(name) = &param.name {
            writeln!(output, "  name: '{}',", escape_str(name)).unwrap();
        }
        writeln!(output, "  type_id: '{:?}',", param.type_id).unwrap();
        writeln!(output, "  position: {},", i).unwrap();
        writeln!(output, "  is_mutable: {}", param.is_mutable).unwrap();
        writeln!(output, "  is_self: {}", param.is_self).unwrap();
        writeln!(output, "}}\n").unwrap();
    }

    // Generate generic parameters
    for (i, gp) in node.generic_params.iter().enumerate() {
        if let GenericParamKind::Type { name, bounds, .. } = &gp.kind {
            writeln!(output, ":put generic_param {{").unwrap();
            writeln!(output, "  id: '{:?}',", gp.id.base_tid().uuid()).unwrap();
            writeln!(output, "  function_id: '{}',", node.id.base_tid().uuid()).unwrap();
            writeln!(output, "  name: '{}',", name).unwrap();
            writeln!(output, "  position: {},", i).unwrap();
            if !bounds.is_empty() {
                writeln!(
                    output,
                    "  bounds: [{}]",
                    bounds
                        .iter()
                        .map(|b| format!("'{}'", b.trait_ref))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
                .unwrap();
            }
            writeln!(output, "}}\n").unwrap();
        }
    }

    output
}

pub fn print_cozo_batch_insert(functions: &[FunctionNode], module_id: ModuleNodeId) -> String {
    let mut output = String::new();

    // Start the relation
    output.push_str(
        "?[id, name, module_id, visibility, return_type, generic_params,
attributes, docstring, span, body, tracking_hash, cfgs] <- [\n",
    );

    // Add each function
    for (i, func) in functions.iter().enumerate() {
        if i > 0 {
            output.push_str(",\n");
        }

        let generic_params = serde_json::to_string(&func.generic_params).unwrap();
        let attributes = func
            .attributes
            .iter()
            .map(|a| format!("'{}'", escape_str(format!("{:?}", a).as_str())))
            .collect::<Vec<_>>()
            .join(", ");

        write!(
            output,
            "  [\n    '{}',\n    '{}',\n    '{}',\n    '{}',\n    {},",
            func.id.to_uuid_string(),
            escape_str(&func.name),
            module_id.to_uuid_string(), // Assuming this exists
            func.visibility,
            func.return_type
                .as_ref()
                .map_or("null".into(), |rt| format!("'{}'", rt.uuid()))
        )
        .unwrap();

        write!(
            output,
            "\n    '{}',\n    [{}],\n    {},",
            generic_params,
            attributes,
            func.docstring
                .as_ref()
                .map_or("null".into(), |d| format!("'{}'", escape_str(d)))
        )
        .unwrap();

        write!(
            output,
            "\n    {:?},\n    {},\n    {},\n    []\n  ]",
            func.span.written().map(|range| [range.start, range.end]),
            func.body
                .as_ref()
                .map_or("null".into(), |b| format!("'{}'", escape_str(b))),
            func.tracking_hash
                .as_ref()
                .map_or("null".into(), |h| format!("'{}'", h.0))
        )
        .unwrap();
    }

    // Close and add put command
    output.push_str("\n];\n");
    output.push_str(
        ":put function {id, name, module_id, visibility, return_type,
generic_params, attributes, docstring, span, body, tracking_hash, cfgs}\n",
    );

    output
}

fn escape_str(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}

paranoid_test_fields_and_values!(
    func_node_process_tuple,
    "crate::process_tuple",
    EXPECTED_FUNCTIONS_ARGS,                         // args_map
    EXPECTED_FUNCTIONS_DATA,                         // expected_data_map
    syn_parser::parser::nodes::FunctionNode,         // node_type
    syn_parser::parser::nodes::ExpectedFunctionNode, // derived Expeced*Node
    as_function,                                     // downcast_method
    LOG_TEST_FUNCTION                                // log_target
);
paranoid_test_fields_and_values!(
    func_node_process_slice,
    "crate::process_slice",
    EXPECTED_FUNCTIONS_ARGS,                         // args_map
    EXPECTED_FUNCTIONS_DATA,                         // expected_data_map
    syn_parser::parser::nodes::FunctionNode,         // node_type
    syn_parser::parser::nodes::ExpectedFunctionNode, // derived Expeced*Node
    as_function,                                     // downcast_method
    LOG_TEST_FUNCTION                                // log_target
);
paranoid_test_fields_and_values!(
    func_node_process_array,
    "crate::process_array",
    EXPECTED_FUNCTIONS_ARGS,                         // args_map
    EXPECTED_FUNCTIONS_DATA,                         // expected_data_map
    syn_parser::parser::nodes::FunctionNode,         // node_type
    syn_parser::parser::nodes::ExpectedFunctionNode, // derived Expeced*Node
    as_function,                                     // downcast_method
    LOG_TEST_FUNCTION                                // log_target
);
paranoid_test_fields_and_values!(
    func_node_process_ref,
    "crate::process_ref",
    EXPECTED_FUNCTIONS_ARGS,                         // args_map
    EXPECTED_FUNCTIONS_DATA,                         // expected_data_map
    syn_parser::parser::nodes::FunctionNode,         // node_type
    syn_parser::parser::nodes::ExpectedFunctionNode, // derived Expeced*Node
    as_function,                                     // downcast_method
    LOG_TEST_FUNCTION                                // log_target
);
paranoid_test_fields_and_values!(
    func_node_process_mut_ref,
    "crate::process_mut_ref",
    EXPECTED_FUNCTIONS_ARGS,                         // args_map
    EXPECTED_FUNCTIONS_DATA,                         // expected_data_map
    syn_parser::parser::nodes::FunctionNode,         // node_type
    syn_parser::parser::nodes::ExpectedFunctionNode, // derived Expeced*Node
    as_function,                                     // downcast_method
    LOG_TEST_FUNCTION                                // log_target
);
paranoid_test_fields_and_values!(
    func_node_apply_op,
    "crate::apply_op",
    EXPECTED_FUNCTIONS_ARGS,                         // args_map
    EXPECTED_FUNCTIONS_DATA,                         // expected_data_map
    syn_parser::parser::nodes::FunctionNode,         // node_type
    syn_parser::parser::nodes::ExpectedFunctionNode, // derived Expeced*Node
    as_function,                                     // downcast_method
    LOG_TEST_FUNCTION                                // log_target
);
paranoid_test_fields_and_values!(
    func_node_process_const_ptr,
    "crate::process_const_ptr",
    EXPECTED_FUNCTIONS_ARGS,                         // args_map
    EXPECTED_FUNCTIONS_DATA,                         // expected_data_map
    syn_parser::parser::nodes::FunctionNode,         // node_type
    syn_parser::parser::nodes::ExpectedFunctionNode, // derived Expeced*Node
    as_function,                                     // downcast_method
    LOG_TEST_FUNCTION                                // log_target
);
paranoid_test_fields_and_values!(
    func_node_process_mut_ptr,
    "crate::process_mut_ptr",
    EXPECTED_FUNCTIONS_ARGS,                         // args_map
    EXPECTED_FUNCTIONS_DATA,                         // expected_data_map
    syn_parser::parser::nodes::FunctionNode,         // node_type
    syn_parser::parser::nodes::ExpectedFunctionNode, // derived Expeced*Node
    as_function,                                     // downcast_method
    LOG_TEST_FUNCTION                                // log_target
);
paranoid_test_fields_and_values!(
    func_node_draw_object,
    "crate::draw_object",
    EXPECTED_FUNCTIONS_ARGS,                         // args_map
    EXPECTED_FUNCTIONS_DATA,                         // expected_data_map
    syn_parser::parser::nodes::FunctionNode,         // node_type
    syn_parser::parser::nodes::ExpectedFunctionNode, // derived Expeced*Node
    as_function,                                     // downcast_method
    LOG_TEST_FUNCTION                                // log_target
);
paranoid_test_fields_and_values!(
    func_node_process_impl_trait_arg,
    "crate::process_impl_trait_arg",
    EXPECTED_FUNCTIONS_ARGS,                         // args_map
    EXPECTED_FUNCTIONS_DATA,                         // expected_data_map
    syn_parser::parser::nodes::FunctionNode,         // node_type
    syn_parser::parser::nodes::ExpectedFunctionNode, // derived Expeced*Node
    as_function,                                     // downcast_method
    LOG_TEST_FUNCTION                                // log_target
);
paranoid_test_fields_and_values!(
    func_node_create_impl_trait_return,
    "crate::create_impl_trait_return",
    EXPECTED_FUNCTIONS_ARGS,                         // args_map
    EXPECTED_FUNCTIONS_DATA,                         // expected_data_map
    syn_parser::parser::nodes::FunctionNode,         // node_type
    syn_parser::parser::nodes::ExpectedFunctionNode, // derived Expeced*Node
    as_function,                                     // downcast_method
    LOG_TEST_FUNCTION                                // log_target
);
paranoid_test_fields_and_values!(
    func_node_inferred_type_example,
    "crate::inferred_type_example",
    EXPECTED_FUNCTIONS_ARGS,                         // args_map
    EXPECTED_FUNCTIONS_DATA,                         // expected_data_map
    syn_parser::parser::nodes::FunctionNode,         // node_type
    syn_parser::parser::nodes::ExpectedFunctionNode, // derived Expeced*Node
    as_function,                                     // downcast_method
    LOG_TEST_FUNCTION                                // log_target
);
paranoid_test_fields_and_values!(
    func_node_consumes_point,
    "crate::func::return_types::consumes_point",
    EXPECTED_FUNCTIONS_ARGS,                         // args_map
    EXPECTED_FUNCTIONS_DATA,                         // expected_data_map
    syn_parser::parser::nodes::FunctionNode,         // node_type
    syn_parser::parser::nodes::ExpectedFunctionNode, // derived Expeced*Node
    as_function,                                     // downcast_method
    LOG_TEST_FUNCTION                                // log_target
); // Renamed key to be unique
paranoid_test_fields_and_values!(
    func_node_generic_func,
    "crate::func::return_types::generic_func",
    EXPECTED_FUNCTIONS_ARGS,                         // args_map
    EXPECTED_FUNCTIONS_DATA,                         // expected_data_map
    syn_parser::parser::nodes::FunctionNode,         // node_type
    syn_parser::parser::nodes::ExpectedFunctionNode, // derived Expeced*Node
    as_function,                                     // downcast_method
    LOG_TEST_FUNCTION                                // log_target
); // Renamed key
paranoid_test_fields_and_values!(
    func_node_math_operation_consumer,
    "crate::func::return_types::math_operation_consumer",
    EXPECTED_FUNCTIONS_ARGS,                         // args_map
    EXPECTED_FUNCTIONS_DATA,                         // expected_data_map
    syn_parser::parser::nodes::FunctionNode,         // node_type
    syn_parser::parser::nodes::ExpectedFunctionNode, // derived Expeced*Node
    as_function,                                     // downcast_method
    LOG_TEST_FUNCTION                                // log_target
);
paranoid_test_fields_and_values!(
    func_node_math_operation_producer,
    "crate::func::return_types::math_operation_producer",
    EXPECTED_FUNCTIONS_ARGS,                         // args_map
    EXPECTED_FUNCTIONS_DATA,                         // expected_data_map
    syn_parser::parser::nodes::FunctionNode,         // node_type
    syn_parser::parser::nodes::ExpectedFunctionNode, // derived Expeced*Node
    as_function,                                     // downcast_method
    LOG_TEST_FUNCTION                                // log_target
);
paranoid_test_fields_and_values!(
    func_node_consumes_point_dup,
    "crate::func::return_types::restricted_duplicate::consumes_point",
    EXPECTED_FUNCTIONS_ARGS,                         // args_map
    EXPECTED_FUNCTIONS_DATA,                         // expected_data_map
    syn_parser::parser::nodes::FunctionNode,         // node_type
    syn_parser::parser::nodes::ExpectedFunctionNode, // derived Expeced*Node
    as_function,                                     // downcast_method
    LOG_TEST_FUNCTION                                // log_target
);
paranoid_test_fields_and_values!(
    func_node_generic_func_dup,
    "crate::func::return_types::restricted_duplicate::generic_func",
    EXPECTED_FUNCTIONS_ARGS,                         // args_map
    EXPECTED_FUNCTIONS_DATA,                         // expected_data_map
    syn_parser::parser::nodes::FunctionNode,         // node_type
    syn_parser::parser::nodes::ExpectedFunctionNode, // derived Expeced*Node
    as_function,                                     // downcast_method
    LOG_TEST_FUNCTION                                // log_target
);
paranoid_test_fields_and_values!(
    func_node_process_tuple_dup,
    "crate::duplicate_names::process_tuple",
    EXPECTED_FUNCTIONS_ARGS,                         // args_map
    EXPECTED_FUNCTIONS_DATA,                         // expected_data_map
    syn_parser::parser::nodes::FunctionNode,         // node_type
    syn_parser::parser::nodes::ExpectedFunctionNode, // derived Expeced*Node
    as_function,                                     // downcast_method
    LOG_TEST_FUNCTION                                // log_target
); // Renamed key
paranoid_test_fields_and_values!(
    func_node_process_slice_dup,
    "crate::duplicate_names::process_slice",
    EXPECTED_FUNCTIONS_ARGS,                         // args_map
    EXPECTED_FUNCTIONS_DATA,                         // expected_data_map
    syn_parser::parser::nodes::FunctionNode,         // node_type
    syn_parser::parser::nodes::ExpectedFunctionNode, // derived Expeced*Node
    as_function,                                     // downcast_method
    LOG_TEST_FUNCTION                                // log_target
); // Renamed key
paranoid_test_fields_and_values!(
    func_node_process_array_dup,
    "crate::duplicate_names::process_array",
    EXPECTED_FUNCTIONS_ARGS,                         // args_map
    EXPECTED_FUNCTIONS_DATA,                         // expected_data_map
    syn_parser::parser::nodes::FunctionNode,         // node_type
    syn_parser::parser::nodes::ExpectedFunctionNode, // derived Expeced*Node
    as_function,                                     // downcast_method
    LOG_TEST_FUNCTION                                // log_target
); // Renamed key
// --- Test Cases ---

#[test]
#[cfg(not(feature = "type_bearing_ids"))]
fn test_function_node_consumes_point_in_restricted_duplicate() {
    let fixture_name = "fixture_types";
    let results: Vec<_> = run_phase1_phase2(fixture_name)
        .into_iter()
        .map(|res| res.expect("Parsing failed"))
        .collect();

    let func_name = "consumes_point";
    let module_path = vec![
        "crate".to_string(),
        "func".to_string(),
        "return_types".to_string(),
    ];
    let relative_file_path = "src/func/return_types.rs";
    // Module path *within return_types.rs* for the nested module

    let func_node = find_function_node_paranoid(
        &results,
        fixture_name,
        relative_file_path,
        &module_path,
        func_name,
    );

    // Assertions (should be identical to consumes_point_in_func_mod)
    let graph = &results
        .iter()
        .find(|data| data.file_path.ends_with(relative_file_path))
        .unwrap()
        .graph;
    assert!(matches!(func_node.id(), NodeId::Synthetic(_)));
    assert!(
        func_node.tracking_hash.is_some(),
        "Tracking hash should be present"
    );
    assert_eq!(func_node.name(), func_name);
    // pub(crate) is parsed as Restricted(["crate"]) currently
    assert_eq!(
        func_node.visibility(),
        VisibilityKind::Restricted(vec!["crate".to_string()])
    );

    // Parameters (point: Point)
    assert_eq!(func_node.parameters.len(), 1);
    let param = &func_node.parameters[0];
    assert_eq!(param.name.as_deref(), Some("point"));
    let param_type_node = find_type_node(graph, param.type_id);
    // Should resolve to the top-level Point alias (defined outside this module)
    assert!(matches!(&param_type_node.kind, TypeKind::Named { path, .. } if path == &["Point"]));

    // Return Type (bool)
    assert!(func_node.return_type.is_some());
    let return_type_id = func_node.return_type.unwrap();
    let return_type_node = find_type_node(graph, return_type_id);
    assert!(matches!(&return_type_node.kind, TypeKind::Named { path, .. } if path == &["bool"]));
}

#[test]
#[cfg(not(feature = "type_bearing_ids"))]
fn test_function_node_generic_func_in_restricted_duplicate() {
    let fixture_name = "fixture_types";
    let results: Vec<_> = run_phase1_phase2(fixture_name)
        .into_iter()
        .map(|res| res.expect("Parsing failed"))
        .collect();

    let func_name = "generic_func";
    let relative_file_path = "src/func/return_types.rs";

    let module_path = vec![
        "crate".to_string(),
        "func".to_string(),
        "return_types".to_string(),
        "restricted_duplicate".to_string(),
    ];

    let func_node = find_function_node_paranoid(
        &results,
        fixture_name,
        relative_file_path,
        &module_path,
        func_name,
    );

    // Assertions (should be identical to generic_func_in_func_mod)
    let graph = &results
        .iter()
        .find(|data| data.file_path.ends_with(relative_file_path))
        .unwrap()
        .graph;
    assert!(matches!(func_node.id(), NodeId::Synthetic(_)));
    assert!(
        func_node.tracking_hash.is_some(),
        "Tracking hash should be present"
    );
    assert_eq!(func_node.name(), func_name);
    assert_eq!(
        func_node.visibility(),
        VisibilityKind::Restricted(vec!["crate".to_string()]) // pub(crate)
    );
    assert!(func_node.attributes.is_empty());
    assert!(func_node.docstring.is_none());

    // Generics <T: Display + Clone, S: Send + Sync>
    assert_eq!(func_node.generic_params.len(), 2);
    // TODO: Add detailed checks for GenericParamNode kinds and bounds once implemented/needed

    // Parameters (first: T, unused_param: S)
    assert_eq!(func_node.parameters.len(), 2);
    let param_t = &func_node.parameters[0];
    let param_s = &func_node.parameters[1];

    assert_eq!(param_t.name.as_deref(), Some("first"));
    assert_eq!(param_s.name.as_deref(), Some("unused_param"));

    let type_t = find_type_node(graph, param_t.type_id);
    let type_s = find_type_node(graph, param_s.type_id);

    // Check parameter types refer to the generic names
    assert!(matches!(&type_t.kind, TypeKind::Named { path, .. } if path == &["T"]));
    assert!(matches!(&type_s.kind, TypeKind::Named { path, .. } if path == &["S"]));

    // Return Type (T)
    assert!(func_node.return_type.is_some());
    let return_type_id = func_node.return_type.unwrap();
    // Should be the same TypeId as the 'T' parameter
    assert_eq!(return_type_id, param_t.type_id);
    let return_type_node = find_type_node(graph, return_type_id);
    assert!(matches!(&return_type_node.kind, TypeKind::Named { path, .. } if path == &["T"]));
}
