//! Tests for `ImportNode` parsing and field extraction.
//!
//! ## Test Coverage Analysis
//!
//! *   **Fixture:** `tests/fixture_crates/fixture_nodes/src/imports.rs`
//! *   **Tests:** `crates/ingest/syn_parser/tests/uuid_phase2_partial_graphs/nodes/imports.rs` (using `paranoid_test_fields_and_values!`)
//!
//! ### 1. Coverage of Fixture Items:
//!
//! The rows in `crates/test-tables/src/tables/imports.rs` cover every import item identified in the fixture (`use` statements, `pub use`, and `extern crate` declarations), including those at the crate root and within the nested `sub_imports` module. This includes:
//! *   Simple path imports (`std::collections::HashMap`, `std::fmt`, `crate::structs::TupleStruct`).
//! *   Renamed imports (`as IoResult`, `as MySimpleStruct`, `as MyGenTrait`, `as SerdeAlias`).
//! *   Grouped imports (`use crate::{...}`, `use std::{...}`).
//! *   Glob import (`std::env::*;`).
//! *   Relative path imports (`self::`, `super::`, `crate::`, `super::super::`).
//! *   Absolute path import (`::std::time::Duration`).
//! *   `extern crate` (simple and renamed).
//! *   Enum variants (`use crate::enums::SampleEnum1::Variant1 as EnumVariant1`).
//! *   Constants/statics (`TOP_LEVEL_BOOL`, `TOP_LEVEL_COUNTER`), unions (`IntOrFloat`), and macros (`documented_macro`).
//! *   Module aliasing via `pub use crate::traits as TraitsMod;`.
//! *   Imports within nested modules.
//!
//! **Conclusion for Fixture Coverage:** Excellent. All import statements from the fixture are covered by the `paranoid_test_fields_and_values!` tests, including the new unit-struct, enum-variant, const/static, union, macro, and module-alias cases.
//!
//! ### 2. Coverage of `ImportNode` Property Variations:
//!
//! Based on the currently covered items:
//!
//! *   `id: ImportNodeId`: Implicitly covered by ID generation and lookup.
//! *   `span: (usize, usize)`: Not directly asserted by value in the new tests (previously checked for non-zero in Tier 2).
//! *   `source_path: Vec<String>`: Excellent coverage (various lengths, `std`, `crate`, `self`, `super`, `::` prefix via empty string).
//! *   `kind: ImportKind`: Excellent coverage (`UseStatement(VisibilityKind::Inherited)` and `ExternCrate`). The fixture now also includes `UseStatement(VisibilityKind::Public)` via the module alias.
//! *   `visible_name: String`: Excellent coverage (simple names, renamed names, `*` for glob).
//! *   `original_name: Option<String>`: Excellent coverage (`None` for direct imports, `Some` for renamed imports).
//! *   `is_glob: bool`: Excellent coverage (both `true` and `false`).
//! *   `is_self_import: bool`: Excellent coverage (both `true` for `std::fs::{self, File}` -> `fs` and `false` for others).
//! *   `cfgs: Vec<String>`: Poor coverage (only items without `cfg` attributes are tested).
//!
//! **Conclusion for Property Variation Coverage:** Most fields have excellent coverage.
//! *   **Areas for potential expansion:**
//!     *   `cfgs`: Add fixture imports with `#[cfg(...)]` attributes.
//!     *   `kind`: Add fixture imports with additional restricted visibility (e.g., `pub(crate) use`, `pub(in path)`) to exercise more `UseStatement` variants.
//!
//! ### 3. Differences in Testing `ImportNode` vs. Other Nodes:
//!
//! Testing `ImportNode` focuses on correctly capturing the structure of `use` and `extern crate` statements:
//!
//! *   **Path Complexity:** `source_path` can involve various path prefixes (`std`, `crate`, `self`, `super`, `::`). Tests verify these are parsed correctly.
//! *   **Renaming:** The interplay between `visible_name` and `original_name` for `as` clauses is specifically tested.
//! *   **Special Cases:** Glob imports (`*`) and self imports (`some::path::{self}`) require specific handling for `visible_name`, `is_glob`, and `is_self_import`, which are covered.
//! *   **`kind` Field:** Distinguishing between `UseStatement` and `ExternCrate` is crucial and tested.
//! *   **No Value/Type:** Unlike `ConstNode` or `FunctionNode`, `ImportNode` doesn't have an associated `value` or complex `type_id` to check beyond its basic structure.
//!
//! ### 4. Lost Coverage from Old Tests:
//!
//! The refactoring replaces the previous tiered tests. The main coverage potentially lost is:
//!
//! *   **Explicit Span Checks:** The old Tier 2 tests explicitly checked that spans were non-zero. The new macro framework doesn't assert specific span values.
//! *   **Explicit ID Regeneration Assertions:** Old Tier 2 tests sometimes included explicit calls to `NodeId::generate_synthetic` and asserted equality. While the new macro *uses* ID generation for lookup, it doesn't explicitly assert the regeneration logic itself in the same way.
//! *   **`ModuleImports` Relation:** The old Tier 4 tests explicitly checked for the `RelationKind::ModuleImports` relation between the containing module and the import node. The new macro only checks for `RelationKind::Contains`. While `ModuleImports` might be redundant if `Contains` is present for all imports, this specific relation check is no longer performed by the macro-generated tests.
//!
//! ### 5. Suggestions for Future Inclusions:
//!
//! *   Add fixture items and corresponding tests for `use` statements with `pub`, `pub(crate)`, and `pub(in path)` visibility.
//! *   Add fixture items and corresponding tests for `use` or `extern crate` statements with `#[cfg(...)]` attributes.

#![cfg(test)]
#![allow(unused_imports, non_snake_case)]
//!
//! To run tests with debug logging:
//!     RUST_LOG=log_test_node,log_test_import,test_id_regen=debug cargo test -p syn_parser -- --test-threads=1
//!
//! e.g. for all nodes in this module:
//!     RUST_LOG=log_test_node,log_test_import,test_id_regen=debug cargo test -p syn_parser imports -- --test-threads=1
//! e.g. for only the target "crate::imports::TupleStruct"
//!     RUST_LOG=log_test_node,log_test_import,test_id_regen=debug cargo test -p syn_parser imports::node_TupleStruct -- --test-threads=1
use ploke_test_tables::paranoid_test_fields_and_values;
use ploke_test_tables::tables::IMPORTS;
use std::collections::HashMap;

use crate::common::{ParanoidArgs, paranoid::*}; // Use re-exports from paranoid mod
use ploke_common::fixtures_crates_dir;
use ploke_core::{ItemKind, NodeId};
use syn_parser::parser::nodes::ImportKind;
use syn_parser::parser::types::VisibilityKind;
// Import ImportKind
use syn_parser::parser::{
    graph::CodeGraph,
    nodes::{GraphNode, ImportNode}, // Import ImportNode
};

// macro-related
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::nodes::PrimaryNodeIdTrait;
use syn_parser::parser::nodes::{Attribute, ExpectedImportNode};

paranoid_test_fields_and_values!(node_tuple_struct, "crate::imports::TupleStruct", IMPORTS);

paranoid_test_fields_and_values!(node_TupleStruct, "crate::imports::TupleStruct", IMPORTS);

paranoid_test_fields_and_values!(node_HashMap, "crate::imports::HashMap", IMPORTS);

paranoid_test_fields_and_values!(node_fmt, "crate::imports::fmt", IMPORTS);

paranoid_test_fields_and_values!(node_Arc, "crate::imports::Arc", IMPORTS);

paranoid_test_fields_and_values!(
    node_MySimpleStruct,
    "crate::imports::MySimpleStruct",
    IMPORTS
);

paranoid_test_fields_and_values!(node_IoResult, "crate::imports::IoResult", IMPORTS);

paranoid_test_fields_and_values!(node_EnumWithData, "crate::imports::EnumWithData", IMPORTS);

paranoid_test_fields_and_values!(node_SampleEnum1, "crate::imports::SampleEnum1", IMPORTS);

paranoid_test_fields_and_values!(node_MyGenTrait, "crate::imports::MyGenTrait", IMPORTS);

paranoid_test_fields_and_values!(node_SimpleTrait, "crate::imports::SimpleTrait", IMPORTS);

paranoid_test_fields_and_values!(
    node_CrateVisibleStruct,
    "crate::imports::CrateVisibleStruct",
    IMPORTS
);

paranoid_test_fields_and_values!(
    node_RestrictedTraitAlias,
    "crate::imports::sub_imports::restricted_scope::RestrictedTraitAlias",
    IMPORTS
);

paranoid_test_fields_and_values!(
    node_CfgStructAlias,
    "crate::imports::CfgStructAlias",
    IMPORTS
);

paranoid_test_fields_and_values!(node_CfgTraitAlias, "crate::imports::CfgTraitAlias", IMPORTS);

paranoid_test_fields_and_values!(node_UnitStruct, "crate::imports::UnitStruct", IMPORTS);

paranoid_test_fields_and_values!(node_EnumVariant1, "crate::imports::EnumVariant1", IMPORTS);

paranoid_test_fields_and_values!(
    node_TOP_LEVEL_BOOL,
    "crate::imports::TOP_LEVEL_BOOL",
    IMPORTS
);

paranoid_test_fields_and_values!(
    node_TOP_LEVEL_COUNTER,
    "crate::imports::TOP_LEVEL_COUNTER",
    IMPORTS
);

paranoid_test_fields_and_values!(node_IntOrFloat, "crate::imports::IntOrFloat", IMPORTS);

paranoid_test_fields_and_values!(
    node_documented_macro,
    "crate::imports::documented_macro",
    IMPORTS
);

paranoid_test_fields_and_values!(node_TraitsMod, "crate::imports::TraitsMod", IMPORTS);

paranoid_test_fields_and_values!(node_fs, "crate::imports::fs", IMPORTS);

paranoid_test_fields_and_values!(node_File, "crate::imports::File", IMPORTS);

paranoid_test_fields_and_values!(node_Path, "crate::imports::Path", IMPORTS);

paranoid_test_fields_and_values!(node_PathBuf, "crate::imports::PathBuf", IMPORTS);

paranoid_test_fields_and_values!(node_traits_glob, "crate::imports::traits_glob", IMPORTS);

paranoid_test_fields_and_values!(node_env_glob, "crate::imports::env_glob", IMPORTS);

paranoid_test_fields_and_values!(node_SubItem, "crate::imports::SubItem", IMPORTS);

paranoid_test_fields_and_values!(
    node_AttributedStruct,
    "crate::imports::AttributedStruct",
    IMPORTS
);

paranoid_test_fields_and_values!(node_SimpleId, "crate::imports::SimpleId", IMPORTS);

paranoid_test_fields_and_values!(node_Duration, "crate::imports::Duration", IMPORTS);

paranoid_test_fields_and_values!(node_serde_extern, "crate::imports::serde_extern", IMPORTS);

paranoid_test_fields_and_values!(node_SerdeAlias, "crate::imports::SerdeAlias", IMPORTS);

paranoid_test_fields_and_values!(
    node_trait_chain_public_alias,
    "crate::imports::trait_chain::ChainPublicTraitAlias",
    IMPORTS
);

paranoid_test_fields_and_values!(
    node_trait_chain_stage_alias,
    "crate::imports::trait_chain_stage::StageOneTraitAlias",
    IMPORTS
);

// --- Module Path: ["crate", "sub_imports"] ---
paranoid_test_fields_and_values!(node_sub_fmt, "crate::imports::sub_imports::fmt", IMPORTS);

paranoid_test_fields_and_values!(
    node_sub_DocumentedEnum,
    "crate::imports::sub_imports::DocumentedEnum",
    IMPORTS
);

paranoid_test_fields_and_values!(node_sub_Arc, "crate::imports::sub_imports::Arc", IMPORTS);

paranoid_test_fields_and_values!(
    node_sub_NestedItem,
    "crate::imports::sub_imports::NestedItem",
    IMPORTS
);

paranoid_test_fields_and_values!(
    node_sub_TupleStruct,
    "crate::imports::sub_imports::TupleStruct",
    IMPORTS
);
