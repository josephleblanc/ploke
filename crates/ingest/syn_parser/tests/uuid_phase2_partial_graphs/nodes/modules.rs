//! Tests for `ModuleNode` parsing and field extraction.
//!
//! ## Test Coverage Analysis
//!
//! *   **Fixture:** `tests/fixture_crates/file_dir_detection/`
//! *   **Tests:** `crates/ingest/syn_parser/tests/uuid_phase2_partial_graphs/nodes/modules.rs` (using `paranoid_test_fields_and_values!`)
//!
//! ### 1. Coverage of Fixture Items:
//!
//! The rows in `crates/test-tables/src/tables/modules.rs` cover 19 distinct module declarations or definitions from the `file_dir_detection` fixture. This includes:
//! *   Crate root module (`main.rs`).
//! *   Top-level file-based modules (e.g., `top_pub_mod.rs`, `top_priv_mod.rs`).
//! *   Inline modules (e.g., `inline_pub_mod`, `inline_priv_mod` in `main.rs`).
//! *   Modules declared with `#[path]` attributes (e.g., `logical_name` pointing to `custom_path/real_file.rs`).
//! *   Nested modules, both file-based (e.g., `example_mod/mod.rs`, `example_mod/example_submod/mod.rs`) and inline.
//! *   Deeply nested modules (e.g., `deeply_nested_mod` and `deeply_nested_file`).
//! *   Modules within subdirectories.
//!
//! **Conclusion for Fixture Coverage:** Good. A diverse range of module structures (declarations, file-based definitions, inline definitions, path attributes, nesting) from the fixture are covered by the `paranoid_test_fields_and_values!` tests.
//!
//! ### 2. Coverage of `ModuleNode` Property Variations:
//!
//! Based on the 19 items covered by `paranoid_test_fields_and_values!`:
//!
//! *   `id: ModuleNodeId`: Implicitly covered by ID generation and lookup.
//! *   `name: String`: Excellent coverage (e.g., "crate", "top_pub_mod", "inline_pub_mod", "real_file" from file stem, "logical_name").
//! *   `path: Vec<String>`: Excellent coverage (crate root `["crate"]`, simple `["crate", "foo"]`, nested `["crate", "foo", "bar"]`, path-attribute influenced paths like `["crate", "custom_path", "real_file"]`).
//! *   `visibility: VisibilityKind`: Good coverage (`Public`, `Inherited`, `Crate`). `VisibilityKind::Restricted` (e.g., `pub(in path)`) is not explicitly tested.
//! *   `attributes: Vec<Attribute>`: Good coverage (no attributes, `#[path = "..."]`, `#[cfg(...)]` which is then moved to `cfgs` field).
//! *   `docstring: Option<String>`: Good coverage (`Some` for `inline_pub_mod`, `None` for most declarations and file-based module definitions). File-level docstrings (`//!`) are checked via `file_docs_is_some`.
//! *   `imports: Vec<ImportNode>`: Covered by `ExpectedModuleNode.imports_count`. Good coverage (modules with 0, 1, or 2 imports are tested).
//! *   `exports: Vec<ImportNodeId>`: Covered by `ExpectedModuleNode.exports_count`. Currently always 0 as Phase 2 does not populate `exports`. This is a known limitation.
//! *   `span: (usize, usize)`: Not directly asserted by value.
//! *   `tracking_hash: Option<TrackingHash>`: Covered by `ExpectedModuleNode.tracking_hash_is_some`. Excellent coverage (checked for `Some` on declarations/inline modules, and `None` for file-based root module definitions as per current implementation).
//! *   `module_def: ModuleKind`:
//!     *   `mod_disc: ModDisc`: Excellent coverage (all three variants `FileBased`, `Inline`, `Declaration` are tested).
//!     *   `expected_file_path_suffix: Option<&'static str>`: Excellent coverage (checked for `FileBased` modules, `None` for others).
//!     *   `items_count: usize`: Good coverage (various counts, including 0 for declarations, and counts for items within file-based and inline modules).
//!     *   `file_attrs_count: usize`: Good coverage (tested for `main.rs` which has `#![allow(unused)]`).
//!     *   `file_docs_is_some: bool`: Good coverage (tested for `main.rs` which has `//! ...`).
//! *   `cfgs: Vec<String>`: Fair coverage (tested `#[cfg(test)]` on `inline_pub_mod`). More complex `cfg` attributes or combinations are not explicitly tested.
//!
//! **Conclusion for Property Variation Coverage:** Most `ModuleNode` fields have good to excellent coverage.
//! *   **Areas for potential expansion:**
//!     *   `VisibilityKind::Restricted`.
//!     *   More complex `#[cfg(...)]` attributes.
//!     *   Testing `exports_count` once Phase 3 populates `ModuleNode.exports`.
//!
//! ### 3. Differences in Testing `ModuleNode` vs. Other Nodes:
//!
//! Testing `ModuleNode`s has several unique aspects:
//!
//! *   **`ModuleKind` Variants:** The core distinction is between `FileBased`, `Inline`, and `Declaration` modules. `ExpectedModuleNode` uses `mod_disc` and associated fields (`expected_file_path_suffix`, `items_count`, `file_attrs_count`, `file_docs_is_some`) to verify these.
//! *   **Declarations vs. Definitions:** The parser creates distinct `ModuleNode`s for a module declaration (`mod foo;`) and its definition (e.g., `foo.rs` or `mod foo {}`). Tests verify properties specific to each, like `tracking_hash` presence or `imports_count` (declarations should have 0).
//! *   **`#[path]` Attribute:** The `logical_name` test case specifically covers a `mod logical_name;` declaration with a `#[path = "custom_path/real_file.rs"]` attribute. The test for the `Declaration` node checks for this attribute, while the test for the `FileBased` definition node (`real_file`) verifies its file-derived path and name.
//! *   **File-Level vs. Item-Level Metadata:** For `FileBased` modules, `ModuleNode.module_def.FileBased.file_attrs` and `file_docs` capture `#![...]` and `//!` from the module's file. These are distinct from attributes/docs on the `mod item;` itself (which are on `ModuleNode.attributes` and `ModuleNode.docstring`). `ExpectedModuleNode` checks these via `file_attrs_count` and `file_docs_is_some`.
//! *   **`items` Field:** `ExpectedModuleNode.items_count` verifies the number of `PrimaryNodeId`s directly contained within a module's definition. The `paranoid_test_fields_and_values!` macro also asserts the `SyntacticRelation::Contains` between the parent module and the tested node.
//! *   **`imports` and `exports`:** `imports_count` checks the number of `ImportNode`s parsed directly within the module. `exports_count` is for re-exported `ImportNodeId`s, which are not populated in Phase 2.
//!
//! ### 4. Lost Coverage from Old Tests:
//!
//! The refactoring to `paranoid_test_fields_and_values!` replaces older, more manual tests. Potential areas of lost coverage include:
//!
//! *   **Explicit Span Checks:** Older tests might have explicitly checked `ModuleNode.span`, `ModuleKind::Declaration.declaration_span`, or `ModuleKind::Inline.span` for non-zero values or specific ranges. The new macro framework does not assert specific span values.
//! *   **Explicit ID Regeneration Assertions:** While the new macro framework uses ID generation for lookup, it doesn't explicitly assert the regeneration logic for module IDs in the same direct way some older tests might have.
//! *   **Specific Relation Checks (Phase 3 concepts):**
//!     *   `RelationKind::ModuleDeclarationResolvesToDefinition`: Older tests (potentially targeting Phase 3 logic) would have checked the link between a `ModuleNode` of kind `Declaration` and its corresponding `FileBased` or `Inline` definition node. This relation is established in Phase 3 and not covered by the current Phase 2 `paranoid_test_fields_and_values!` tests for `ModuleNode`.
//! *   **`ModuleKind::Declaration.resolved_definition` Field:** This `Option<ModuleNodeId>` field is populated during Phase 3 to link a declaration to its definition. Phase 2 tests would only see this as `None`. The `ExpectedModuleNode` does not currently have a field to check this.
//! *   **Detailed `items` List Verification:** Old tests might have asserted the exact set and order of `PrimaryNodeId`s within a `ModuleNode.items` list. The new `ExpectedModuleNode.items_count` only checks the length. However, individual tests for other node types (e.g., `FunctionNode`) do verify their `Contains` relation from their parent module, providing indirect coverage.
//!
//! ### 5. Suggestions for Future Inclusions:
//!
//! *   Add fixture modules using `pub(in path) some_module;` to test `VisibilityKind::Restricted`.
//! *   Expand `cfgs` coverage with more complex `#[cfg(...)]` attributes on modules (e.g., `#[cfg(all(unix, target_pointer_width = "64"))]`).
//! *   Once Phase 3 logic is integrated into testing:
//!     *   Add tests to verify that `ModuleNode.exports` (and `ExpectedModuleNode.exports_count`) are correctly populated for modules containing `pub use` statements.
//!     *   Add tests to verify that `ModuleKind::Declaration.resolved_definition` is correctly populated.
//!     *   Add tests to verify the presence of `RelationKind::ModuleDeclarationResolvesToDefinition`.
//! *   If precise span checking for module declarations or inline blocks becomes critical, consider adding specific assertions for `declaration_span` or `inline_span`, possibly through an extension to `ExpectedModuleNode` or separate, targeted tests.
//! *   Add tests for modules containing `extern crate` items, ensuring they are correctly included in `items_count` and that the corresponding `ImportNode` is created.
//! *   Add tests for modules that are part of a `#[cfg_attr(..., path = "...")]` scenario.
use ploke_test_tables::tables::MODULES;
use ploke_test_tables::{paranoid_test_fields_and_values, parsed_fixture};
use syn_parser::parser::graph::GraphAccess;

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
