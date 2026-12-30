use std::{
    env, fmt,
    path::{Path, PathBuf},
    sync::Arc,
};

use ploke_db::Database;
use ploke_io::path_policy::{PathPolicy, normalize_target_path};
use ploke_transform::{error::TransformError, transform::CrateChange};
use syn_parser::{
    FailedMember, KnownPackages, ManifestKind, ParseWorkspaceConfig, ParsedMembers,
    ParsedWorkspace,
    compilation_unit::CompilationUnitDimensionRequest,
    discovery::run_discovery_phase,
    discovery::workspace::{
        WorkspaceMetadataSection, locate_workspace_manifest, try_parse_manifest,
    },
    error::SynParserError,
    parse_crate_with_packages, parse_members, parse_workspace,
    try_run_phases_union_for_crate_with_dimensions,
};
use tracing::instrument;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexTargetKind {
    Crate,
    Workspace,
}

#[derive(Debug, Clone)]
pub struct ResolvedIndexTarget {
    pub requested_path: PathBuf,
    /// The member that `requested_path` is in, or the root of the workspace if it is in none.
    pub focused_root: PathBuf,
    pub workspace_root: PathBuf,
    pub member_roots: Vec<PathBuf>,
    pub kind: IndexTargetKind,
}

#[derive(Debug)]
pub enum IndexTargetResolveError {
    Resolution(SynParserError),
    WorkspaceDiscovery(String),
    NoCrateOrWorkspace { requested_path: PathBuf },
}

impl fmt::Display for IndexTargetResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Resolution(err) => write!(f, "{err}"),
            Self::WorkspaceDiscovery(message) => write!(f, "{message}"),
            Self::NoCrateOrWorkspace { requested_path } => write!(
                f,
                "No crate root or workspace root was found for '{}'. Run `/index start <path>` from a crate root containing `Cargo.toml`, or from inside a Cargo workspace so Ploke can find the nearest ancestor workspace manifest.",
                requested_path.display()
            ),
        }
    }
}

/// The innermost member that has `path` in it, or else the root of the workspace.
fn member_at(path: &Path, workspace: &WorkspaceMetadataSection) -> PathBuf {
    let members = workspace.members.iter();
    let around = members.filter(|member| path.starts_with(member));
    let innermost = around.max_by_key(|member| member.components().count());
    innermost.unwrap_or(&workspace.path).clone()
}

pub fn resolve_index_target(
    user_dir: Option<PathBuf>,
    pwd: &std::path::Path,
) -> Result<ResolvedIndexTarget, IndexTargetResolveError> {
    let requested_path =
        resolve_target_dir(user_dir, pwd).map_err(IndexTargetResolveError::Resolution)?;
    let local_manifest = requested_path.join("Cargo.toml");

    if local_manifest.is_file() {
        let manifest = try_parse_manifest(&requested_path, ManifestKind::Crate).map_err(|err| {
            IndexTargetResolveError::WorkspaceDiscovery(format!(
                "Failed to read Cargo manifest at '{}': {}",
                local_manifest.display(),
                err
            ))
        })?;

        if let Some(workspace) = manifest.workspace {
            let focused_root = member_at(&requested_path, &workspace);
            return Ok(ResolvedIndexTarget {
                requested_path,
                focused_root,
                workspace_root: workspace.path,
                member_roots: workspace.members,
                kind: IndexTargetKind::Workspace,
            });
        }

        return Ok(ResolvedIndexTarget {
            requested_path: requested_path.clone(),
            focused_root: requested_path.clone(),
            workspace_root: requested_path.clone(),
            member_roots: vec![requested_path.clone()],
            kind: IndexTargetKind::Crate,
        });
    }

    match locate_workspace_manifest(&requested_path) {
        Ok((_manifest_path, metadata)) => {
            let workspace = metadata.workspace.ok_or_else(|| {
                IndexTargetResolveError::WorkspaceDiscovery(format!(
                    "Workspace discovery for '{}' succeeded but did not yield a `[workspace]` section.",
                    requested_path.display()
                ))
            })?;
            let focused_root = member_at(&requested_path, &workspace);
            Ok(ResolvedIndexTarget {
                requested_path,
                focused_root,
                workspace_root: workspace.path,
                member_roots: workspace.members,
                kind: IndexTargetKind::Workspace,
            })
        }
        Err(syn_parser::discovery::DiscoveryError::WorkspaceManifestNotFound { .. }) => {
            Err(IndexTargetResolveError::NoCrateOrWorkspace { requested_path })
        }
        Err(err) => Err(IndexTargetResolveError::WorkspaceDiscovery(format!(
            "Failed to locate a workspace manifest above '{}': {}",
            requested_path.display(),
            err
        ))),
    }
}

/// Returns the directory to process, resolving relative paths and canonicalizing them.
/// Priority:
/// 1. Path supplied by the caller
/// 2. `$PWD` (current working directory)
///
/// # Examples
///
/// ```no_run
/// use std::path::PathBuf;
/// use std::env;
/// use std::fs;
///
/// // When user provides a path, it should be returned
/// let user_path = env::current_dir().unwrap();
/// let pwd = env::current_dir().unwrap();
/// let result = ploke_tui::parser::resolve_target_dir(Some(user_path.clone()), &pwd);
/// assert_eq!(result.unwrap(), fs::canonicalize(user_path).unwrap());
///
/// // When no path is provided, it should return pwd (current directory)
/// let current_dir = env::current_dir().unwrap();
/// let pwd = env::current_dir().unwrap();
/// let result = ploke_tui::parser::resolve_target_dir(None, &pwd);
/// assert_eq!(result.unwrap(), fs::canonicalize(current_dir).unwrap());
/// ```
#[instrument(fields(user_dir), err)]
pub fn resolve_target_dir(
    user_dir: Option<PathBuf>,
    pwd: &std::path::Path,
) -> Result<PathBuf, SynParserError> {
    let target_dir = match user_dir {
        Some(p) => p,
        None => pwd.to_path_buf(),
    };
    let abs_target = if target_dir.is_absolute() {
        target_dir
    } else {
        pwd.join(target_dir)
    };
    let policy = PathPolicy::new(vec![abs_target.clone()]);
    let normalized = normalize_target_path(&abs_target, &policy).map_err(|err| {
        SynParserError::InternalState(format!("Failed to normalize target path: {err}"))
    })?;
    Ok(normalized)
}

pub fn run_parse(
    db: Arc<Database>,
    target_dir: Option<PathBuf>,
    pwd: &std::path::Path,
) -> Result<Vec<CrateChange>, SynParserError> {
    let resolved = resolve_index_target(target_dir, pwd)
        .map_err(|err| SynParserError::InternalState(err.to_string()))?;
    run_parse_resolved(db, &resolved)
}

/// Fails if a member of a workspace cannot be read, and then stores none of them.
#[instrument(skip(db), fields(target = %resolved.requested_path.display(), kind = ?resolved.kind))]
pub fn run_parse_resolved(
    db: Arc<Database>,
    resolved: &ResolvedIndexTarget,
) -> Result<Vec<CrateChange>, SynParserError> {
    match resolved.kind {
        IndexTargetKind::Crate => store_focused_crate(&db, &KnownPackages::default(), resolved),
        IndexTargetKind::Workspace => {
            store_workspace(&db, parse_workspace(&resolved.workspace_root, None)?)
        }
    }
}

/// What came of indexing the members of a target.
pub struct IndexedMembers {
    pub changes: Vec<CrateChange>,
    /// The folders of the members that the database has.
    pub stored: Vec<PathBuf>,
    pub failed: Vec<FailedMember>,
}

/// Like [`run_parse_resolved`], but stores the members of a workspace that can be read, and gives back the others. What
/// the database had of those stays. Fails if no member can be read. `known`: what earlier scans have read of the packages
/// that these depend on.
#[instrument(skip(db, known), fields(target = %resolved.requested_path.display(), kind = ?resolved.kind))]
pub fn run_parse_members(
    db: Arc<Database>,
    known: &KnownPackages,
    resolved: &ResolvedIndexTarget,
) -> Result<IndexedMembers, SynParserError> {
    match resolved.kind {
        IndexTargetKind::Crate => Ok(IndexedMembers {
            changes: store_focused_crate(&db, known, resolved)?,
            stored: resolved.member_roots.clone(),
            failed: Vec::new(),
        }),
        IndexTargetKind::Workspace => {
            let config = ParseWorkspaceConfig::default();
            let ParsedMembers { mut parsed, failed } =
                parse_members(&resolved.workspace_root, &config, known)?;
            if parsed.crates.is_empty() && !failed.is_empty() {
                let errors = failed.into_iter().map(|member| member.error);
                return Err(SynParserError::MultipleErrors(errors.collect()));
            }
            // One that was never stored is not a member that is loaded, and a saved database that says so is refused.
            let rows = db.list_crate_context_rows();
            let rows = rows.map_err(|err| SynParserError::InternalState(err.to_string()))?;
            parsed.workspace.members.retain(|member| {
                let has_failed = failed.iter().any(|other| other.root == *member);
                !has_failed || rows.iter().any(|row| *member == *row.root_path)
            });
            Ok(IndexedMembers {
                stored: parsed.workspace.members.clone(),
                changes: store_workspace(&db, parsed)?,
                failed,
            })
        }
    }
}

fn store_focused_crate(
    db: &Database,
    known: &KnownPackages,
    resolved: &ResolvedIndexTarget,
) -> Result<Vec<CrateChange>, SynParserError> {
    let change = parse_and_store_crate(db, known, &resolved.focused_root);
    let change = change.map_err(|err| match err {
        StoreCrateError::Parse(err) => err,
        StoreCrateError::Store(_) => SynParserError::InternalState(err.to_string()),
    })?;
    Ok(vec![change])
}

fn store_workspace(
    db: &Database,
    parsed: ParsedWorkspace,
) -> Result<Vec<CrateChange>, SynParserError> {
    db.store_workspace(parsed).map_err(|err| {
        SynParserError::InternalState(format!("Failed to transform parsed workspace: {err}"))
    })
}

fn compilation_union_ingest_enabled() -> bool {
    std::env::var("PLOKE_COMPILATION_UNION")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

/// Why a crate could not be brought up to date.
#[derive(Debug, thiserror::Error)]
pub enum StoreCrateError {
    #[error(transparent)]
    Parse(#[from] SynParserError),
    #[error("Failed to store the parsed crate: {0}")]
    Store(#[from] TransformError),
}

/// Parses the crate at `root` and makes the rows of the database equal to it.
pub fn parse_and_store_crate(
    db: &Database,
    known: &KnownPackages,
    root: &Path,
) -> Result<CrateChange, StoreCrateError> {
    if compilation_union_ingest_enabled() {
        let mut parser_output = try_run_phases_union_for_crate_with_dimensions(
            root,
            &CompilationUnitDimensionRequest::from_env_or_default(),
        )?;
        let graphs = parser_output
            .extract_parsed_graphs_for_masks()
            .ok_or_else(|| {
                SynParserError::InternalState("Missing parsed graphs for CU masks".to_string())
            })?;
        let compilation_units = parser_output.extract_compilation_units();
        Ok(db.store_crate_with_units(graphs, compilation_units)?)
    } else {
        let mut parser_output = parse_crate_with_packages(root, known)?;
        let merged = parser_output.extract_merged_graph().ok_or_else(|| {
            SynParserError::InternalState("Missing parsed code graph".to_string())
        })?;
        let trees = parser_output.extract_module_trees();
        Ok(db.store_crate(merged, &trees)?)
    }
}

/// Whether the database holds the crate at `root` as its files are now. Reads the files but does not
/// parse them.
pub fn is_crate_current(db: &Database, root: &Path) -> Result<bool, ploke_error::Error> {
    let root = root.to_path_buf();
    let found = match run_discovery_phase(None, std::slice::from_ref(&root)) {
        Ok(found) => found,
        Err(error) => {
            // Whoever parses the crate next gets this error.
            tracing::warn!("cannot read the package at {}: {error}", root.display());
            return Ok(false);
        }
    };
    let Some(context) = found.get_crate_context(&root) else {
        return Ok(false);
    };
    Ok(db.is_crate_current(context)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ploke_test_utils::workspace_root;
    use std::path::PathBuf;
    use tempfile::tempdir;

    #[test]
    fn test_resolve_target_dir_with_user_path() {
        let dir = tempdir().unwrap();
        let expected_path = std::fs::canonicalize(dir.path()).unwrap();
        let pwd = env::current_dir().unwrap();
        let result = resolve_target_dir(Some(dir.path().to_path_buf()), &pwd);
        assert_eq!(result.unwrap(), expected_path);
    }

    #[test]
    fn test_resolve_target_dir_without_user_path() {
        let expected_path = std::fs::canonicalize(env::current_dir().unwrap()).unwrap();
        let pwd = env::current_dir().unwrap();
        let result = resolve_target_dir(None, &pwd);
        assert_eq!(result.unwrap(), expected_path);
    }

    #[test]
    fn test_resolve_target_dir_with_empty_path() {
        let expected_path = std::fs::canonicalize(env::current_dir().unwrap()).unwrap();
        let pwd = env::current_dir().unwrap();
        let result = resolve_target_dir(Some(PathBuf::new()), &pwd);
        assert_eq!(result.unwrap(), expected_path);
    }

    #[test]
    fn resolve_index_target_prefers_crate_root_when_pwd_is_crate_root() {
        let crate_root = workspace_root().join("tests/fixture_workspace/ws_fixture_01/member_root");
        let pwd = env::current_dir().unwrap();

        let resolved =
            resolve_index_target(Some(crate_root.clone()), &pwd).expect("resolve crate root");

        assert_eq!(resolved.kind, IndexTargetKind::Crate);
        assert_eq!(resolved.focused_root, crate_root);
        assert_eq!(resolved.workspace_root, resolved.focused_root);
        assert_eq!(resolved.member_roots, vec![resolved.focused_root]);
    }

    #[test]
    fn resolve_index_target_finds_workspace_when_pwd_is_not_crate_root() {
        let nested_src =
            workspace_root().join("tests/fixture_workspace/ws_fixture_01/nested/member_nested/src");
        let fixture_workspace_root = workspace_root().join("tests/fixture_workspace/ws_fixture_01");
        let pwd = env::current_dir().unwrap();

        let resolved = resolve_index_target(Some(nested_src), &pwd)
            .expect("resolve ancestor workspace from src");

        assert_eq!(resolved.kind, IndexTargetKind::Workspace);
        assert_eq!(resolved.workspace_root, fixture_workspace_root);
        assert_eq!(
            resolved.member_roots,
            vec![
                fixture_workspace_root.join("member_root"),
                fixture_workspace_root.join("nested/member_nested"),
            ]
        );
    }

    #[test]
    fn a_path_in_no_member_names_no_member() {
        let root = workspace_root().join("tests/fixture_workspace/ws_fixture_01");
        let pwd = env::current_dir().unwrap();
        let focused = |path: PathBuf| {
            let resolved = resolve_index_target(Some(path), &pwd).expect("resolve target");
            assert_eq!(resolved.member_roots.len(), 2);
            resolved.focused_root
        };

        assert_eq!(focused(root.clone()), root);
        let nested = root.join("nested/member_nested");
        assert_eq!(focused(nested.join("src")), nested);
    }

    #[test]
    fn resolve_index_target_reports_missing_crate_or_workspace() {
        let dir = tempdir().unwrap();
        let target = dir.path().join("not_a_cargo_target");
        std::fs::create_dir_all(&target).unwrap();
        let pwd = env::current_dir().unwrap();

        let err =
            resolve_index_target(Some(target.clone()), &pwd).expect_err("missing target error");

        match err {
            IndexTargetResolveError::NoCrateOrWorkspace { requested_path } => {
                assert_eq!(requested_path, std::fs::canonicalize(target).unwrap());
            }
            other => panic!("unexpected error: {other}"),
        }
    }
}
