use std::{
    env, fmt,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::Arc,
};

use ploke_core::panics::panic_text;
use ploke_db::{Database, StoreCrateError, StoredMembers};
use ploke_io::path_policy::{PathPolicy, normalize_target_path};
use ploke_transform::transform::CrateChange;
use syn_parser::{
    KnownPackages, ManifestKind, ParseWorkspaceConfig,
    compilation_unit::CompilationUnitDimensionRequest,
    discovery::discover_with_packages,
    discovery::workspace::{
        WorkspaceMetadataSection, locate_workspace_manifest, try_parse_manifest,
    },
    error::SynParserError,
    parse_crate_with_packages, parse_union_with_packages, parse_workspace_with_packages,
    resolve::module_tree::PathNormalize,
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

/// The file in the folder of a package that makes a test panic. It has the stage at which: `parse`, `store` or `index`.
#[cfg(test)]
pub(crate) const PLANTED: &str = "planted_panic";

#[cfg(test)]
pub(crate) fn planted_panic(root: &Path, stage: &str) {
    if std::fs::read_to_string(root.join(PLANTED)).is_ok_and(|planted| planted == stage) {
        panic!("planted: {stage}");
    }
}

/// Like [`run_parse_with_packages`], without earlier scans.
pub fn run_parse_resolved(
    db: Arc<Database>,
    resolved: &ResolvedIndexTarget,
) -> Result<Vec<CrateChange>, SynParserError> {
    run_parse_with_packages(db, &KnownPackages::default(), resolved)
}

/// `known`: what earlier scans have read of the packages that these depend on.
#[instrument(skip(db, known), fields(target = %resolved.requested_path.display(), kind = ?resolved.kind))]
pub fn run_parse_with_packages(
    db: Arc<Database>,
    known: &KnownPackages,
    resolved: &ResolvedIndexTarget,
) -> Result<Vec<CrateChange>, SynParserError> {
    or_panic(&resolved.workspace_root, || {
        parse_target(&db, known, resolved)
    })
}

fn parse_target(
    db: &Database,
    known: &KnownPackages,
    resolved: &ResolvedIndexTarget,
) -> Result<Vec<CrateChange>, SynParserError> {
    use syn_parser::utils::LogStyle;

    tracing::info!(
        "{}: run the parser on {} ({:?})",
        "Parse".log_step(),
        resolved.requested_path.display(),
        resolved.kind
    );

    let changes = match resolved.kind {
        IndexTargetKind::Crate => {
            let failed = |err| match err {
                StoreCrateError::Parse(err) => err,
                StoreCrateError::Store(_) => SynParserError::InternalState(err.to_string()),
            };
            let stored = parse_and_store_crate(db, known, &resolved.focused_root);
            let stored = stored.map_err(failed)?;
            for (root, err) in &stored.unread {
                tracing::warn!("{} stays as it was stored: {err}", root.display());
            }
            let packages = stored.packages.into_iter();
            let changes = packages.map(|(_, change)| change.map_err(failed));
            changes.collect::<Result<_, _>>()?
        }
        IndexTargetKind::Workspace => {
            let mut parsed_workspace = parse_workspace_with_packages(
                &resolved.workspace_root,
                &ParseWorkspaceConfig::default(),
                known,
            )?;
            let graphs = parsed_workspace.crates.iter_mut();
            let graphs = graphs.filter_map(|one| one.parser_output.merged_graph.as_mut());
            let mut graphs: Vec<_> = graphs.collect();
            let members = graphs.iter().filter_map(|one| one.crate_context.as_ref());
            let members = members.map(|one| one.root_path.normalize()).collect();
            let mut scan = known.scan_records(members);
            for graph in &mut graphs {
                scan.add_to(graph)?;
            }
            drop(scan);
            db.store_workspace(parsed_workspace).map_err(|err| {
                SynParserError::InternalState(format!(
                    "Failed to transform parsed workspace: {err}"
                ))
            })?
        }
    };

    tracing::info!(
        "{}: Parsing and Database Transform Complete",
        "Setup".log_step()
    );
    Ok(changes)
}

fn compilation_union_ingest_enabled() -> bool {
    std::env::var("PLOKE_COMPILATION_UNION")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

/// Runs `read` in a thread of its own and waits for it, so that other tasks go on. It can take many seconds, the first time also
/// those for the record of the standard library. Not with `spawn_blocking`: ploke would not close before that is done.
pub(crate) async fn read_apart<T: Send + 'static>(read: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, answer) = tokio::sync::oneshot::channel();
    let span = tracing::Span::current();
    let thread = std::thread::spawn(move || {
        let found = span.in_scope(read);
        let _ = done.send(found);
    });
    match answer.await {
        Ok(found) => found,
        Err(_) => match thread.join() {
            Err(panic) => std::panic::resume_unwind(panic),
            Ok(()) => unreachable!("it sends what it has found"),
        },
    }
}

/// Brings the crate at `root` up to date with its files, and with it the loaded ones that see its change.
pub fn parse_and_store_crate(
    db: &Database,
    known: &KnownPackages,
    root: &Path,
) -> Result<StoredMembers, StoreCrateError> {
    or_panic(root, || parse_and_store(db, known, root))
}

/// What `read` returns, or an error if it panics. `root` is where it reads.
fn or_panic<T, E: From<SynParserError>>(
    root: &Path,
    read: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    catch_unwind(AssertUnwindSafe(read)).unwrap_or_else(|payload| {
        let error = format!(
            "Parser invariant panic while reading {}: {}",
            root.display(),
            panic_text(&*payload)
        );
        Err(SynParserError::InternalState(error).into())
    })
}

fn parse_and_store(
    db: &Database,
    known: &KnownPackages,
    root: &Path,
) -> Result<StoredMembers, StoreCrateError> {
    if compilation_union_ingest_enabled() {
        let mut parser_output = parse_union_with_packages(
            root,
            &CompilationUnitDimensionRequest::from_env_or_default(),
            known,
        )?;
        let graphs = parser_output
            .extract_parsed_graphs_for_masks()
            .ok_or_else(|| {
                SynParserError::InternalState("Missing parsed graphs for CU masks".to_string())
            })?;
        let compilation_units = parser_output.extract_compilation_units();
        let change = db.store_crate_with_units(graphs, compilation_units)?;
        Ok(StoredMembers {
            packages: vec![(root.to_path_buf(), Ok(change))],
            unread: Vec::new(),
        })
    } else {
        // Each by itself, so that a panic for one does not lose what is stored of the others.
        let read = |root: &Path| {
            or_panic(root, || {
                #[cfg(test)]
                planted_panic(root, "parse");
                let parsed = parse_crate_with_packages(root, known);
                #[cfg(test)]
                planted_panic(root, "store");
                parsed
            })
        };
        Ok(db.store_member(root, known, &read)?)
    }
}

/// Whether the database holds the crate at `root` as its files are now. Reads the files but does not
/// parse them. `known`: as for [`parse_and_store_crate`].
pub fn is_crate_current(
    db: &Database,
    known: &KnownPackages,
    root: &Path,
) -> Result<bool, ploke_error::Error> {
    let root = root.to_path_buf();
    let found = match discover_with_packages(&root, known) {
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
    Ok(db.is_crate_current(context, known)?)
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
