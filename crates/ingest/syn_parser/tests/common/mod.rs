#![cfg(test)]
use ploke_core::ItemKind;
#[cfg(not(feature = "typed_type_graph"))]
use ploke_core::{TypeId, TypeKind};
use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;
use syn_parser::error::SynParserError; // Import directly from ploke_core
use syn_parser::parser::graph::{CodeGraph, GraphAccess}; // Added GraphNode
#[cfg(not(feature = "typed_type_graph"))]
use syn_parser::parser::types::TypeNode;
use syn_parser::parser::types::{GenericParamKind, GenericParamNode};
use syn_parser::parser::{ExtractSpan, ParsedCodeGraph, nodes::*};
use syn_parser::{
    ParseWorkspaceConfig, TargetSelector, parse_workspace, parse_workspace_with_config,
};
use thiserror::Error; // Ensure thiserror is imported

pub mod debug_printers;
pub mod macro_rule_tests;
pub mod paranoid;
pub mod relation_paranoid;
pub mod table_checks;
#[cfg(feature = "typed_type_graph")]
pub mod type_relation_resolution;
#[cfg(not(feature = "typed_type_graph"))]
pub mod type_use_resolution;
pub use ploke_test_tables::{
    AssocOwner, AssocParanoidArgs, ParanoidArgs, TestInfo, parsed_fixture,
};
pub mod resolution; // Add resolution module // Add new module for macros

pub fn try_run_phases_and_collect(
    fixture_name: &str,
) -> Result<Vec<ParsedCodeGraph>, ploke_error::Error> {
    let crate_path = fixtures_crates_dir().join(fixture_name);
    let discovery_output = run_discovery_phase(None, &[crate_path])?;

    let results_with_errors: Vec<Result<ParsedCodeGraph, SynParserError>> =
        analyze_files_parallel(&discovery_output, 0); // num_workers ignored by rayon bridge

    // Collect successful results, panicking if any file failed to parse in Phase 2
    let mut results = Vec::new();
    for result in results_with_errors {
        results.push(result?);
    }
    Ok(results)
}

/// Helper to find a TypeNode by its ID. Panics if not found.
#[cfg(not(feature = "typed_type_graph"))]
pub fn find_type_node(graph: &CodeGraph, type_id: TypeId) -> &TypeNode {
    graph
        .type_graph
        .iter()
        .find(|tn| tn.id == type_id)
        .unwrap_or_else(|| panic!("TypeNode not found for TypeId: {}", type_id))
}

use {syn_parser::discovery::run_discovery_phase, syn_parser::parser::analyze_files_parallel};

use ploke_common::fixtures_crates_dir;
pub use resolution::{build_tree_for_tests, fixture_tree, type_report};

pub fn run_phase1_phase2(fixture_name: &str) -> Vec<Result<ParsedCodeGraph, SynParserError>> {
    let crate_path = fixtures_crates_dir().join(fixture_name);
    let discovery_output = run_discovery_phase(None, &[crate_path]) // Adjust project_root if needed
        .expect("Phase 1 Discovery failed");
    analyze_files_parallel(&discovery_output, 0) // num_workers often ignored by rayon bridge
}

pub fn print_typedef_names(code_graph: &CodeGraph) -> Vec<&str> {
    code_graph
        .defined_types
        .iter()
        .map(|t| match t {
            TypeDefNode::Struct(struct_node) => &struct_node.name,
            TypeDefNode::Enum(enum_node) => &enum_node.name,
            TypeDefNode::TypeAlias(type_alias_node) => &type_alias_node.name,
            TypeDefNode::Union(union_node) => union_node.name.as_str(),
        })
        .collect::<Vec<&str>>()
}

pub const FIXTURES_DIR: &str = "tests/fixtures";

/// Output for [`parse_workspace_both`].
pub struct WorkspaceParsePair {
    pub default: syn_parser::ParsedWorkspace,
    pub configured: syn_parser::ParsedWorkspace,
}

/// Test helper that runs **both** workspace parsing entrypoints:
/// - [`syn_parser::parse_workspace`]
/// - [`syn_parser::parse_workspace_with_config`]
///
/// This is useful for ensuring changes keep the default path and the configurable path consistent.
pub fn parse_workspace_both(
    workspace_root: &Path,
    selected_crates: Option<&[&Path]>,
    target_selector: Option<&TargetSelector>,
) -> Result<WorkspaceParsePair, SynParserError> {
    let default = parse_workspace(workspace_root, selected_crates)?;
    let configured = parse_workspace_with_config(
        workspace_root,
        &ParseWorkspaceConfig {
            selected_crates,
            target_selector,
        },
    )?;

    Ok(WorkspaceParsePair {
        default,
        configured,
    })
}

#[derive(Error, Debug)]
pub enum TestError {
    #[error(transparent)]
    FixtureError(#[from] FixtureError),
    #[error(transparent)]
    SmokeTestError(#[from] SmokeTestError),
}

#[derive(Error, Debug)]
pub enum FixtureError {
    #[error("IO error reading fixture: {0}")]
    Io(#[from] std::io::Error),
    #[error("Parse error in fixture: {0}")]
    Parse(#[from] syn::Error),
    #[error("Fixture not found: {0}")]
    NotFound(String),
    #[error("Invalid UTF-8 in fixture: {0}")]
    Utf8(#[from] std::string::FromUtf8Error),
    #[error("Test assertion failed: {0}")]
    Assertion(String),
}

/// Errors specific to the setup or execution of test helper functions.
#[derive(Error, Debug, Clone, PartialEq)]
pub enum TestHelperError {
    #[error("Invalid argument provided to test helper: {0}")]
    InvalidArgument(String),

    #[error(
        "Could not find ParsedCodeGraph for fixture '{fixture_name}' file '{relative_file_path}'"
    )]
    FixtureGraphNotFound {
        fixture_name: String,
        relative_file_path: String,
    },

    #[error("Expected path was empty")]
    EmptyExpectedPath,

    #[error("Unsupported ItemKind for helper: {0:?}")]
    UnsupportedItemKind(ItemKind),
    // Add other helper-specific errors as needed
}

/// A small group of errors that are indicative of some basic properties of the nodes or the
/// fixture being broken. Should only be used rarely and with care.
#[derive(Error, Debug)]
pub enum SmokeTestError {
    /// A basic test for the name of a given node, where the name is the visible name. This is a
    /// smoke test and it should not be taken as a thought indication of uniqueness.
    #[error("Fixture not found: {0}")]
    NotFoundByName(String),
}

/// Helper to assert a condition with a descriptive error
pub fn assert_fixture<T>(condition: bool, message: &str, ok_value: T) -> Result<T, FixtureError> {
    if condition {
        Ok(ok_value)
    } else {
        Err(FixtureError::Assertion(message.to_string()))
    }
}

/// Finds the NodeId of an ImportNode representing a re-export based on its visible name
/// within a specific module.
pub fn find_reexport_import_node_by_name(
    graph: &ParsedCodeGraph,
    module_path: &[String],
    visible_name: &str,
) -> Result<ImportNodeId, SynParserError> {
    // Find the module where the re-export is defined
    let module_node = graph.find_module_by_path_checked(module_path)?;

    // Search through all use statements in the graph
    graph
        .use_statements()
        .iter()
        .find(|imp| {
            // Check if the import has the correct visible name
            imp.visible_name == visible_name &&
            // Check if this import is contained within the target module
            graph.module_contains_node(module_node.id, imp.id.to_pid()) &&
            // Ensure it's actually a re-export (pub use, pub(crate) use, etc.)
            imp.is_any_reexport()
        })
        .map(|imp| imp.id) // Get the NodeId if found
        .ok_or_else(|| {
            SynParserError::ItemPathNotFound(module_path.to_vec()) // Placeholder error
        })
}

/// Find a struct by name in the code graph
pub fn find_struct_by_name<'a>(graph: &'a CodeGraph, name: &str) -> Option<&'a StructNode> {
    graph.defined_types.iter().find_map(|def| {
        if let TypeDefNode::Struct(s) = def {
            if s.name == name {
                return Some(s);
            }
        }
        None
    })
}

/// Find an enum by name in the code graph
pub fn find_enum_by_name<'a>(graph: &'a CodeGraph, name: &str) -> Option<&'a EnumNode> {
    graph.defined_types.iter().find_map(|def| {
        if let TypeDefNode::Enum(e) = def {
            if e.name == name {
                return Some(e);
            }
        }
        None
    })
}

/// Find a trait by name in the code graph
pub fn find_trait_by_name<'a>(graph: &'a CodeGraph, name: &str) -> Option<&'a TraitNode> {
    graph.traits.iter().find(|t| t.name == name)
}

/// Find a function by name in the code graph
pub fn find_function_by_name<'a>(graph: &'a CodeGraph, name: &str) -> Option<&'a FunctionNode> {
    if let Some(func) = graph.functions.iter().find(|f| f.name == name) {
        return Some(func);
    }

    if let Some(use_stmt) = graph
        .use_statements
        .iter()
        .find(|u| u.visible_name == name && !u.is_glob)
    {
        if let Some(original_name) = &use_stmt.original_name {
            // The last segment of the path should be the original name
            return graph.functions.iter().find(|f| &f.name == original_name);
        } else {
            // for non-renamed imports, use the last path segment
            let original_name = use_stmt.source_path.last()?;
            return graph.functions.iter().find(|f| &f.name == original_name);
        }
    }
    None
}

/// Reads bytes from a file at given positions
pub fn read_byte_range(path: &Path, start: usize, end: usize) -> String {
    let mut file = File::open(path).expect("Failed to open file");
    let mut buffer = vec![0; end - start];
    file.seek(std::io::SeekFrom::Start(start as u64))
        .expect("Failed to seek");
    file.read_exact(&mut buffer).expect("Failed to read bytes");
    String::from_utf8(buffer).expect("Invalid UTF-8 in span")
}

/// Verifies that a parsed item's span matches the expected text
pub fn verify_span(item: &impl ExtractSpan, path: &Path, expected: &str) {
    let (start, end) = item.extract_span_bytes();
    let actual = read_byte_range(path, start, end);

    assert_eq!(
        actual,
        expected,
        "\nSpan mismatch in {}:\nExpected:\n{}\nActual:\n{}\n",
        path.display(),
        expected,
        actual
    );
}

pub fn find_generic_param_by_name<'a>(
    params: &'a [GenericParamNode],
    name: &str,
) -> Option<&'a GenericParamNode> {
    params.iter().find(|param| match &param.kind {
        GenericParamKind::Lifetime {
            name: param_name, ..
        } => param_name == name,
        _ => false,
    })
}

/// Helper to create module path for tests
#[cfg(not(feature = "type_bearing_ids"))]
pub fn test_module_path(segments: &[&str]) -> Vec<String> {
    segments.iter().map(|s| s.to_string()).collect()
}

#[cfg(not(feature = "typed_type_graph"))]
pub fn find_impl_for_type<'a>(graph: &'a CodeGraph, type_name: &str) -> Option<&'a ImplNode> {
    graph.impls.iter().find(|i| {
        if let Some(self_type) = graph
            .type_graph
            .iter()
            .find(|t| t.id == i.self_type && i.trait_type.is_none())
        {
            if let TypeKind::Named { path, .. } = &self_type.kind {
                return path.last().map(|s| s == type_name).unwrap_or(false);
            }
        }
        false
    })
}
