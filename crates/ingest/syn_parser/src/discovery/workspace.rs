use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use cargo_toml::{Dependency, Manifest, Workspace};
use glob::glob;
use itertools::Itertools;
use serde::{Deserialize, Serialize};

use crate::discovery::DiscoveryError;
use crate::discovery::ManifestCtx;
use crate::discovery::ManifestKind;
use crate::discovery::WithDiscoveryManifestCargoToml;
use crate::discovery::WithDiscoveryManifestRead;
use crate::resolve::module_tree::PathNormalize;

/// Partial view of a manifest that may or may not declare workspace metadata. `workspace = None`
/// signals that the inspected manifest isn't a workspace boundary.
#[derive(Deserialize, Debug, Clone, Serialize)]
pub struct WorkspaceManifestMetadata {
    pub workspace: Option<WorkspaceMetadataSection>,
}

/// Captures the `[workspace]` table when parsing ancestor manifests.
#[derive(Deserialize, Debug, Clone, Serialize)]
pub struct WorkspaceMetadataSection {
    #[serde(skip)]
    pub path: PathBuf,
    pub exclude: Option<Vec<PathBuf>>,
    pub resolver: Option<String>,
    /// All packages that Cargo counts as members, sorted: more than the manifest lists under `members`.
    pub members: Vec<PathBuf>,
    pub package: Option<WorkspacePackageMetadata>,
}

impl WorkspaceMetadataSection {
    pub fn package_version(&self) -> Option<&str> {
        self.package
            .as_ref()
            .and_then(WorkspacePackageMetadata::version)
    }
}

/// Captures the `[workspace.package]` metadata that may hold the shared version.
#[derive(Deserialize, Debug, Clone, Serialize)]
pub struct WorkspacePackageMetadata {
    version: Option<String>,
}

impl WorkspacePackageMetadata {
    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }
}

/// Resolve a workspace-inherited version by loading the nearest ancestor workspace manifest.
///
/// # Success
/// Returns the `workspace.package.version` string discovered at or above `crate_root`.
///
/// # Errors
/// * [`DiscoveryError::WorkspacePackageVersionMissing`] when the workspace manifest lacks a version.
/// * Any error bubbled up from [`locate_workspace_manifest`].
///
/// # Examples
/// Create a miniature workspace layout in a temporary directory to prove that inheritance works:
/// ```
/// use syn_parser::discovery::resolve_workspace_version;
/// use tempfile::tempdir;
/// use std::fs;
///
/// let tmp = tempdir().unwrap();
/// let ws_root = tmp.path();
/// fs::create_dir_all(ws_root.join("member/src")).unwrap();
/// fs::write(
///     ws_root.join("Cargo.toml"),
///     r#"[workspace]
/// members = ["member"]
///
/// [workspace.package]
/// version = "7.8.9"
/// "#,
/// ).unwrap();
/// fs::write(
///     ws_root.join("member/Cargo.toml"),
///     r#"[package]
/// name = "member"
/// version.workspace = true
/// edition = "2021"
/// "#,
/// ).unwrap();
///
/// let member_root = ws_root.join("member");
/// let version = resolve_workspace_version(&member_root).unwrap();
/// assert_eq!(version, "7.8.9");
/// ```
pub fn resolve_workspace_version(crate_root: &Path) -> Result<String, DiscoveryError> {
    // Only the version is wanted, so it does not look for the members.
    let (workspace_manifest_path, manifest) = nearest_workspace_manifest(crate_root)?;

    manifest
        .workspace
        .and_then(|workspace| workspace.package)
        .and_then(|package| package.version)
        .ok_or_else(|| DiscoveryError::WorkspacePackageVersionMissing {
            crate_path: crate_root.to_path_buf(),
            manifest_path: workspace_manifest_path.clone(),
        })
}

/// Search upwards from the crate root until a `[workspace]` manifest is found.
///
/// # Success
/// Returns the manifest path and parsed metadata for the nearest ancestor that declares a
/// `[workspace]` table, including the crate's own manifest.
///
/// # Errors
/// * [`DiscoveryError::ManifestRead`] on IO failures.
/// * [`DiscoveryError::ManifestParse`] on TOML parse failures.
/// * [`DiscoveryError::WorkspaceManifestNotFound`] if no workspace manifests exist up to filesystem root.
///
/// # Examples
/// Demonstrate the missing-workspace error using a throwaway project tree:
/// ```
/// use syn_parser::discovery::{locate_workspace_manifest, DiscoveryError};
/// use tempfile::tempdir;
/// use std::fs;
///
/// let tmp = tempdir().unwrap();
/// let crate_root = tmp.path().join("solo");
/// fs::create_dir_all(crate_root.join("src")).unwrap();
/// fs::write(
///     crate_root.join("Cargo.toml"),
///     r#"[package]
/// name = "solo"
/// version.workspace = true
/// edition = "2021"
/// "#,
/// ).unwrap();
///
/// let err = locate_workspace_manifest(&crate_root).unwrap_err();
/// assert!(matches!(err, DiscoveryError::WorkspaceManifestNotFound { .. }));
/// ```
pub fn locate_workspace_manifest(
    crate_root: &Path,
) -> Result<(PathBuf, WorkspaceManifestMetadata), DiscoveryError> {
    let (path, manifest) = nearest_workspace_manifest(crate_root)?;
    let root = path.parent().unwrap_or(crate_root);
    let metadata = WorkspaceManifestMetadata::new(root, &manifest)?;
    Ok((path, metadata))
}

/// The folder of the workspace that Cargo builds a package in, which has the `Cargo.lock`. The package itself if it
/// is in none. A lock file in the folder of a member does not count, and neither does one above a package that its
/// workspace excludes.
pub(crate) fn workspace_folder(package: &Path) -> PathBuf {
    let manifest_in = |folder: &Path| read_manifest(folder, ManifestKind::AncestorWorkspace);
    let own = manifest_in(package).ok().and_then(|own| own.package);
    if let Some(named) = own.and_then(|own| own.workspace) {
        return package.join(named).normalize();
    }
    let has_it = |folder: &&Path| {
        let manifest = folder
            .join("Cargo.toml")
            .is_file()
            .then(|| manifest_in(folder));
        let Some(Ok(Some(workspace))) = manifest.map(|found| found.map(|found| found.workspace))
        else {
            return false;
        };
        *folder == package || !excludes(folder, &workspace, package)
    };
    let found = package.ancestors().find(has_it);
    found.unwrap_or(package).to_path_buf()
}

/// Whether `exclude` leaves a package out. What `members` lists too stays in.
fn excludes(root: &Path, workspace: &Workspace, package: &Path) -> bool {
    let lists = |folders: &[String]| {
        let mut folders = folders.iter().map(|folder| root.join(folder).normalize());
        folders.any(|folder| package.starts_with(folder))
    };
    lists(&workspace.exclude) && !lists(&workspace.members)
}

fn nearest_workspace_manifest(crate_root: &Path) -> Result<(PathBuf, Manifest), DiscoveryError> {
    let mut current_dir = Some(crate_root);
    let target_crate_path = crate_root.to_path_buf();

    while let Some(dir) = current_dir {
        let candidate_manifest = dir.join("Cargo.toml");
        if !candidate_manifest.is_file() {
            current_dir = dir.parent();
            continue;
        }

        let manifest = read_manifest(dir, ManifestKind::AncestorWorkspace)
            .map_err(|e| for_crate(e, &target_crate_path))?;

        if manifest.workspace.is_some() {
            return Ok((candidate_manifest, manifest));
        }

        current_dir = dir.parent();
    }

    Err(DiscoveryError::WorkspaceManifestNotFound {
        crate_path: target_crate_path,
    })
}

/// Parse `target_dir/Cargo.toml` into [`WorkspaceManifestMetadata`] using [`cargo_toml::Manifest`].
///
/// Parsing uses [`Manifest::from_str`] (not [`Manifest::from_path`]) so workspace discovery can
/// read `[workspace]` without requiring Cargo’s manifest completion (e.g. when walking ancestors
/// past crates that use workspace inheritance).
///
/// `kind` classifies the manifest for diagnostics ([`DiscoveryError::ManifestRead`] /
/// [`DiscoveryError::ManifestParse`]). Callers walking from a crate toward the filesystem root
/// should use [`ManifestKind::AncestorWorkspace`]; workspace roots (e.g. [`crate::parse_workspace`])
/// use [`ManifestKind::WorkspaceRoot`]; a crate directory’s own manifest uses [`ManifestKind::Crate`].
pub fn try_parse_manifest(
    target_dir: &Path,
    kind: ManifestKind,
) -> Result<WorkspaceManifestMetadata, DiscoveryError> {
    let manifest = read_manifest(target_dir, kind)?;
    let metadata = WorkspaceManifestMetadata::new(target_dir, &manifest)?;
    // Cargo looks at them only in the folder of the workspace.
    if let (ManifestKind::WorkspaceRoot, Some(workspace), Some(found)) =
        (kind, &manifest.workspace, &metadata.workspace)
    {
        check_default_members(&target_dir.normalize(), workspace, &found.members)?;
    }
    Ok(metadata)
}

/// Each package that `default-members` names has to be a member, or one that `members` lists and `exclude` leaves out.
fn check_default_members(
    root: &Path,
    workspace: &Workspace,
    members: &[PathBuf],
) -> Result<(), DiscoveryError> {
    for pattern in &workspace.default_members {
        for folder in listed_folders(root, std::slice::from_ref(pattern))? {
            let package = folder.normalize();
            if members.contains(&package) {
                continue;
            }
            let is_left_out = excludes(root, workspace, &package)
                && listed_folders(root, &workspace.members)?.contains(&package);
            if !is_left_out {
                return Err(DiscoveryError::DefaultMember {
                    workspace_path: root.to_path_buf(),
                    pattern: pattern.clone(),
                    package,
                });
            }
        }
    }
    Ok(())
}

fn read_manifest(target_dir: &Path, kind: ManifestKind) -> Result<Manifest, DiscoveryError> {
    let candidate_manifest = target_dir.join("Cargo.toml");
    let ctx = ManifestCtx {
        kind,
        manifest_path: candidate_manifest.clone(),
        crate_path: None,
        content: None,
    };
    // Use `from_str` without `complete_from_path` so ancestor walks can inspect manifests that
    // declare `package.version.workspace = true` even when no workspace root exists yet (matches
    // the legacy `toml::from_str` behavior for [`WorkspaceManifestMetadata`]).
    let content = fs::read_to_string(&candidate_manifest)
        .with_discovery_err(ctx.clone())
        .for_read()?;
    Manifest::from_str(&content)
        .with_discovery_err(ctx.with_content(&content))
        .for_cargo_toml()
}

impl WorkspaceManifestMetadata {
    fn new(root: &Path, manifest: &Manifest) -> Result<Self, DiscoveryError> {
        let Some(workspace) = &manifest.workspace else {
            return Ok(Self { workspace: None });
        };
        let section = WorkspaceMetadataSection {
            path: root.to_path_buf(),
            exclude: (!workspace.exclude.is_empty())
                .then(|| workspace.exclude.iter().map(|e| root.join(e)).collect()),
            resolver: workspace.resolver.map(|r| r.to_string()),
            members: member_roots(root, manifest.package.is_some(), workspace)?,
            package: workspace
                .package
                .as_ref()
                .map(|p| WorkspacePackageMetadata {
                    version: p.version.clone(),
                }),
        };
        Ok(Self {
            workspace: Some(section),
        })
    }
}

/// The folders of the packages that Cargo counts as members: the package in the workspace's own manifest,
/// those that `members` lists, and each package that one of these has as a path dependency, if it is inside
/// the workspace folder or names this workspace. `exclude` leaves out what is below a folder, unless
/// `members` lists that too.
fn member_roots(
    root: &Path,
    has_package: bool,
    workspace: &Workspace,
) -> Result<Vec<PathBuf>, DiscoveryError> {
    let root = &root.normalize();
    let listed = listed_folders(root, &workspace.members)?
        .into_iter()
        .chain(has_package.then(|| root.to_path_buf()));
    let mut open: Vec<_> = listed.map(|path| (path.normalize(), None)).collect();
    let mut found = BTreeSet::new();
    while let Some((package, user)) = open.pop() {
        if excludes(root, workspace, &package) || found.contains(&package) {
            continue;
        }
        let manifest =
            read_manifest(&package, ManifestKind::Crate).map_err(|e| for_crate(e, &package))?;
        let names_root = || {
            let named = manifest.package.as_ref()?.workspace.as_ref()?;
            Some(package.join(named).normalize() == *root)
        };
        if user.is_some() && !package.starts_with(root) && names_root() != Some(true) {
            continue;
        }
        let used = path_dependencies(&package, &manifest, root, workspace);
        open.extend(used.into_iter().map(|path| (path, Some(package.clone()))));
        found.insert(package);
    }
    Ok(found.into_iter().collect())
}

/// The folders that the patterns of `members` lead to, as Cargo finds them (`members_paths` in its `workspace.rs`).
/// A pattern that finds nothing is taken as the name of a folder, so that the missing manifest is told. One that finds
/// only files gives no member.
fn listed_folders(root: &Path, patterns: &[String]) -> Result<Vec<PathBuf>, DiscoveryError> {
    let mut folders = Vec::new();
    for pattern in patterns {
        let whole = root.join(pattern);
        let refused = |message: String| DiscoveryError::MemberPattern {
            workspace_path: root.to_path_buf(),
            pattern: pattern.clone(),
            message,
        };
        let text = whole
            .to_str()
            .ok_or_else(|| refused("the path is not UTF-8".to_string()))?;
        let found = glob(text)
            .map_err(|e| refused(e.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| refused(e.to_string()))?;
        if found.is_empty() {
            folders.push(whole);
        } else {
            folders.extend(found.into_iter().filter(|path| path.is_dir()));
        }
    }
    Ok(folders)
}

/// The folders of the packages that `manifest` names by path, in any of its dependency tables.
fn path_dependencies(
    package: &Path,
    manifest: &Manifest,
    root: &Path,
    workspace: &Workspace,
) -> Vec<PathBuf> {
    let targets = manifest.target.values();
    targets
        .flat_map(|t| [&t.dependencies, &t.dev_dependencies, &t.build_dependencies])
        .chain([
            &manifest.dependencies,
            &manifest.dev_dependencies,
            &manifest.build_dependencies,
        ])
        .flatten()
        .filter_map(|(name, dependency)| match dependency {
            Dependency::Inherited(_) => {
                let shared = workspace.dependencies.get(name)?.detail()?;
                Some(root.join(shared.path.as_ref()?))
            }
            _ => Some(package.join(dependency.detail()?.path.as_ref()?)),
        })
        .map(|path| path.normalize())
        .collect()
}

/// Says for which package a manifest was read.
fn for_crate(mut error: DiscoveryError, package: &Path) -> DiscoveryError {
    if let DiscoveryError::ManifestRead { crate_path, .. }
    | DiscoveryError::ManifestParse { crate_path, .. } = &mut error
    {
        *crate_path = Some(package.to_path_buf());
    }
    error
}

#[derive(Clone, Debug, Default)]
pub struct WorkspaceMetaBuilder {
    exclude: Option<Vec<String>>,
    resolver: Option<String>,
    members: Option<Vec<String>>,
    package: Option<WorkspacePackageMetadata>,
    path: PathBuf,
    build_status: BuildStatus,
}

impl WorkspaceMetaBuilder {
    pub fn from_dir_path(fp: &Path) -> Result<Self, DiscoveryError> {
        let cargo_toml_path = fp.join("Cargo.toml");
        Self::from_toml_path(&cargo_toml_path)
    }

    pub fn from_toml_path(fp: &Path) -> Result<Self, DiscoveryError> {
        let ctx = ManifestCtx {
            kind: ManifestKind::WorkspaceRoot,
            manifest_path: fp.to_path_buf(),
            crate_path: None,
            content: None,
        };
        let cargo_content = fs::read_to_string(fp)
            .with_discovery_err(ctx.clone())
            .for_read()?;

        let manifest: Manifest = Manifest::from_str(&cargo_content)
            .with_discovery_err(ctx.with_content(&cargo_content))
            .for_cargo_toml()?;

        let path = fp.parent().ok_or_else(|| DiscoveryError::ParentNotFound {
            workspace_path: fp.to_path_buf(),
        })?;

        let Some(ws) = manifest.workspace else {
            return Ok(WorkspaceMetaBuilder {
                exclude: None,
                resolver: None,
                members: None,
                package: None,
                path: path.to_path_buf(),
                build_status: BuildStatus::Empty,
            });
        };

        let build_status = if !ws.members.is_empty() {
            BuildStatus::Ready
        } else {
            BuildStatus::Empty
        };

        Ok(WorkspaceMetaBuilder {
            exclude: if ws.exclude.is_empty() {
                None
            } else {
                Some(ws.exclude.clone())
            },
            resolver: ws.resolver.map(|r| r.to_string()),
            members: Some(ws.members.clone()),
            package: ws.package.as_ref().map(|p| WorkspacePackageMetadata {
                version: p.version.clone(),
            }),
            path: path.to_path_buf(),
            build_status,
        })
    }

    pub fn build(self) -> Result<WorkspaceMetadataSection, DiscoveryError> {
        let WorkspaceMetaBuilder {
            exclude,
            resolver,
            members,
            path,
            build_status,
            package,
        } = self;

        if build_status != BuildStatus::Ready {
            return Err(DiscoveryError::WorkspaceBuildNotReady {
                workspace_path: path.clone(),
                build_status: build_status.to_string(),
            });
        }
        let exclude_final: Option<Vec<PathBuf>> =
            exclude.map(|ex| ex.into_iter().map(|s| path.join(s)).collect_vec());
        let members_list = members.ok_or_else(|| DiscoveryError::WorkspaceMembersNone {
            workspace_path: path.clone(),
            build_status: build_status.to_string(),
        })?;
        if members_list.is_empty() {
            return Err(DiscoveryError::WorkspaceNoMembers {
                workspace_path: path.clone(),
                build_status: build_status.to_string(),
            });
        }

        let mut members_final = listed_folders(&path, &members_list)?;
        members_final.sort();
        members_final.dedup();

        Ok(WorkspaceMetadataSection {
            path,
            exclude: exclude_final,
            resolver,
            members: members_final,
            package,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Eq, Default)]
enum BuildStatus {
    #[default]
    Empty,
    Ready,
}

impl std::fmt::Display for BuildStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BuildStatus::Empty => write!(f, "Empty"),
            BuildStatus::Ready => write!(f, "Ready"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use ploke_common::workspace_root;
    use ploke_error::Error as PlokeError;
    use tempfile::tempdir;

    #[test]
    fn simple() -> Result<(), PlokeError> {
        let tmp = tempdir().unwrap();

        let workspace_root = tmp.path().join("test-workspace");
        let crate_root = workspace_root.join("solo");

        fs::create_dir_all(crate_root.join("src")).unwrap();
        fs::write(
            crate_root.join("Cargo.toml"),
            r#"[package]
name = "test-crate"
version = "0.1.0"
edition = "2021"
"#,
        )
        .unwrap();

        fs::write(
            workspace_root.join("Cargo.toml"),
            r#"[workspace]
members = [ "solo" ]
"#,
        )
        .unwrap();

        let (path, meta): (PathBuf, WorkspaceManifestMetadata) =
            locate_workspace_manifest(&crate_root)?;

        println!(
            "found workspace path: {}\nmetadata: {:#?}",
            path.display(),
            meta
        );
        Ok(())
    }

    #[test]
    fn nested() -> Result<(), PlokeError> {
        let tmp = tempdir().unwrap();

        let workspace_root = tmp.path().join("test-workspace");

        // --- solo crate setup ---
        let crate_root = workspace_root.join("solo");
        fs::create_dir_all(crate_root.join("src")).unwrap();
        fs::write(
            crate_root.join("Cargo.toml"),
            r#"[package]
name = "solo"
version = "0.1.0"
edition = "2021"
"#,
        )
        .unwrap();

        // --- nested/common crate setup ---
        let nested_dir = workspace_root.join("nested");

        let common_root = nested_dir.join("common");
        fs::create_dir_all(common_root.join("src")).unwrap();
        fs::write(
            common_root.join("Cargo.toml"),
            r#"[package]
name = "test-common"
version = "0.1.0"
edition = "2021"
"#,
        )
        .unwrap();

        // --- nested/deeper_nested/inner-crate crate setup ---
        let deeper_nested_dir = nested_dir.join("deeper_nested");

        let inner_root = deeper_nested_dir.join("inner-crate");
        fs::create_dir_all(inner_root.join("src")).unwrap();
        fs::write(
            inner_root.join("Cargo.toml"),
            r#"[package]
name = "inner-crate"
version = "0.1.0"
edition = "2021"
"#,
        )
        .unwrap();

        // --- workspace setup ---
        fs::write(
            workspace_root.join("Cargo.toml"),
            r#"[workspace]
members = [
    "solo",
    "nested/common",
    "nested/deeper_nested/inner-crate"
]"#,
        )
        .unwrap();

        let (path, meta): (PathBuf, WorkspaceManifestMetadata) =
            locate_workspace_manifest(&crate_root)?;
        eprintln!(
            "found workspace path: {}\nmetadata: {:#?}",
            path.display(),
            meta
        );

        let (path, meta): (PathBuf, WorkspaceManifestMetadata) =
            locate_workspace_manifest(&common_root)?;
        eprintln!(
            "found workspace path: {}\nmetadata: {:#?}",
            path.display(),
            meta
        );

        let (path, meta): (PathBuf, WorkspaceManifestMetadata) =
            locate_workspace_manifest(&inner_root)?;
        eprintln!(
            "found workspace path: {}\nmetadata: {:#?}",
            path.display(),
            meta
        );

        let workspace_builder = WorkspaceMetaBuilder::from_dir_path(&workspace_root)?;
        eprintln!("workspace_builder: {:#?}", workspace_builder);
        assert!(workspace_builder.members.is_some(), "expect Some members");

        let expected_members = ["solo", "nested/common", "nested/deeper_nested/inner-crate"];
        if let Some(member_list) = workspace_builder.members.as_ref() {
            for m in member_list {
                assert!(expected_members.contains(&m.as_str()));
            }
        }
        assert_eq!(BuildStatus::Ready, workspace_builder.build_status);

        let workspace_meta: WorkspaceMetadataSection = workspace_builder.build()?;
        println!("-- WorkspaceMetadataSection--\n{:#?}", workspace_meta);
        for m in workspace_meta.members {
            let has_expected = expected_members.iter().any(|exp| m.ends_with(exp));
            assert!(has_expected);
        }
        Ok(())
    }

    #[test]
    fn simple_self() -> Result<(), PlokeError> {
        let target_crate_root: PathBuf = workspace_root().join("ingest/syn_parser");
        let (path, meta): (PathBuf, WorkspaceManifestMetadata) =
            locate_workspace_manifest(&target_crate_root)?;
        println!(
            "found workspace path: {}\nmetadata: {:#?}",
            path.display(),
            meta
        );

        Ok(())
    }

    #[test]
    fn committed_workspace_fixture_locates_nested_members() -> Result<(), PlokeError> {
        let fixture_workspace_root = workspace_root().join("tests/fixture_workspace/ws_fixture_01");
        let nested_member_root = fixture_workspace_root.join("nested/member_nested");

        let (manifest_path, metadata) = locate_workspace_manifest(&nested_member_root)?;
        let workspace = metadata
            .workspace
            .expect("committed fixture should parse as a workspace");

        assert_eq!(manifest_path, fixture_workspace_root.join("Cargo.toml"));
        assert_eq!(workspace.path, fixture_workspace_root);
        assert_eq!(
            workspace.members,
            vec![
                workspace.path.join("member_root"),
                workspace.path.join("nested/member_nested"),
            ]
        );
        assert_eq!(workspace.package_version(), Some("0.2.0"));

        Ok(())
    }
}

#[cfg(test)]
mod members {
    use super::*;
    use tempfile::{TempDir, tempdir};

    /// Packages of `(folder, rest of the manifest)`.
    fn write(packages: &[(&str, &str)]) -> TempDir {
        let root = tempdir().unwrap();
        for (folder, rest) in packages {
            let name = folder.replace(['/', '.'], "_");
            let package = root.path().join("ws").join(folder);
            fs::create_dir_all(package.join("src")).unwrap();
            fs::write(package.join("src/lib.rs"), "").unwrap();
            let head = format!("[package]\nname = \"p{name}\"\nversion = \"0.1.0\"\n");
            fs::write(package.join("Cargo.toml"), head + *rest).unwrap();
        }
        root
    }

    fn found(root: &TempDir) -> Vec<String> {
        let path = root.path().join("ws");
        let manifest = try_parse_manifest(&path, ManifestKind::WorkspaceRoot).unwrap();
        folders(root, manifest.workspace.unwrap().members)
    }

    fn folders(root: &TempDir, paths: Vec<PathBuf>) -> Vec<String> {
        let inside = |path: PathBuf| path.strip_prefix(root.path()).unwrap().to_path_buf();
        let paths = paths.into_iter().map(inside);
        paths.map(|path| path.display().to_string()).collect()
    }

    fn cargo_metadata(root: &TempDir) -> std::process::Output {
        std::process::Command::new(env!("CARGO"))
            .args(["metadata", "--no-deps", "--offline", "--format-version=1"])
            .current_dir(root.path().join("ws"))
            .output()
            .unwrap()
    }

    /// What Cargo says about the same folder.
    fn cargo_members(root: &TempDir) -> Vec<String> {
        let output = cargo_metadata(root);
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{text}");
        let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let packages = json["packages"].as_array().unwrap().iter();
        let manifests = packages.map(|package| package["manifest_path"].as_str().unwrap());
        let mut paths: Vec<_> = manifests
            .map(|path| Path::new(path).parent().unwrap().to_path_buf())
            .collect();
        paths.sort();
        folders(root, paths)
    }

    fn check(packages: &[(&str, &str)], expected: &[&str]) {
        let root = write(packages);
        assert_eq!(found(&root), expected);
        assert_eq!(cargo_members(&root), expected, "Cargo's own answer");
    }

    #[test]
    fn package_of_the_workspace_manifest_is_a_member() {
        check(&[("", "[workspace]\n")], &["ws"]);
        check(
            &[
                ("", "[workspace]\nmembers = [\"a\"]\n"),
                ("a", ""),
                ("b", ""),
            ],
            &["ws", "ws/a"],
        );
        check(
            &[("", "[workspace]\nmembers = [\".\", \"./a\"]\n"), ("a", "")],
            &["ws", "ws/a"],
        );
    }

    #[test]
    fn globs_are_those_of_cargo() {
        let packages = |members| [("two", ""), ("lib/a/one", ""), ("", members)];
        let expected = ["ws", "ws/lib/a/one", "ws/two"];
        let stars = "[workspace]\nmembers = [\"lib/*/*e\", \"two\"]\n";
        check(&packages(stars), &expected);
        let others = "[workspace]\nmembers = [\"lib/a/o?e\", \"tw[a-z]\"]\n";
        check(&packages(others), &expected);
        let not = "[workspace]\nmembers = [\"lib/a/[!x]ne\", \"[!l]*o\"]\n";
        check(&packages(not), &expected);
        let twice = "[workspace]\nmembers = [\"lib/*/one\", \"l*/a/one\", \"./tw?\"]\n";
        check(&packages(twice), &expected);
    }

    #[test]
    fn two_stars_reach_any_depth() {
        check(
            &[
                ("", "[workspace]\nmembers = [\"crates/**/core\"]\n"),
                ("crates/core", ""),
                ("crates/a/core", ""),
                ("crates/a/b/core", ""),
                ("crates/a/other", ""),
            ],
            &[
                "ws",
                "ws/crates/a/b/core",
                "ws/crates/a/core",
                "ws/crates/core",
            ],
        );
    }

    #[test]
    fn pattern_that_leads_outside_is_followed() {
        let outside = "workspace = \"../ws\"\n";
        check(
            &[
                ("", "[workspace]\nmembers = [\"../side-*\"]\n"),
                ("../side-a", outside),
                ("../side-b", outside),
            ],
            &["side-a", "side-b", "ws"],
        );
    }

    /// `exclude` leaves out what a pattern finds, but is not a pattern itself.
    #[test]
    fn exclude_is_taken_as_written() {
        let packages = |manifest| [("", manifest), ("lib/old", ""), ("lib/new", "")];
        let folder = "[workspace]\nmembers = [\"l?b/*\"]\nexclude = [\"lib/old\"]\n";
        check(&packages(folder), &["ws", "ws/lib/new"]);
        let pattern = "[workspace]\nmembers = [\"l?b/*\"]\nexclude = [\"lib/o*\"]\n";
        check(&packages(pattern), &["ws", "ws/lib/new", "ws/lib/old"]);
    }

    /// They say what is built if nothing is named, not who is a member.
    #[test]
    fn default_members_add_no_member() {
        let manifest = "[workspace]\nmembers = [\"lib/*\"]\ndefault-members = [\"lib/n?w\"]\n";
        let packages = [("", manifest), ("lib/old", ""), ("lib/new", "")];
        check(&packages, &["ws", "ws/lib/new", "ws/lib/old"]);
    }

    /// One that `exclude` leaves out is allowed if `members` lists it.
    #[test]
    fn default_members_have_to_be_members() {
        fn packages(manifest: &str) -> [(&str, &str); 3] {
            [("", manifest), ("lib/old", ""), ("lib/new", "")]
        }
        let excluded = "[workspace]\nmembers = [\"lib/*\"]\nexclude = [\"lib/old\"]\ndefault-members = [\"lib/old\"]\n";
        check(&packages(excluded), &["ws", "ws/lib/new"]);
        for (default, named) in [
            ("lib/old", "lib/old"),
            ("lib/o?d", "lib/old"),
            ("lib/none", "lib/none"),
            ("lib/***", "lib/***"),
        ] {
            let manifest = format!(
                "[workspace]\nmembers = [\"lib/new\"]\nexclude = [\"lib/old\"]\ndefault-members = [\"lib/new\", \"{default}\"]\n"
            );
            let root = write(&packages(&manifest));
            assert!(!cargo_metadata(&root).status.success(), "Cargo takes it");
            let path = root.path().join("ws");
            let error = try_parse_manifest(&path, ManifestKind::WorkspaceRoot).unwrap_err();
            assert!(error.to_string().contains(named), "{default}: {error}");
            // For a member alone, Cargo does not look at them, and neither does ploke.
            locate_workspace_manifest(&path.join("lib/new")).unwrap();
        }
    }

    /// Files are passed over, and so is a pattern that finds only files.
    #[test]
    fn files_that_a_pattern_finds_are_no_members() {
        let root = write(&[
            ("", "[workspace]\nmembers = [\"lib/*\", \"notes/*\"]\n"),
            ("lib/a", ""),
        ]);
        fs::write(root.path().join("ws/lib/README.md"), "").unwrap();
        fs::create_dir(root.path().join("ws/notes")).unwrap();
        fs::write(root.path().join("ws/notes/today.md"), "").unwrap();
        assert_eq!(found(&root), ["ws", "ws/lib/a"]);
        assert_eq!(cargo_members(&root), ["ws", "ws/lib/a"]);
    }

    /// The error names the folder without a manifest, or the pattern.
    #[test]
    fn patterns_that_cargo_refuses_are_errors() {
        for (pattern, folder, named) in [
            ("lib/no*", "lib/a", "lib/no*/Cargo.toml"),
            ("lib/**/none", "lib/a", "lib/**/none/Cargo.toml"),
            ("lib/*", "lib/empty", "lib/empty/Cargo.toml"),
            ("lib/***", "lib/a", "lib/***"),
            ("lib/[a", "lib/a", "lib/[a"),
        ] {
            let manifest = format!("[workspace]\nmembers = [\"{pattern}\"]\n");
            let root = write(&[("", &manifest), ("lib/b", "")]);
            fs::create_dir_all(root.path().join("ws").join(folder)).unwrap();
            let output = cargo_metadata(&root);
            assert!(!output.status.success(), "Cargo takes {pattern}");
            let path = root.path().join("ws");
            let error = try_parse_manifest(&path, ManifestKind::WorkspaceRoot).unwrap_err();
            assert!(error.to_string().contains(named), "{pattern}: {error}");
        }
    }

    /// Cargo takes the spelling before the edition 2024.
    #[test]
    #[ignore = "`cargo_toml` does not read this spelling, so the member is missed without an error"]
    fn dev_dependencies_can_be_spelled_with_an_underscore() {
        let manifest = "[dev_dependencies]\npinner = { path = \"inner\" }\n[workspace]\n";
        check(&[("", manifest), ("inner", "")], &["ws", "ws/inner"]);
    }

    #[test]
    fn path_dependencies_inside_the_workspace_are_members() {
        check(
            &[
                (
                    "",
                    "[dependencies]\nplib_normal = { path = \"lib/normal\" }\n\
                     plib_shared = { workspace = true }\n\
                     [dev-dependencies]\nplib_dev = { path = \"lib/dev\" }\n\
                     [build-dependencies]\nplib_build = { path = \"lib/build\" }\n\
                     [target.'cfg(windows)'.dependencies]\nplib_windows = { path = \"lib/windows\" }\n\
                     [workspace]\n\
                     [workspace.dependencies]\nplib_shared = { path = \"lib/shared\" }\n\
                     plib_unused = { path = \"lib/unused\" }\n",
                ),
                (
                    "lib/normal",
                    "[dependencies]\nplib_chained = { path = \"../chained\", optional = true }\n",
                ),
                ("lib/shared", ""),
                ("lib/dev", ""),
                ("lib/build", ""),
                ("lib/windows", ""),
                ("lib/chained", ""),
                ("lib/unused", ""),
            ],
            &[
                "ws",
                "ws/lib/build",
                "ws/lib/chained",
                "ws/lib/dev",
                "ws/lib/normal",
                "ws/lib/shared",
                "ws/lib/windows",
            ],
        );
    }

    #[test]
    fn exclude_leaves_out_what_members_does_not_name() {
        check(
            &[
                (
                    "",
                    "[dependencies]\nplib_left = { path = \"lib/left\" }\n\
                     [workspace]\nmembers = [\"crates/*\", \"lib/named\"]\n\
                     exclude = [\"crates/old\", \"lib\"]\n",
                ),
                ("crates/new", ""),
                ("crates/old", ""),
                ("lib/left", ""),
                ("lib/named", ""),
            ],
            &["ws", "ws/crates/new", "ws/lib/named"],
        );
    }

    #[test]
    fn packages_outside_are_members_if_listed_or_if_they_name_the_workspace() {
        check(
            &[
                (
                    "",
                    "[dependencies]\np___other = { path = \"../other\" }\n\
                     p___named = { path = \"../named\" }\n\
                     [workspace]\nmembers = [\"../listed\"]\n",
                ),
                ("../other", ""),
                ("../named", "workspace = \"../ws\"\n"),
                ("../listed", "workspace = \"../ws\"\n"),
            ],
            &["listed", "named", "ws"],
        );
    }

    #[test]
    fn member_without_a_readable_manifest_is_an_error() {
        let missing = write(&[(
            "",
            "[dependencies]\ngone = { path = \"gone\" }\n[workspace]\n",
        )]);
        let broken = write(&[
            ("", "[workspace]\nmembers = [\"bad\"]\n"),
            ("bad", "not toml"),
        ]);
        for (root, folder) in [(missing, "gone"), (broken, "bad")] {
            let path = root.path().join("ws");
            let error = try_parse_manifest(&path, ManifestKind::WorkspaceRoot).unwrap_err();
            let (DiscoveryError::ManifestRead { manifest_path, .. }
            | DiscoveryError::ManifestParse { manifest_path, .. }) = error
            else {
                panic!("{error}");
            };
            assert_eq!(manifest_path, path.join(folder).join("Cargo.toml"));
        }
    }
}
