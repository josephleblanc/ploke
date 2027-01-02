//! A Rust source code parser and analyzer.
//!
//! `syn_parser` provides tools to perform a discovery phase on a Rust crate,
//! parse all its source files into abstract syntax trees, and build a structured,

//! queryable representation of the code.
//!
//! The main entry points are [`run_phases_and_collect`] and [`run_phases_and_merge`].
//!
//! # Examples
//!
//! A typical use case involves running the parser on a fixture crate and
//! accessing the resulting code graph and module tree for analysis.
//!
//! ```no_run
//! use syn_parser::{run_phases_and_merge, GraphAccess, ParserOutput};
//!
//! fn main() -> Result<(), ploke_error::Error> {
//!     // The `fixture_name` should correspond to a directory in the `tests/fixtures`
//!     // directory of the `ploke` workspace.
//!     let fixture_name = "simple_crate";
//!
//!     // `run_phases_and_merge` handles discovery, parallel parsing, and tree construction.
//!     let mut parser_output: ParserOutput = run_phases_and_merge(fixture_name)?;
//!
//!     // Extract the code graph and module tree for analysis.
//!     if let Some(graph) = parser_output.extract_merged_graph() {
//!         println!("Found {} functions in the graph.", graph.functions().len());
//!         for tree in parser_output.extract_module_trees() {
//!             println!("Module tree root: {:?}", tree.root());
//!         }
//!     }
//!
//!     Ok(())
//! }
//! ```
pub mod compilation_unit;
pub mod discovery;
pub mod error;
pub mod parser;
pub mod resolve;
pub mod utils; // Don't re-export `LogStyle` to keep it clear its a utility trait.

use std::path::{Path, PathBuf};

use crate::parser::diagnostics::with_place;
use discovery::discover;
use discovery::run_discovery_phase;
use error::SynParserError;
// Re-export PartialSuccess for internal use or if needed
pub use error::PartialSuccess;
use itertools::Itertools;
use parser::analyze_files_parallel;
use parser::expand::Scan;
use parser::visitor::analyze_files;
// Re-export key items for easier access
pub use discovery::CrateContext;
pub use discovery::ManifestCtx;
pub use discovery::ManifestKind;
pub use discovery::TargetSelector;
pub use discovery::WithDiscoveryManifestCargoToml;
pub use discovery::WithDiscoveryManifestRead;
pub use discovery::WithDiscoveryManifestToml;
pub use discovery::try_parse_manifest;
pub use parser::visitor::{analyze_file_phase2, in_parallel, logical_module_path_for_file};
pub use parser::{CodeGraph, KnownPackages, ParserMessage, create_parser_channel};
use ploke_common::fixtures_crates_dir;
pub use ploke_core::TypeId;
pub use ploke_mbe::{DeriveFault, DeriveInput, ModelledDerive}; // Re-export the enum/struct from ploke-core

// test ids
pub use parser::nodes::test_ids::TestIds;

// Main types for access in other crates
pub use parser::graph::{GraphAccess, ParsedCodeGraph, ParsedFiles, SkippedTarget, UnparsedFile};
pub use resolve::module_tree::ModuleTree;

use crate::compilation_unit::{CompilationUnitDimensionRequest, enumerate_compilation_unit_keys};
use crate::discovery::workspace::WorkspaceMetadataSection;
use crate::resolve::module_tree::PathNormalize;
use tracing::{info_span, instrument};

/// Configuration for [`parse_workspace_with_config`].
///
/// `target_selector`, when `Some`, is passed to discovery for **each** workspace member so that
/// [`run_discovery_phase_with_target`](crate::discovery::run_discovery_phase_with_target) limits
/// Cargo targets consistently across members.
#[derive(Debug, Clone, Copy, Default)]
pub struct ParseWorkspaceConfig<'a> {
    /// Which workspace members to parse; `None` means all members (same as [`parse_workspace`]).
    pub selected_crates: Option<&'a [&'a Path]>,
    /// When set, discovery uses this Cargo target selector for every member crate.
    pub target_selector: Option<&'a TargetSelector>,
    /// The members in these folders are read as if the build turned on these features of theirs too.
    pub more_features: &'a [(PathBuf, Vec<String>)],
}

#[instrument(skip_all, fields(workspace = %target_workspace_dir.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("No filename")
        .to_string()
))]
pub fn parse_workspace_with_config(
    target_workspace_dir: &Path,
    config: &ParseWorkspaceConfig<'_>,
) -> Result<ParsedWorkspace, SynParserError> {
    parse_workspace_with_packages(target_workspace_dir, config, &KnownPackages::default())
}

/// Like [`parse_workspace_with_config`], but what `known` has of other packages is not read again.
pub fn parse_workspace_with_packages(
    target_workspace_dir: &Path,
    config: &ParseWorkspaceConfig<'_>,
    known: &KnownPackages,
) -> Result<ParsedWorkspace, SynParserError> {
    let scan = known.scan().with_features(config.more_features);
    let path_buf = PathBuf::from(target_workspace_dir);
    let workspace_metadata = try_parse_manifest(&path_buf, discovery::ManifestKind::WorkspaceRoot)
        .map_err(SynParserError::from)?;

    let workspace_data =
        workspace_metadata
            .workspace
            .ok_or(SynParserError::WorkspaceSectionMissing {
                workspace_path: path_buf.display().to_string(),
            })?;
    tracing::info!(target: "dbg_serde", "{workspace_data:#?}");

    let normalized_selected_crates = config
        .selected_crates
        .map(|crates| normalize_selected_crates(&workspace_data.path, crates));

    if let Some(selected_crates) = &normalized_selected_crates {
        let missing_selected = selected_crates
            .iter()
            .filter(|selected| !workspace_data.members.contains(selected))
            .cloned()
            .collect_vec();

        if !missing_selected.is_empty() {
            return Err(SynParserError::WorkspaceSelectionMismatch {
                workspace_path: workspace_data.path.display().to_string(),
                workspace_members: workspace_data
                    .members
                    .iter()
                    .map(|m| m.display().to_string())
                    .collect_vec(),
                selected_crates: selected_crates
                    .iter()
                    .map(|c| c.display().to_string())
                    .collect_vec(),
                missing_selected_crates: missing_selected
                    .iter()
                    .map(|c| c.display().to_string())
                    .collect_vec(),
            });
        }
    }

    let (successes, errors): (Vec<ParserOutput>, Vec<SynParserError>) = workspace_data
        .members
        .iter()
        .map(PathBuf::as_path)
        .filter(|member| {
            normalized_selected_crates
                .as_ref()
                .is_none_or(|selected| selected.contains(&member.to_path_buf()))
        })
        .map(|member| {
            let rel_path = member
                .strip_prefix(target_workspace_dir)
                .unwrap_or(member)
                .to_str()
                .unwrap_or("name unknown");
            let _span = info_span!(
                "try_run_phases_and_merge",
                rel_path = %rel_path
            )
            .entered();
            with_place(member, || {
                merge_parsed_files(parse_files(member, config.target_selector, &scan)?)
            })
        })
        .partition_result();

    if !errors.is_empty() {
        return Err(SynParserError::MultipleErrors(errors));
    }

    Ok(ParsedWorkspace {
        crates: successes
            .into_iter()
            .map(ParsedCrate::try_from)
            .collect::<Result<Vec<_>, _>>()?,
        workspace: workspace_data,
    })
}

/// Parse a Cargo workspace (same as [`parse_workspace_with_config`] with no target selector).
pub fn parse_workspace(
    target_workspace_dir: &Path,
    selected_crates: Option<&[&Path]>,
) -> Result<ParsedWorkspace, SynParserError> {
    parse_workspace_with_config(
        target_workspace_dir,
        &ParseWorkspaceConfig {
            selected_crates,
            target_selector: None,
            ..Default::default()
        },
    )
}

fn normalize_selected_crates(workspace_root: &Path, selected_crates: &[&Path]) -> Vec<PathBuf> {
    selected_crates
        .iter()
        .map(|crate_path| {
            if crate_path.is_absolute() {
                crate_path.normalize()
            } else {
                workspace_root.join(crate_path).normalize()
            }
        })
        .collect()
}

/// Try to run the full parsing process, returning the first error encountered. An error is
/// returned when the parse fails for any reason. The caller may determine whether to panic or
/// otherwise handle the error.
///
/// The target is assumed to be a single crate which may or may not be in a workspace. However, the
/// target dir itself must be the crate root, and is assumed to contain a crate-level (as opposed
/// to workspace-level) `Cargo.toml` file.
#[instrument()]
pub fn try_run_phases_and_resolve(target_crate_dir: &Path) -> Result<ParsedFiles, SynParserError> {
    try_run_phases_and_resolve_with_target(target_crate_dir, None)
}

/// Like [`try_run_phases_and_resolve`], but passes `selected_target` through to
/// [`run_discovery_phase_with_target`](crate::discovery::run_discovery_phase_with_target).
#[instrument(skip(selected_target))]
pub fn try_run_phases_and_resolve_with_target(
    target_crate_dir: &Path,
    selected_target: Option<&TargetSelector>,
) -> Result<ParsedFiles, SynParserError> {
    let known = KnownPackages::default();
    let scan = known.scan();
    parse_files(target_crate_dir, selected_target, &scan)
}

fn parse_files(
    target_crate_dir: &Path,
    selected_target: Option<&TargetSelector>,
    scan: &Scan,
) -> Result<ParsedFiles, SynParserError> {
    // NOTE: Although the `run_discovery_phase` fuction takes two arguments, one for root path to a
    // workspace dir and another for the paths of multiple crates, it currently does not use the
    // argument for the root path, and so is left empty below for convenience.
    let path_buf = PathBuf::from(target_crate_dir);

    let discovery_output = tracing::info_span!("index/parse/discover")
        .in_scope(|| discover(None, &[path_buf], selected_target, scan))
        .map_err(SynParserError::from)?;
    // NOTE:2025-12-26
    // commenting out the below so we don't panic on error in the target crate.
    // TODO: Determine whether or not the following error would be a result of an intenral error
    // (i.e. due to an error in the parsing program itself such as broken invariant) or an error in
    // the target crate's syntax (e.g. a `ub fn some_func() {}` instead of `pub fn some_func() {}`)
    // .unwrap_or_else(|e| panic!("Phase 1 Discovery failed for {}: {:?}", fixture_name, e));

    ParsedFiles::collect(analyze_files(&discovery_output, scan))
}

/// Runs the discovery and parsing phases and collects the `ParsedCodeGraph`s.
///
/// This function is useful when you need to inspect the parsed data for each
/// file individually before merging.
///
/// # Arguments
///
/// * `fixture_name` - The name of the test fixture crate to run the phases on.
///
/// # Returns
///
/// A `Result` containing a `Vec` of `ParsedCodeGraph`s on success, or a
/// `SynParserError` if a critical error occurs during discovery, if all
/// files fail to parse, or if partial parsing occurs (returned as `SynParserError::PartialParsing`).
///
/// # Panics
///
/// This function will panic if the initial discovery phase fails (e.g., the
/// fixture directory or its `Cargo.toml` cannot be found). This is intended
/// for test environments where fixtures are expected to be present.
pub fn run_phases_and_collect(fixture_name: &str) -> Result<Vec<ParsedCodeGraph>, SynParserError> {
    parse_fixture(fixture_name)?.all_parsed()
}

fn parse_fixture(fixture_name: &str) -> Result<ParsedFiles, SynParserError> {
    let crate_path = fixtures_crates_dir().join(fixture_name);
    let discovery_output = run_discovery_phase(None, std::slice::from_ref(&crate_path))
        .map_err(SynParserError::from)?;
    // NOTE:2025-12-26
    // commenting out the below so we don't panic on error in the target crate.
    // TODO: Determine whether or not the following error would be a result of an intenral error
    // (i.e. due to an error in the parsing program itself such as broken invariant) or an error in
    // the target crate's syntax (e.g. a `ub fn some_func() {}` instead of `pub fn some_func() {}`)
    // .unwrap_or_else(|e| panic!("Phase 1 Discovery failed for {}: {:?}", fixture_name, e));

    ParsedFiles::collect(analyze_files_parallel(&discovery_output, 0))
}

/// Runs the full parsing pipeline and returns a `ParserOutput`.
///
/// This is the primary entry point for parsing a crate. It performs the
/// discovery phase, parallel parsing of all files, merges the results into a
/// single `ParsedCodeGraph`, and finally constructs the `ModuleTree`.
///
/// # Arguments
///
/// * `fixture_name` - The name of the test fixture crate to parse.
///
/// # Returns
///
/// A `Result` containing a `ParserOutput` on success, or a `SynParserError`
/// on failure.
///
/// # Panics
///
/// This function will panic if the initial discovery phase fails, similar to
/// [`run_phases_and_collect`].
pub fn run_phases_and_merge(fixture_name: &str) -> Result<ParserOutput, ploke_error::Error> {
    merge_parsed_files(parse_fixture(fixture_name)?).map_err(Into::into)
}

/// Like [`try_run_phases_and_merge`], but also retains [`ParserOutput::parsed_graphs_for_masks`] for structural compilation-unit slices.
pub fn try_run_phases_union_for_crate(target_crate: &Path) -> Result<ParserOutput, SynParserError> {
    try_run_phases_union_for_crate_with_dimensions(
        target_crate,
        &CompilationUnitDimensionRequest::from_env_or_default(),
    )
}

/// Like [`try_run_phases_union_for_crate`], but allows explicit CU dimensions for enumeration.
pub fn try_run_phases_union_for_crate_with_dimensions(
    target_crate: &Path,
    dimensions: &CompilationUnitDimensionRequest,
) -> Result<ParserOutput, SynParserError> {
    let known = KnownPackages::default();
    parse_union_with_packages(target_crate, dimensions, &known)
}

/// The same, but what `known` has of other packages is not read again.
pub fn parse_union_with_packages(
    target_crate: &Path,
    dimensions: &CompilationUnitDimensionRequest,
    known: &KnownPackages,
) -> Result<ParserOutput, SynParserError> {
    let files = parse_files(target_crate, None, &known.scan())?;
    let context = files.context()?;
    let compilation_units =
        enumerate_compilation_unit_keys(context.namespace, &context.targets, dimensions);
    Ok(ParserOutput {
        parsed_graphs_for_masks: Some(files.clone()),
        compilation_units: Some(compilation_units),
        ..merge_parsed_files(files)?
    })
}

pub fn try_run_phases_and_merge(target_crate: &Path) -> Result<ParserOutput, SynParserError> {
    try_run_phases_and_merge_with_target(target_crate, None)
}

/// Like [`try_run_phases_and_merge`], but what `known` has of other packages is not read again.
pub fn parse_crate_with_packages(
    target_crate: &Path,
    known: &KnownPackages,
) -> Result<ParserOutput, SynParserError> {
    let scan = known.scan();
    merge_parsed_files(parse_files(target_crate, None, &scan)?)
}

/// Like [`try_run_phases_and_merge`], but passes `selected_target` through to discovery (see
/// [`try_run_phases_and_resolve_with_target`]).
#[instrument()]
pub fn try_run_phases_and_merge_with_target(
    target_crate: &Path,
    selected_target: Option<&TargetSelector>,
) -> Result<ParserOutput, SynParserError> {
    merge_parsed_files(try_run_phases_and_resolve_with_target(
        target_crate,
        selected_target,
    )?)
}

/// Merges parsed files into one graph with a module tree for each target.
pub fn merge_parsed_files(files: impl Into<ParsedFiles>) -> Result<ParserOutput, SynParserError> {
    let (merged, module_trees) = ParsedCodeGraph::merge_targets(files)?;
    if let Some(problem) = merged.build_script_problem() {
        tracing::warn!("{problem}");
    }
    Ok(ParserOutput {
        merged_graph: Some(merged),
        module_trees,
        parsed_graphs_for_masks: None,
        compilation_units: None,
    })
}

/// Output of parsing a workspace.
pub struct ParsedWorkspace {
    pub workspace: WorkspaceMetadataSection,
    pub crates: Vec<ParsedCrate>,
}

/// Output of parsing a single crate within a workspace.
pub struct ParsedCrate {
    pub crate_context: CrateContext,
    pub parser_output: ParserOutput,
}

/// The output of the parser, containing the merged `ParsedCodeGraph` and its module trees.
pub struct ParserOutput {
    pub merged_graph: Option<ParsedCodeGraph>,
    /// One tree for each Cargo target of the package: the library and the programs, then the tests,
    /// examples and benches, each in the order of their root paths. For targets that are missing, see
    /// [`ParsedCodeGraph::skipped_targets`].
    pub module_trees: Vec<ModuleTree>,
    /// When set (e.g. [`try_run_phases_union_for_crate`]), original per-file graphs for CU masks.
    pub parsed_graphs_for_masks: Option<ParsedFiles>,
    /// When set (e.g. union parse), pre-enumerated compilation-unit keys for mask construction.
    pub compilation_units: Option<Vec<ploke_core::CompilationUnitKey>>,
}

impl ParserOutput {
    /// Extracts the `ParsedCodeGraph` from the `ParserOutput`, leaving `None` in its place.
    pub fn extract_merged_graph(&mut self) -> Option<ParsedCodeGraph> {
        self.merged_graph.take()
    }

    /// Extracts the module trees from the `ParserOutput`, leaving none in their place.
    pub fn extract_module_trees(&mut self) -> Vec<ModuleTree> {
        std::mem::take(&mut self.module_trees)
    }

    /// Extracts per-file graphs retained for structural CU masks.
    pub fn extract_parsed_graphs_for_masks(&mut self) -> Option<ParsedFiles> {
        self.parsed_graphs_for_masks.take()
    }

    /// Extracts pre-enumerated compilation-unit keys, leaving `None` in place.
    pub fn extract_compilation_units(&mut self) -> Option<Vec<ploke_core::CompilationUnitKey>> {
        self.compilation_units.take()
    }
}

impl TryFrom<ParserOutput> for ParsedCrate {
    type Error = SynParserError;

    fn try_from(parser_output: ParserOutput) -> Result<Self, Self::Error> {
        let crate_context = parser_output
            .merged_graph
            .as_ref()
            .and_then(|graph| graph.crate_context.as_ref())
            .cloned()
            .ok_or(SynParserError::ParsedGraphError(
                crate::parser::graph::ParsedGraphError::MissingCrateContext,
            ))?;

        Ok(Self {
            crate_context,
            parser_output,
        })
    }
}

#[cfg(test)]
mod tests {
    // Test inventory for `parse_workspace` coverage in this module.
    //
    // Fixtures:
    // - `create_workspace_fixture()` builds a two-member workspace with valid Rust sources in
    //   `crate_a` and `crate_b`.
    // - `create_workspace_fixture_with_members(...)` builds a temporary workspace from explicit
    //   `(crate_name, lib_rs_source)` pairs, and is used when a test needs a malformed member.
    //
    // Tests:
    // - `parse_workspace_defaults_to_all_members`
    //   Fixture: `create_workspace_fixture()`.
    //   Verifies that `selected_crates == None` parses every workspace member and returns
    //   normalized workspace member paths.
    // - `parse_workspace_normalizes_relative_selected_crates`
    //   Fixture: `create_workspace_fixture()`.
    //   Verifies that a relative selected crate path is normalized against the workspace root and
    //   only that crate is parsed.
    // - `parse_workspace_reports_missing_selected_crates`
    //   Fixture: `create_workspace_fixture()`.
    //   Verifies that a relative selection containing a non-member returns
    //   `WorkspaceSelectionMismatch`.
    // - `parse_workspace_reports_workspace_section_missing`
    //   Fixture: ad hoc temp directory with a `[package]` manifest only.
    //   Verifies that a manifest without `[workspace]` returns `WorkspaceSectionMissing`.
    // - `parse_workspace_reports_missing_manifest_as_complex_discovery`
    //   Fixture: empty temp directory.
    //   Verifies that a missing workspace `Cargo.toml` is mapped to `ComplexDiscovery`.
    // - `parse_workspace_reports_invalid_manifest_as_complex_discovery`
    //   Fixture: temp directory with invalid workspace TOML.
    //   Verifies that an unreadable workspace manifest is mapped to `ComplexDiscovery`.
    // - `parse_workspace_accepts_absolute_selected_crates`
    //   Fixture: `create_workspace_fixture()`.
    //   Verifies that absolute selected crate paths are accepted and only the requested member is
    //   parsed.
    // - `parse_workspace_reports_mixed_selection_mismatch_details`
    //   Fixture: `create_workspace_fixture()`.
    //   Verifies mixed absolute/relative selection reporting, including `selected_crates`,
    //   `missing_selected_crates`, and `workspace_members`.
    // - `parse_workspace_aggregates_member_parse_failures`
    //   Fixture: `create_workspace_fixture_with_members(...)` with one malformed member source.
    //   Verifies that member parse failures are surfaced as `MultipleErrors` instead of being
    //   dropped.
    // - `parse_workspace_empty_selection_returns_no_crates`
    //   Fixture: `create_workspace_fixture()`.
    //   Verifies the current empty-selection contract: success with zero parsed crates and
    //   normalized workspace metadata.
    // - `parse_workspace_populates_public_dto_fields`
    //   Fixture: `create_workspace_fixture()`.
    //   Verifies that the returned `ParsedWorkspace` / `ParsedCrate` DTOs expose usable workspace
    //   identity, crate roots, merged graphs, module trees, and graph crate context.
    use std::fs;
    use std::path::Path;

    use ploke_common::workspace_root;
    use ploke_error::DiagnosticInfo;
    use tempfile::tempdir;

    use super::*;
    use crate::discovery::{TargetKind, TargetSelector, run_discovery_phase_with_target};

    fn create_workspace_fixture_with_members(members: &[(&str, &str)]) -> tempfile::TempDir {
        let tmp = tempdir().unwrap();
        let workspace_root = tmp.path();
        let member_names = members
            .iter()
            .map(|(name, _)| format!("\"{name}\""))
            .collect::<Vec<_>>()
            .join(", ");

        fs::write(
            workspace_root.join("Cargo.toml"),
            format!("[workspace]\nmembers = [{member_names}]\n"),
        )
        .unwrap();

        for (crate_name, source) in members {
            let crate_root = workspace_root.join(crate_name);
            fs::create_dir_all(crate_root.join("src")).unwrap();
            fs::write(
                crate_root.join("Cargo.toml"),
                format!(
                    r#"[package]
name = "{crate_name}"
version = "0.1.0"
edition = "2021"
"#
                ),
            )
            .unwrap();
            fs::write(crate_root.join("src/lib.rs"), source).unwrap();
        }

        tmp
    }

    fn create_workspace_fixture() -> tempfile::TempDir {
        create_workspace_fixture_with_members(&[
            ("crate_a", "pub fn crate_a_fn() {}\n"),
            ("crate_b", "pub fn crate_b_fn() {}\n"),
        ])
    }

    fn create_partial_parse_fixture() -> tempfile::TempDir {
        let tmp = tempdir().unwrap();
        let crate_root = tmp.path();
        fs::create_dir_all(crate_root.join("src")).unwrap();
        fs::write(
            crate_root.join("Cargo.toml"),
            r#"[package]
name = "partial_parse_fixture"
version = "0.1.0"
edition = "2021"
"#,
        )
        .unwrap();
        fs::write(
            crate_root.join("src/lib.rs"),
            "mod broken;\npub fn ok() {}\n",
        )
        .unwrap();
        fs::write(crate_root.join("src/broken.rs"), "pub fn broken( {\n").unwrap();
        tmp
    }

    fn committed_workspace_fixture_root(name: &str) -> PathBuf {
        workspace_root().join("tests/fixture_workspace").join(name)
    }

    /// Parses one multi-file crate, with `edition_line` in its manifest, and returns the sorted
    /// function names and module paths left in the merged graph.
    fn merged_multi_file_items(edition_line: &str) -> (Vec<String>, Vec<Vec<String>>) {
        let tmp = tempdir().unwrap();
        let src = tmp.path().join("src");
        fs::create_dir_all(src.join("outer")).unwrap();
        fs::write(
            tmp.path().join("Cargo.toml"),
            format!("[package]\nname = \"multi_file\"\nversion = \"0.1.0\"\n{edition_line}\n"),
        )
        .unwrap();
        fs::write(src.join("lib.rs"), "pub mod outer;\npub fn root_fn() {}\n").unwrap();
        fs::write(
            src.join("outer/mod.rs"),
            "pub mod inner;\npub fn outer_fn() {}\n",
        )
        .unwrap();
        fs::write(src.join("outer/inner.rs"), "pub fn inner_fn() {}\n").unwrap();

        let mut output = try_run_phases_and_merge(tmp.path()).expect("multi-file crate parses");
        let merged = output.extract_merged_graph().expect("merged graph");
        let mut functions = merged
            .functions()
            .iter()
            .map(|function| function.name.clone())
            .collect::<Vec<_>>();
        functions.sort();
        let mut modules = merged
            .modules()
            .iter()
            .map(|module| module.path.clone())
            .collect::<Vec<_>>();
        modules.sort();
        (functions, modules)
    }

    #[test]
    fn merge_keeps_every_file_in_each_edition() {
        let expected = merged_multi_file_items("edition = \"2021\"");
        assert_eq!(expected.0, ["inner_fn", "outer_fn", "root_fn"]);

        assert_eq!(merged_multi_file_items("edition = \"2018\""), expected);
        assert_eq!(merged_multi_file_items("edition = \"2015\""), expected);
        // Cargo treats a missing `edition` as 2015.
        assert_eq!(merged_multi_file_items(""), expected);
    }

    #[test]
    fn positions_count_a_byte_order_mark_and_a_shebang_line() {
        let item = "pub fn first() {}";
        for edition in ["2015", "2021"] {
            for prefix in ["", "\u{feff}", "#!/usr/bin/env run\n", "\u{feff}#!/é\n"] {
                let source = format!("{prefix}{item}\npub fn second() {{}}\n");
                let tmp = tempdir().unwrap();
                fs::create_dir_all(tmp.path().join("src")).unwrap();
                fs::write(
                    tmp.path().join("Cargo.toml"),
                    format!(
                        "[package]\nname = \"spans\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n"
                    ),
                )
                .unwrap();
                fs::write(tmp.path().join("src/lib.rs"), &source).unwrap();

                let mut output = try_run_phases_and_merge(tmp.path()).expect("crate parses");
                let graph = output.extract_merged_graph().expect("merged graph");
                let first = graph
                    .functions()
                    .iter()
                    .find(|f| f.name == "first")
                    .unwrap();
                assert_eq!(
                    first.span.written().and_then(|range| source.get(range)),
                    Some(item),
                    "edition {edition}, prefix {prefix:?}"
                );
            }
        }
    }

    /// Parses a one-file crate and returns the sorted names its type uses resolve to.
    #[cfg(feature = "typed_type_graph")]
    fn resolved_type_names(edition: &str, source: &str) -> Vec<String> {
        use crate::parser::nodes::AsAnyNodeId;
        use crate::parser::relations::TypeRelation;
        use crate::resolve::type_resolution_v2::resolve_types_of_trees;

        let tmp = tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("src")).unwrap();
        fs::write(
            tmp.path().join("Cargo.toml"),
            format!("[package]\nname = \"names\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n"),
        )
        .unwrap();
        fs::write(tmp.path().join("src/lib.rs"), source).unwrap();

        let mut output = try_run_phases_and_merge(tmp.path()).expect("crate parses");
        let graph = output.extract_merged_graph().expect("merged graph");
        let trees = output.extract_module_trees();
        let report = &resolve_types_of_trees(&graph, &trees).expect("types resolve")[0];
        let mut names = report
            .relations
            .iter()
            .map(|relation| match relation {
                TypeRelation::Ordinary { target, .. } => target.as_any(),
                TypeRelation::Trait { target, .. } => target.as_any(),
            })
            .map(|target| graph.find_node_unique(target).unwrap().name().to_string())
            .collect::<Vec<_>>();
        names.sort();
        names
    }

    #[test]
    #[cfg(feature = "typed_type_graph")]
    fn single_segment_import_does_not_resolve_to_itself() {
        // Edition 2015 paths start at the crate root, so this imports the root `V`.
        let source = "pub struct V;\npub mod s { use V; pub fn f(_: V) {} }\n";
        assert_eq!(resolved_type_names("2015", source), ["V"]);

        // An external crate imported by name has no definition in this graph.
        let source = "pub mod m { use other; pub fn f(_: other::T) {} }\n";
        assert!(resolved_type_names("2021", source).is_empty());

        let source =
            "extern crate std as mystd;\npub mod m { use mystd; pub fn f(_: mystd::T) {} }\n";
        assert!(resolved_type_names("2015", source).is_empty());
    }

    #[test]
    #[cfg(feature = "typed_type_graph")]
    fn edition_2015_import_paths_start_at_the_crate_root() {
        let source = "pub mod a { pub struct Root; }\n\
                      pub mod s { pub mod a { pub struct Nested; } use a::Root; pub fn f(_: Root) {} }\n";
        assert_eq!(resolved_type_names("2015", source), ["Root"]);
    }

    #[test]
    #[cfg(feature = "typed_type_graph")]
    fn explicit_name_shadows_glob_import() {
        // Module: `g` is the local module, not the one from `o::*`.
        let source = "pub mod o { pub mod g { pub struct Z; } }\n\
                      pub mod g { pub struct Q; }\npub use o::*;\npub fn f(_: g::Q) {}\n";
        assert_eq!(resolved_type_names("2021", source), ["Q"]);

        // Type: the glob offers `Z` under the name `T`, and a local `T` hides it.
        let glob =
            "pub struct Z;\npub mod o { pub use crate::Z as T; }\nuse o::*;\npub fn f(_: T) {}\n";
        assert_eq!(resolved_type_names("2021", glob), ["Z"]);
        let source = format!("{glob}pub struct T;\n");
        assert_eq!(resolved_type_names("2021", &source), ["T"]);

        // A name imported from std also shadows the glob; its target is not in the graph.
        let source = "pub mod o { pub struct T; }\nuse std::any::TypeId as T;\nuse o::*;\npub fn f(_: T) {}\n";
        assert!(resolved_type_names("2021", source).is_empty());

        // A derive macro may share its trait's name, and then it does not hide the trait. Whether `T` is one, only the other
        // package says.
        let source = "pub mod o { pub trait T {} }\npub use other_derive::T;\npub use o::*;\npub struct S;\nimpl T for S {}\n";
        assert_eq!(resolved_type_names("2021", source), ["S"]);

        // Beside an item of the same module it can only be a macro (E0255).
        let source = "pub trait T {}\npub use other_derive::T;\npub struct S;\nimpl T for S {}\n";
        assert_eq!(resolved_type_names("2021", source), ["S", "T"]);

        // A value does not shadow a type.
        let source = "pub mod o { pub struct T; }\n#[allow(non_snake_case)]\npub fn T() {}\nuse o::*;\npub fn f(_: T) {}\n";
        assert_eq!(resolved_type_names("2021", source), ["T"]);
    }

    #[test]
    fn parse_workspace_defaults_to_all_members() {
        let tmp = create_workspace_fixture();

        let parsed_workspace = parse_workspace(tmp.path(), None).unwrap();

        assert_eq!(parsed_workspace.workspace.path, tmp.path());
        assert_eq!(parsed_workspace.crates.len(), 2);
        assert_eq!(
            parsed_workspace.workspace.members,
            vec![tmp.path().join("crate_a"), tmp.path().join("crate_b")]
        );
    }

    #[test]
    fn parse_workspace_normalizes_relative_selected_crates() {
        let tmp = create_workspace_fixture();
        let selected = [Path::new("crate_b")];

        let parsed_workspace = parse_workspace(tmp.path(), Some(&selected)).unwrap();

        assert_eq!(parsed_workspace.crates.len(), 1);
        assert_eq!(
            parsed_workspace.crates[0].crate_context.root_path,
            tmp.path().join("crate_b")
        );
    }

    #[test]
    fn parse_workspace_reports_missing_selected_crates() {
        let tmp = create_workspace_fixture();
        let selected = [Path::new("crate_b"), Path::new("crate_missing")];

        let err = match parse_workspace(tmp.path(), Some(&selected)) {
            Ok(_) => panic!("expected workspace selection mismatch"),
            Err(err) => err,
        };

        match err {
            SynParserError::WorkspaceSelectionMismatch {
                workspace_path,
                missing_selected_crates,
                ..
            } => {
                assert_eq!(workspace_path, tmp.path().display().to_string());
                assert_eq!(
                    missing_selected_crates,
                    vec![tmp.path().join("crate_missing").display().to_string()]
                );
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn parse_workspace_reports_workspace_section_missing() {
        let tmp = tempdir().unwrap();

        fs::write(
            tmp.path().join("Cargo.toml"),
            r#"[package]
name = "not-a-workspace"
version = "0.1.0"
edition = "2021"
"#,
        )
        .unwrap();

        let err = match parse_workspace(tmp.path(), None) {
            Ok(_) => panic!("expected workspace section error"),
            Err(err) => err,
        };

        match err {
            SynParserError::WorkspaceSectionMissing { workspace_path } => {
                assert_eq!(workspace_path, tmp.path().display().to_string());
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn parse_workspace_reports_missing_manifest_as_structured_discovery() {
        let tmp = tempdir().unwrap();

        let err = match parse_workspace(tmp.path(), None) {
            Ok(_) => panic!("expected missing manifest error"),
            Err(err) => err,
        };

        match err {
            SynParserError::Discovery(err) => match err.as_ref() {
                crate::discovery::error::DiscoveryError::ManifestRead {
                    crate_path,
                    manifest_path,
                    ..
                } => {
                    assert!(crate_path.is_none());
                    assert_eq!(manifest_path, &tmp.path().join("Cargo.toml"));
                }
                other => panic!("unexpected discovery error: {other:?}"),
            },
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn parse_workspace_reports_invalid_manifest_as_structured_discovery() {
        let tmp = tempdir().unwrap();

        fs::write(
            tmp.path().join("Cargo.toml"),
            "[workspace\nmembers = [\"crate_a\"]\n",
        )
        .unwrap();

        let err = match parse_workspace(tmp.path(), None) {
            Ok(_) => panic!("expected invalid manifest error"),
            Err(err) => err,
        };

        match err {
            SynParserError::Discovery(err) => match err.as_ref() {
                crate::discovery::error::DiscoveryError::ManifestParse {
                    crate_path,
                    manifest_path,
                    ..
                } => {
                    assert!(crate_path.is_none());
                    assert_eq!(manifest_path, &tmp.path().join("Cargo.toml"));
                    assert_eq!(err.diagnostic_kind(), "manifest_parse");
                    assert_eq!(
                        err.diagnostic_source_path(),
                        Some(tmp.path().join("Cargo.toml").as_path())
                    );
                    let emission_site = err
                        .diagnostic_emission_site()
                        .expect("workspace manifest parse should capture emission site");
                    assert!(
                        emission_site
                            .file
                            .ends_with("crates/ingest/syn_parser/src/discovery/workspace.rs")
                    );
                    assert!(emission_site.line > 0);
                    assert!(emission_site.column > 0);
                    let backtrace = err
                        .diagnostic_backtrace()
                        .expect("workspace manifest parse should capture a backtrace");
                    assert!(!backtrace.to_string().is_empty());
                    let span = err
                        .diagnostic_span()
                        .expect("workspace manifest parse should preserve a source span");
                    assert!(span.start().is_some());
                    assert!(span.end().is_some());
                    assert_eq!(span.line(), Some(1));
                    assert_eq!(span.column(), Some(11));
                }
                other => panic!("unexpected discovery error: {other:?}"),
            },
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn parse_workspace_accepts_absolute_selected_crates() {
        let tmp = create_workspace_fixture();
        let crate_a = tmp.path().join("crate_a");
        let selected = [crate_a.as_path()];

        let parsed_workspace = parse_workspace(tmp.path(), Some(&selected)).unwrap();

        assert_eq!(parsed_workspace.crates.len(), 1);
        assert_eq!(parsed_workspace.crates[0].crate_context.root_path, crate_a);
    }

    #[test]
    fn parse_workspace_reports_mixed_selection_mismatch_details() {
        let tmp = create_workspace_fixture();
        let crate_b = tmp.path().join("crate_b");
        let selected = [crate_b.as_path(), Path::new("crate_missing")];

        let err = match parse_workspace(tmp.path(), Some(&selected)) {
            Ok(_) => panic!("expected workspace selection mismatch"),
            Err(err) => err,
        };

        match err {
            SynParserError::WorkspaceSelectionMismatch {
                workspace_path,
                workspace_members,
                selected_crates,
                missing_selected_crates,
            } => {
                assert_eq!(workspace_path, tmp.path().display().to_string());
                assert_eq!(
                    workspace_members,
                    vec![
                        tmp.path().join("crate_a").display().to_string(),
                        tmp.path().join("crate_b").display().to_string(),
                    ]
                );
                assert_eq!(
                    selected_crates,
                    vec![
                        crate_b.display().to_string(),
                        tmp.path().join("crate_missing").display().to_string(),
                    ]
                );
                assert_eq!(
                    missing_selected_crates,
                    vec![tmp.path().join("crate_missing").display().to_string()]
                );
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn parse_workspace_aggregates_member_parse_failures() {
        let tmp = create_workspace_fixture_with_members(&[
            ("crate_a", "pub fn crate_a_fn() {}\n"),
            ("crate_b", "pub fn crate_b_fn( {}\n"),
        ]);

        let err = match parse_workspace(tmp.path(), None) {
            Ok(_) => panic!("expected member parse failure to bubble"),
            Err(err) => err,
        };

        match err {
            SynParserError::MultipleErrors(errors) => {
                assert!(!errors.is_empty());
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn try_run_phases_and_resolve_preserves_partial_parse_file_diagnostic() {
        let tmp = create_partial_parse_fixture();

        let err = try_run_phases_and_resolve(tmp.path()).expect_err("expected partial parse");
        match err {
            SynParserError::PartialParsing { successes, errors } => {
                assert_eq!(
                    successes.0.len(),
                    1,
                    "expected one successfully parsed file"
                );
                assert_eq!(errors.len(), 1, "expected one failed file");
                match &errors[0] {
                    SynParserError::Syn { source_path, .. } => {
                        assert_eq!(source_path, &tmp.path().join("src/broken.rs"));
                        assert_eq!(
                            errors[0].diagnostic_source_path(),
                            Some(tmp.path().join("src/broken.rs").as_path())
                        );
                        let emission_site = errors[0]
                            .diagnostic_emission_site()
                            .expect("structured parse error should capture emission site");
                        assert!(
                            emission_site
                                .file
                                .ends_with("crates/ingest/syn_parser/src/parser/visitor/mod.rs")
                        );
                        let backtrace = errors[0]
                            .diagnostic_backtrace()
                            .expect("structured parse error should capture backtrace");
                        assert!(!backtrace.to_string().is_empty());
                    }
                    other => panic!("unexpected child error: {other:?}"),
                }
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn parse_workspace_empty_selection_returns_no_crates() {
        let tmp = create_workspace_fixture();
        let selected: [&Path; 0] = [];

        let parsed_workspace = parse_workspace(tmp.path(), Some(&selected)).unwrap();

        assert_eq!(parsed_workspace.workspace.path, tmp.path());
        assert_eq!(
            parsed_workspace.workspace.members,
            vec![tmp.path().join("crate_a"), tmp.path().join("crate_b")]
        );
        assert!(parsed_workspace.crates.is_empty());
    }

    #[test]
    fn parse_workspace_populates_public_dto_fields() {
        let tmp = create_workspace_fixture();

        let parsed_workspace = parse_workspace(tmp.path(), None).unwrap();

        assert_eq!(parsed_workspace.workspace.path, tmp.path());

        let mut crate_roots = parsed_workspace
            .crates
            .iter()
            .map(|parsed_crate| {
                assert!(parsed_crate.parser_output.merged_graph.is_some());
                assert!(!parsed_crate.parser_output.module_trees.is_empty());
                assert_eq!(
                    parsed_crate
                        .parser_output
                        .merged_graph
                        .as_ref()
                        .and_then(|graph| graph.crate_context.as_ref())
                        .map(|ctx| ctx.root_path.clone()),
                    Some(parsed_crate.crate_context.root_path.clone())
                );
                parsed_crate.crate_context.root_path.clone()
            })
            .collect::<Vec<_>>();
        crate_roots.sort();

        assert_eq!(
            crate_roots,
            vec![tmp.path().join("crate_a"), tmp.path().join("crate_b")]
        );
    }

    #[test]
    fn parse_workspace_committed_fixture_uses_multi_member_workspace() {
        let fixture_root = committed_workspace_fixture_root("ws_fixture_01");
        let nested_member = fixture_root.join("nested/member_nested");
        let root_member = fixture_root.join("member_root");

        assert!(
            fixture_root.is_dir(),
            "fixture workspace must exist on disk"
        );

        let parsed_workspace = parse_workspace(&fixture_root, None).unwrap();

        assert_eq!(parsed_workspace.workspace.path, fixture_root);
        assert_eq!(
            parsed_workspace.workspace.members,
            vec![root_member.clone(), nested_member.clone()]
        );
        assert_eq!(parsed_workspace.crates.len(), 2);

        let mut crate_roots = parsed_workspace
            .crates
            .iter()
            .map(|parsed_crate| parsed_crate.crate_context.root_path.clone())
            .collect::<Vec<_>>();
        crate_roots.sort();

        let mut expected_roots = vec![root_member, nested_member];
        expected_roots.sort();

        assert_eq!(crate_roots, expected_roots);
    }

    #[test]
    fn parse_workspace_config_handles_non_standard_root_without_duplicate_crate_roots() {
        let serde_checkout = ploke_common::github_corpus_checkout(
            "serde",
            "serde",
            ploke_common::GITHUB_FIXTURE_SERDE_REV,
        );
        let selected_member = Path::new("serde_derive_internals");

        let parsed = parse_workspace_with_config(
            &serde_checkout,
            &ParseWorkspaceConfig {
                selected_crates: Some(&[selected_member]),
                target_selector: None,
                ..Default::default()
            },
        )
        .expect("workspace-config parse should succeed for serde_derive_internals");

        assert_eq!(parsed.crates.len(), 1, "expected selected member only");

        let merged_graph = parsed.crates[0]
            .parser_output
            .merged_graph
            .as_ref()
            .expect("merged graph should be available");
        let crate_root_modules: Vec<_> = merged_graph
            .modules()
            .iter()
            .filter(|module| module.path() == &vec!["crate".to_string()])
            .collect();
        assert_eq!(
            crate_root_modules.len(),
            1,
            "non-standard lib root must produce exactly one crate root module"
        );
        assert!(
            crate_root_modules[0]
                .file_path()
                .is_some_and(|path| path.ends_with("serde_derive_internals/lib.rs")),
            "crate root should resolve to serde_derive_internals/lib.rs"
        );
    }

    #[test]
    fn parse_workspace_with_config_threads_target_selector() {
        let tmp = tempdir().unwrap();
        let ws = tmp.path();
        fs::write(ws.join("Cargo.toml"), "[workspace]\nmembers = [\"solo\"]\n").unwrap();
        let solo = ws.join("solo");
        fs::create_dir_all(solo.join("src")).unwrap();
        fs::create_dir_all(solo.join("tests")).unwrap();
        fs::write(
            solo.join("Cargo.toml"),
            r#"[package]
name = "solo"
version = "0.1.0"
edition = "2021"
"#,
        )
        .unwrap();
        fs::write(solo.join("src/lib.rs"), "pub fn keep() {}\n").unwrap();
        fs::write(solo.join("tests/integration.rs"), "fn it_works() {}\n").unwrap();

        let lib_sel = TargetSelector {
            kind: TargetKind::Lib,
            name: "solo".to_string(),
        };
        let parsed = parse_workspace_with_config(
            ws,
            &ParseWorkspaceConfig {
                selected_crates: None,
                target_selector: Some(&lib_sel),
                ..Default::default()
            },
        )
        .expect("parse workspace with lib target selector");

        assert_eq!(parsed.crates.len(), 1);
        let mg = parsed.crates[0]
            .parser_output
            .merged_graph
            .as_ref()
            .expect("merged graph");
        let fn_names: Vec<&str> = mg.functions().iter().map(|f| f.name.as_str()).collect();
        assert!(
            fn_names.iter().any(|n| *n == "keep"),
            "expected lib function in merged graph, got {fn_names:?}"
        );
        assert!(
            !fn_names.iter().any(|n| *n == "it_works"),
            "integration test fn should not appear when lib target is selected, got {fn_names:?}"
        );
    }

    #[test]
    fn selector_limits_phase2_to_selected_target_roots() {
        let tmp = tempdir().unwrap();
        let crate_root = tmp.path().join("targeted_pkg");
        fs::create_dir_all(crate_root.join("src")).unwrap();
        fs::create_dir_all(crate_root.join("tests")).unwrap();
        fs::write(
            crate_root.join("Cargo.toml"),
            r#"[package]
name = "targeted_pkg"
version = "0.1.0"
edition = "2021"
"#,
        )
        .unwrap();
        fs::write(crate_root.join("src/lib.rs"), "pub fn keep() {}\n").unwrap();
        fs::write(
            crate_root.join("tests/integration.rs"),
            "fn selected_only() {}\n",
        )
        .unwrap();

        let selector = TargetSelector {
            kind: TargetKind::Test,
            name: "integration".to_string(),
        };
        let discovery = run_discovery_phase_with_target(
            None,
            std::slice::from_ref(&crate_root),
            Some(&selector),
        )
        .unwrap();
        let parsed = analyze_files_parallel(&discovery, 0);

        let parsed_files = parsed
            .into_iter()
            .map(|res| res.expect("selected target should parse"))
            .map(|graph| graph.file_path)
            .collect::<Vec<_>>();

        assert_eq!(parsed_files.len(), 1, "expected only selected target root");
        assert!(
            parsed_files[0].ends_with("tests/integration.rs"),
            "phase2 should parse selected test target root"
        );
    }

    #[test]
    fn phase2_parses_all_targets() {
        let tmp = tempdir().unwrap();
        let crate_root = tmp.path().join("mixed_targets_pkg");
        fs::create_dir_all(crate_root.join("src")).unwrap();
        fs::create_dir_all(crate_root.join("benches")).unwrap();
        fs::write(
            crate_root.join("Cargo.toml"),
            r#"[package]
name = "mixed_targets_pkg"
version = "0.1.0"
edition = "2021"
"#,
        )
        .unwrap();
        fs::write(crate_root.join("src/lib.rs"), "pub fn keep() {}\n").unwrap();
        fs::write(crate_root.join("benches/bench_a.rs"), "fn bench_a() {}\n").unwrap();

        let discovery = run_discovery_phase(None, std::slice::from_ref(&crate_root)).unwrap();
        let parsed = analyze_files_parallel(&discovery, 0);
        let parsed_files = parsed
            .into_iter()
            .map(|res| res.expect("the files parse"))
            .map(|graph| graph.file_path)
            .collect::<Vec<_>>();

        assert!(
            parsed_files.iter().any(|p| p.ends_with("src/lib.rs")),
            "expected lib source to be parsed"
        );
        assert!(
            parsed_files
                .iter()
                .any(|p| p.ends_with("benches/bench_a.rs")),
            "expected the bench to be parsed"
        );
    }

    /// No source is known that makes the parser panic, so a file with this name does.
    #[test]
    fn a_panic_names_the_package_and_the_file_and_leaves_nothing_half_read() {
        let workspace = create_workspace_fixture();
        let planted = workspace.path().join("crate_b/src/planted_panic.rs");
        let library = workspace.path().join("crate_b/src/lib.rs");
        fs::write(&planted, "").unwrap();
        fs::write(&library, "mod planted_panic;\n").unwrap();
        let known = KnownPackages::default();
        let parse = || {
            let config = ParseWorkspaceConfig::default();
            parse_workspace_with_packages(workspace.path(), &config, &known)
        };
        let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(parse))
            .err()
            .expect("the panic goes on");
        let text = ploke_core::panics::panic_text(&*payload);
        let package = workspace.path().join("crate_b");
        let place = format!("{}: {}: ", package.display(), planted.display());
        assert!(text.starts_with(&place), "{text}");
        assert!(text.contains("planted"), "{text}");

        fs::write(&library, "pub fn crate_b_fn() {}\n").unwrap();
        fs::remove_file(&planted).unwrap();
        assert_eq!(parse().expect("the next one parses").crates.len(), 2);
    }
}
