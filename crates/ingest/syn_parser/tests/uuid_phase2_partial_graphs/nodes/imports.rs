//! Tests for `ImportNode`. The rows are in `crates/test-tables/src/tables/imports.rs`.
//!
//! They cover every name that a `use` or an `extern crate` brings in, in `fixture_nodes` and `fixture_types`, and the
//! rare forms in `fixture_rare_items/src/imports.rs`: `self as name`, `name as _`, and `extern crate self`.
//!
//! Every value is compared. `a_change_of_any_value_of_an_import_is_reported` in `changes.rs` proves it. The copy of the
//! node in its module is compared in `modules.rs`.
//!
//! Not in the node, and so not in the table: doc comments and attributes other than `cfg`.
//!
//! To run tests with debug logging:
//!     RUST_LOG=log_test_node,log_test_import,test_id_regen=debug cargo test -p syn_parser -- --test-threads=1

#![cfg(test)]
#![allow(unused_imports, non_snake_case)]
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
