pub(crate) mod build_script;
pub mod error;
pub mod single_crate;
pub mod workspace;

use std::{
    collections::{BTreeMap, HashMap, HashSet, hash_map::Entry},
    path::{Path, PathBuf},
    sync::Arc,
};

use build_script::Wanted;
pub use build_script::{BuildScript, GapCause, ScriptDoubt, ScriptGap, ScriptRun, Setting};
use cargo_toml::{Dependency, DepsSet, Manifest, Package, Product};
pub use error::*;
use ploke_core::{CrateId, file_hash::InputsHash};
pub use single_crate::*;
use single_crate::{
    dependencies_from_cargo_toml, dev_dependencies_from_cargo_toml, features_from_cargo_toml,
};
pub(crate) use workspace::workspace_folder;
pub use workspace::{
    WorkspaceManifestMetadata, locate_workspace_manifest, resolve_workspace_version,
    try_parse_manifest,
};

use crate::parser::KnownPackages;
use crate::parser::expand::Scan;
use crate::parser::macro_records::MacroRecords;
use crate::parser::visitor::rustversion::Versions;
use crate::parser::visitor::{ActiveCfg, AskedFeatures};
use itertools::Itertools as _;
use tracing::{Level, instrument};
use walkdir::WalkDir;

/// Runs the single-threaded discovery phase to gather context about target crates.
///
/// This function executes before any parallel parsing begins. It identifies
/// target crates, parses their `Cargo.toml` files, generates namespaces,
/// finds all `.rs` source files, and performs an initial scan for module
/// declarations.
///
/// # Arguments
/// * `workspace_root` - Optional workspace root path for workspace-aware discovery.
/// * `target_crates` - A slice of paths pointing to the root directories of the crates to analyze.
///
/// # Returns
/// A `Result` containing the `DiscoveryOutput` on success, or the first critical
/// `DiscoveryError` encountered during processing (e.g., `CratePathNotFound`,
/// [`DiscoveryError::ManifestRead`] / [`DiscoveryError::ManifestParse`], `SrcNotFound`).
/// If successful, it means all target crates were processed without critical errors,
/// though non-fatal warnings might still be present in `DiscoveryOutput.warnings`.
// NOTE: Known limitations:
// * Assuming target_crates provides absolute paths for simplicity
//  * No UI design yet, but contract with `run_discovery_phase` should be that `run_discover_phase`
//  should only ever receive full paths. (Seperation of Concerns: UI vs Traversal)
#[instrument(err, level = Level::DEBUG)]
pub fn run_discovery_phase_with_target(
    workspace_root: Option<&Path>,
    target_crates: &[PathBuf], // Expecting absolute paths to crate root directories
    selected_target: Option<&TargetSelector>,
) -> Result<DiscoveryOutput, DiscoveryError> {
    let known = KnownPackages::default();
    let scan = known.scan();
    discover(workspace_root, target_crates, selected_target, &scan)
}

/// Discovery of one package, with what `known` has of those around it. They decide which features it has.
pub fn discover_with_packages(
    root: &Path,
    known: &KnownPackages,
) -> Result<DiscoveryOutput, DiscoveryError> {
    let scan = known.scan();
    discover(None, &[root.to_path_buf()], None, &scan)
}

/// [`run_discovery_phase_with_target`] as a part of a scan that can know packages already.
pub(crate) fn discover(
    workspace_root: Option<&Path>,
    target_crates: &[PathBuf],
    selected_target: Option<&TargetSelector>,
    scan: &Scan,
) -> Result<DiscoveryOutput, DiscoveryError> {
    let mut crate_contexts = HashMap::new();
    let mut non_fatal_errors: Vec<DiscoveryError> = Vec::new(); // Collect non-fatal errors

    // cache parsed workspaces
    let mut cached_workspaces: Vec<WorkspaceManifestMetadata> = Vec::new();

    for crate_root_path in target_crates {
        // --- Check Crate Path Existence (Critical Error) ---
        if !crate_root_path.exists() || !crate_root_path.is_dir() {
            // This is considered critical, return immediately.
            return Err(DiscoveryError::CratePathNotFound {
                path: crate_root_path.clone(),
            });
            // No need to continue if the path is invalid.
        }

        // --- 3.2.2 Implement Cargo.toml Parsing (Critical Errors) ---
        let cargo_toml_path = crate_root_path.join("Cargo.toml");
        let manifest_ctx = ManifestCtx {
            kind: ManifestKind::Crate,
            manifest_path: cargo_toml_path.clone(),
            crate_path: Some(crate_root_path.clone()),
            content: None,
        };
        let manifest: Manifest = match Manifest::from_path(&cargo_toml_path) {
            Ok(m) => m,
            Err(e) => return Err(discovery_error_from_cargo_toml(manifest_ctx, e)),
        };

        let Some(package) = manifest.package.as_ref() else {
            return Err(DiscoveryError::MissingPackageName {
                path: cargo_toml_path.clone(),
            });
        };

        tracing::debug!(?manifest);

        let crate_name = package.name().to_string();
        let autotests_enabled = package.autotests;
        let autoexamples_enabled = package.autoexamples;
        let autobenches_enabled = package.autobenches;
        let crate_version = package.version().to_string();

        let namespace = derive_crate_namespace(&crate_name, &crate_version);
        let Tables {
            features,
            dependencies,
            dev_dependencies,
            here,
            build_script,
        } = Tables::of(&manifest, package, crate_root_path)?;
        let packages = scan.packages_around(crate_root_path, &crate_name, &crate_version);
        let in_build = packages.compiled_with(crate_root_path);
        let cfg = ActiveCfg::of_package(&features, &dependencies)?;
        let cfg = match &in_build {
            Some(features) => cfg.in_build(features.clone()),
            None => cfg,
        };
        let more = scan.more_features_of(crate_root_path);
        let cfg = cfg.with_features(&features, &dependencies, more);
        let found = workspace_root
            .is_none()
            .then(|| workspace_folder(crate_root_path));
        let builds_in = workspace_root
            .or(found.as_deref())
            .unwrap_or(crate_root_path);
        let (cfg, build_script) =
            with_script(cfg, build_script, package, crate_root_path, builds_in);
        let (cfg, compiler) = with_versions(cfg, &dependencies, &dev_dependencies, builds_in);

        let src_path = crate_root_path.join("src");
        let tests_path = crate_root_path.join("tests");
        let examples_path = crate_root_path.join("examples");
        let benches_path = crate_root_path.join("benches");
        let mut files_set: HashSet<PathBuf> = HashSet::new();
        let target_specs = collect_targets_from_cargo_manifest(&manifest, crate_root_path, package);
        let cfg = cfg.with_targets(manifest.lib.as_ref(), &target_specs);

        for spec in &target_specs {
            if spec.root.is_file() {
                files_set.insert(spec.root.clone());
            }
        }

        // --- Walk src/ directory if it exists ---
        if src_path.exists() && src_path.is_dir() {
            // --- Perform File Discovery (Non-Fatal Walkdir Errors) ---
            let walker = WalkDir::new(&src_path).into_iter();
            for entry_result in walker {
                match entry_result {
                    Ok(entry)
                        if entry.file_type().is_file()
                            && entry.path().extension().is_some_and(|ext| ext == "rs") =>
                    {
                        files_set.insert(entry.path().to_path_buf());
                    }
                    Ok(_non_rust_file) => {
                        // non-rust file is fine, doesn't need a warning
                    }
                    Err(e) => {
                        // Non-fatal: Log, collect error, and continue walking.
                        let path = e.path().unwrap_or(&src_path).to_path_buf();
                        non_fatal_errors.push(DiscoveryError::walkdir(path, e));
                    }
                }
            }
        }

        if autotests_enabled {
            collect_rs_files_under(&tests_path, &mut files_set, &mut non_fatal_errors);
        }
        if autoexamples_enabled {
            collect_rs_files_under(&examples_path, &mut files_set, &mut non_fatal_errors);
        }
        if autobenches_enabled {
            collect_rs_files_under(&benches_path, &mut files_set, &mut non_fatal_errors);
        }

        let (mut target_specs, mut same_root) = dedup_targets_by_root(target_specs);

        if let Some(selector) = selected_target {
            target_specs
                .retain(|target| target.kind == selector.kind && target.name == selector.name);
            same_root.retain(|target| target_specs.iter().any(|kept| kept.root == target.root));
        }

        // Ensure we found enough context to proceed. Tests/examples/benches-only crates are valid.
        if files_set.is_empty() && target_specs.is_empty() {
            return Err(DiscoveryError::SrcNotFound {
                path: src_path.clone(),
            });
        }

        // Convert HashSet to Vec for further processing
        let files: Vec<PathBuf> = files_set.into_iter().collect();

        let mut files = files;
        files.sort();

        let located_workspace_path: Option<PathBuf> = if let Some(workspace_path) = workspace_root {
            let metadata = cached_workspaces.iter().find(|w| {
                w.workspace.as_ref().is_some_and(|ws| {
                    ws.members.contains(crate_root_path) && ws.path == workspace_path
                })
            });
            if let Some(ws_metadata) = metadata {
                ws_metadata.workspace.as_ref().map(|w| w.path.clone())
            } else {
                let (manifest_path, located_metadata) =
                    match locate_workspace_manifest(crate_root_path) {
                        Ok((workspace_path, metadata)) => (workspace_path, metadata),
                        Err(e)
                            if matches!(e, DiscoveryError::ManifestRead { .. })
                                || matches!(e, DiscoveryError::ManifestParse { .. })
                                || matches!(
                                    e,
                                    DiscoveryError::WorkspaceManifestNotFound { .. }
                                ) =>
                        {
                            return Err(e);
                        }
                        Err(_) => {
                            panic!("locate_workspace_manifest must not return this error type")
                        }
                    };
                match located_metadata.workspace {
                    Some(ref workspace_section) => {
                        // cache found workspace
                        let path = workspace_section.path.clone();
                        if path == workspace_path {
                            cached_workspaces.push(located_metadata);
                            Some(path)
                        } else {
                            return Err(DiscoveryError::WorkspacePathMismatch {
                                crate_path: crate_root_path.to_path_buf(),
                                expected_workspace_path: workspace_path.to_path_buf(),
                                discovered_workspace_path: path,
                            });
                        }
                    }
                    None => {
                        return Err(DiscoveryError::WorkspaceMissingSection {
                            crate_path: crate_root_path.to_path_buf(),
                            workspace_path: manifest_path,
                            expected: String::from("workspace"),
                        });
                    }
                }
            }
        } else {
            None
        };

        // Everything the parse reads. Cargo looks for the workspace in the parent folders.
        let build_file = crate_root_path.join("build.rs");
        let saved = build_script.as_ref().map(BuildScript::inputs);
        let manifests = crate_root_path
            .ancestors()
            .map(|dir| dir.join("Cargo.toml"));
        // It chooses the versions of the packages whose macros are used.
        let lock_file = crate_root_path
            .ancestors()
            .map(|dir| dir.join("Cargo.lock"))
            .find(|path| path.is_file());
        let inputs = manifests
            .chain([build_file])
            .chain(lock_file)
            .filter(|path| path.is_file())
            .chain(files.iter().cloned())
            .chain(saved.into_iter().flatten())
            .collect_vec();
        // An unreadable file makes the parse fail, and that reports it. If the package does not use the file, it is
        // parsed at each scan.
        let inputs_hash = InputsHash::of_files(inputs.iter().map(PathBuf::as_path)).ok();
        // Who changes one of these does not change a file of this crate.
        let library_names = local_library_names(&crate_root_path, &dependencies, &dev_dependencies);
        let texts = library_names.iter().flat_map(|(key, name)| [key, name]);
        // The macros and the list of `std` are those of one release. What is stored names another one only as another.
        let release = build_script::release_of(builds_in);
        let standard = match release.as_deref() {
            Some(ploke_mbe::STANDARD_RELEASE) => "true",
            Some(_) => "other",
            None => "unknown",
        };
        let standard = standard.to_string();
        let texts = texts.chain(&compiler).chain([&standard]).cloned();
        let in_build = in_build.iter().flat_map(|features| {
            let normal = features.normal.iter().map(|name| format!("feature {name}"));
            let tests = features
                .tests
                .iter()
                .map(|name| format!("test feature {name}"));
            normal.chain(tests)
        });
        let outside = packages.features_outside().to_string();
        // What the script said can stop to count while no file says something else: a file that is newer is enough.
        let script = build_script.as_ref().and_then(BuildScript::open_kind);
        let script = script.map(|kind| format!("script {kind}"));
        let records = MacroRecords::of(builds_in);
        let records = records.and_then(|it| it.key_text(&format!("{crate_name} {crate_version}")));
        let texts = texts
            .chain(in_build)
            .chain([outside])
            .chain(script)
            .chain(records);
        let inputs_hash = inputs_hash.map(|hash| texts.fold(hash, |hash, text| hash.with(&text)));

        // --- Combine into CrateContext (Always created, might have empty files) ---
        let context = CrateContext {
            id: CrateId::from_root_path(&crate_root_path),
            name: crate_name.clone(),
            version: crate_version,
            namespace,
            root_path: crate_root_path.clone(),
            workspace_path: located_workspace_path,
            files, // Clone needed for module mapping below
            targets: target_specs,
            same_root,
            features, // Add the parsed features
            tables: here,
            library_names,
            packages: None,
            unread_files: Vec::new(),
            features_in_build: None,
            release,
            std_version: build_script::standard_of(builds_in, cfg.triple()),
            used: Default::default(),
            dependencies,     // Add the parsed dependencies
            dev_dependencies, // Add the parsed dev-dependencies
            edition: package.edition(),
            cfg: Arc::new(cfg),
            build_script,
            inputs_hash,
        };

        // Removed: Initial Module Mapping section (scan_for_mods call)

        // Add context regardless of non-fatal errors encountered for this crate.
        crate_contexts.insert(crate_root_path.clone(), context);
    } // End of loop for target_crates

    if let Some(workspace_root) = workspace_root {
        let discovered_workspace_paths = cached_workspaces
            .iter()
            .filter_map(|metadata| {
                metadata
                    .workspace
                    .as_ref()
                    .map(|section| section.path.clone())
            })
            .unique()
            .collect_vec();

        if discovered_workspace_paths.len() > 1 {
            return Err(DiscoveryError::MultipleWorkspacesDetected {
                expected_workspace_path: workspace_root.to_path_buf(),
                discovered_workspace_paths,
                crate_paths: target_crates.to_vec(),
            });
        }
    }

    let workspace = cached_workspaces.pop();
    if workspace_root.is_some() && !cached_workspaces.is_empty() {
        // return new discovery error about multiple workspaces, with directories and crates as
        // context.
        unreachable!("workspace cache must contain at most one unique workspace");
    }

    // --- Final Check and Return ---
    // Always return Ok if critical errors didn't occur.
    // Non-fatal errors are packaged into the DiscoveryOutput.
    Ok(DiscoveryOutput {
        crate_contexts,
        workspace,
        // Removed: initial_module_map,
        warnings: non_fatal_errors, // Include collected warnings
    })
}

/// What a manifest says apart from its targets.
struct Tables {
    features: Features,
    dependencies: Dependencies,
    dev_dependencies: DevDependencies,
    /// The keys of the dependencies in the tables that count on this platform.
    here: [Counted; 2],
    /// The file.
    build_script: Option<PathBuf>,
}

impl Tables {
    fn of(
        manifest: &Manifest,
        package: &cargo_toml::Package,
        root: &Path,
    ) -> Result<Self, DiscoveryError> {
        let build_script = match &package.build {
            Some(cargo_toml::OptionalFile::Flag(false)) => None,
            Some(cargo_toml::OptionalFile::Path(path)) => Some(root.join(path)),
            _ => Some(root.join("build.rs")).filter(|path| path.exists()),
        };
        let (mut normal, mut dev) = (
            manifest.dependencies.clone(),
            manifest.dev_dependencies.clone(),
        );
        let mut here = [Counted::default(), Counted::default()];
        here[0].add(&normal);
        here[1].add(&dev);
        let mut others = Vec::new();
        for (key, target) in &manifest.target {
            let counts = ActiveCfg::has_table(key).map_err(|reason| {
                let manifest_path = root.join("Cargo.toml");
                let context = ManifestCtx {
                    kind: ManifestKind::Crate,
                    manifest_path,
                    crate_path: Some(root.to_path_buf()),
                    content: None,
                };
                let reason = format!("`[target.'{key}']`: {reason}");
                let error = std::io::Error::new(std::io::ErrorKind::InvalidData, reason);
                discovery_error_from_cargo_toml(context, error.into())
            })?;
            match counts {
                true => {
                    add_up(&mut normal, &target.dependencies);
                    add_up(&mut dev, &target.dev_dependencies);
                    here[0].add(&target.dependencies);
                    here[1].add(&target.dev_dependencies);
                }
                false => others.push(target),
            }
        }
        // Those for other platforms are only there so that their names are known: code behind the same `cfg` has
        // them. They ask for nothing here.
        for target in others {
            for (known, more) in [
                (&mut normal, &target.dependencies),
                (&mut dev, &target.dev_dependencies),
            ] {
                for (name, dependency) in more {
                    let entry = known.entry(name.clone());
                    entry.or_insert_with(|| dependency.clone());
                }
            }
        }
        Ok(Self {
            features: features_from_cargo_toml(manifest.features.clone()),
            dependencies: dependencies_from_cargo_toml(normal),
            dev_dependencies: dev_dependencies_from_cargo_toml(dev),
            here,
            build_script,
        })
    }
}

/// Adds the dependencies of a table that counts too. Cargo adds the features of all of them.
fn add_up(known: &mut DepsSet, more: &DepsSet) {
    for (name, dependency) in more {
        let Some(entry) = known.get_mut(name) else {
            known.insert(name.clone(), dependency.clone());
            continue;
        };
        let has_default = dependency.detail().is_none_or(|more| more.default_features);
        let features = dependency.req_features().iter().cloned();
        match entry {
            Dependency::Inherited(known) => known.features.extend(features),
            known => {
                let known = known.detail_mut();
                known.features.extend(features);
                known.default_features |= has_default;
            }
        }
    }
}

/// Reads the saved result of a build script, if there is a script. `builds_in`: the workspace that the package
/// is built in.
fn with_script(
    cfg: ActiveCfg,
    script: Option<PathBuf>,
    package: &cargo_toml::Package,
    root: &Path,
    builds_in: &Path,
) -> (ActiveCfg, Option<BuildScript>) {
    let Some(script) = script else {
        return (cfg, None);
    };
    let wanted = Wanted {
        name: package.name(),
        version: package.version(),
        root,
        script: &script,
        features: cfg.features(),
        triple: cfg.triple(),
    };
    let found = wanted.find(builds_in);
    (cfg.with_script(&found), Some(found))
}

/// With the compiler of the last build, if the package can have conditions like `#[rustversion::since(1.46)]`. Also gives
/// what that compiler said of itself.
fn with_versions(
    cfg: ActiveCfg,
    normal: &Dependencies,
    dev: &DevDependencies,
    builds_in: &Path,
) -> (ActiveCfg, Option<String>) {
    let all = normal.inner_map().iter().chain(dev.inner_map());
    let named = all.filter(|(key, spec)| spec.package().unwrap_or(key) == "rustversion");
    let mut names = named.map(|(key, _)| key.replace('-', "_")).peekable();
    if names.peek().is_none() {
        return (cfg, None);
    }
    let compiler = build_script::compiler_of(builds_in);
    let versions = Versions::new(names, compiler.as_deref());
    (cfg.with_versions(versions), compiler)
}

/// The library of a package that another one depends on, with the features that it is asked for. `files` has
/// only the root of the library, and nothing says whether the package has changed. `None` if it has no library.
/// `builds_in`: the workspace of the other one.
pub(crate) fn library_context(
    root: &Path,
    asked: &AskedFeatures,
    builds_in: &Path,
) -> Result<Option<CrateContext>, DiscoveryError> {
    context_with(root, asked, builds_in, |kind| *kind == TargetKind::Lib)
}

/// The same with the targets that `is_wanted` takes. The first of them is in `files`. `None` if there is none.
pub(crate) fn context_with(
    root: &Path,
    asked: &AskedFeatures,
    builds_in: &Path,
    is_wanted: impl Fn(&TargetKind) -> bool,
) -> Result<Option<CrateContext>, DiscoveryError> {
    let manifest_path = root.join("Cargo.toml");
    let manifest = Manifest::from_path(&manifest_path).map_err(|error| {
        let context = ManifestCtx {
            kind: ManifestKind::Crate,
            manifest_path: manifest_path.clone(),
            crate_path: Some(root.to_path_buf()),
            content: None,
        };
        discovery_error_from_cargo_toml(context, error)
    })?;
    let Some(package) = manifest.package.as_ref() else {
        return Err(DiscoveryError::MissingPackageName {
            path: manifest_path,
        });
    };
    let mut targets = collect_targets_from_cargo_manifest(&manifest, root, package);
    targets.retain(|target| is_wanted(&target.kind));
    let Some(first) = targets.first() else {
        return Ok(None);
    };
    let Tables {
        features,
        dependencies,
        dev_dependencies,
        here,
        build_script,
    } = Tables::of(&manifest, package, root)?;
    let cfg = ActiveCfg::of_dependency(&features, &dependencies, asked)?;
    let cfg = cfg.with_targets(manifest.lib.as_ref(), &targets);
    let (cfg, build_script) = with_script(cfg, build_script, package, root, builds_in);
    let (cfg, _) = with_versions(cfg, &dependencies, &dev_dependencies, builds_in);
    Ok(Some(CrateContext {
        id: CrateId::from_root_path(root),
        name: package.name().to_string(),
        version: package.version().to_string(),
        namespace: derive_crate_namespace(package.name(), package.version()),
        root_path: root.to_path_buf(),
        workspace_path: None,
        files: vec![first.root.clone()],
        targets,
        same_root: Vec::new(),
        tables: here,
        library_names: Default::default(),
        packages: None,
        unread_files: Vec::new(),
        features_in_build: None,
        release: build_script::release_of(builds_in),
        std_version: build_script::standard_of(builds_in, cfg.triple()),
        used: Default::default(),
        features,
        dependencies,
        dev_dependencies,
        edition: package.edition(),
        cfg: Arc::new(cfg),
        build_script,
        inputs_hash: None,
    }))
}

/// [`CrateContext::library_names`] for the dependencies with a `path`. The others stay as they are for as long as
/// `Cargo.lock` does.
fn local_library_names(
    root: &Path,
    normal: &Dependencies,
    dev: &DevDependencies,
) -> BTreeMap<String, String> {
    let all = normal.inner_map().iter().chain(dev.inner_map());
    let own = all.filter(|(_, spec)| spec.package().is_none());
    let names = own.filter_map(|(key, spec)| {
        let manifest = std::fs::read_to_string(root.join(spec.path()?).join("Cargo.toml")).ok()?;
        let manifest: toml::Table = toml::from_str(&manifest).ok()?;
        let name = manifest
            .get("lib")?
            .get("name")?
            .as_str()?
            .replace('-', "_");
        (name != key.replace('-', "_")).then(|| (key.clone(), name))
    });
    names.collect()
}

pub fn discovery_phase(
    workspace_root: Option<&Path>,
    target_crates: &[PathBuf],
) -> Result<DiscoveryOutput, DiscoveryError> {
    run_discovery_phase_with_target(workspace_root, target_crates, None)
}

pub fn run_discovery_phase(
    workspace_root: Option<&Path>,
    target_crates: &[PathBuf],
) -> Result<DiscoveryOutput, DiscoveryError> {
    discovery_phase(workspace_root, target_crates)
}

fn file_stem_name(path: &Path, fallback: &str) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(fallback)
        .to_string()
}

/// Also those whose file is missing: the parse says so.
fn collect_targets_from_cargo_manifest(
    manifest: &Manifest,
    crate_root_path: &Path,
    package: &Package,
) -> Vec<TargetSpec> {
    let target = |kind: TargetKind, product: &Product, default_path: Option<&str>| {
        let root = crate_root_path.join(product.path.as_deref().or(default_path)?);
        let default_name = match kind {
            TargetKind::Lib => package.name().replace('-', "_"),
            TargetKind::Bin => package.name().to_string(),
            TargetKind::Test => file_stem_name(&root, "test"),
            TargetKind::Example => file_stem_name(&root, "example"),
            TargetKind::Bench => file_stem_name(&root, "bench"),
        };
        Some(TargetSpec {
            kind,
            name: product.name.clone().unwrap_or(default_name),
            root,
            edition: product.edition.unwrap_or_else(|| package.edition()),
        })
    };
    let library = manifest.lib.iter();
    let library = library.filter_map(|lib| target(TargetKind::Lib, lib, Some("src/lib.rs")));
    let others = [
        (TargetKind::Bin, &manifest.bin),
        (TargetKind::Test, &manifest.test),
        (TargetKind::Example, &manifest.example),
        (TargetKind::Bench, &manifest.bench),
    ];
    let others = others.into_iter().flat_map(|(kind, products)| {
        let products = products.iter();
        products.filter_map(move |product| target(kind.clone(), product, None))
    });
    library.chain(others).collect()
}

fn collect_rs_files_under(
    root: &Path,
    files_set: &mut HashSet<PathBuf>,
    non_fatal_errors: &mut Vec<DiscoveryError>,
) {
    if !root.exists() || !root.is_dir() {
        return;
    }
    let walker = WalkDir::new(root).into_iter();
    for entry_result in walker {
        match entry_result {
            Ok(entry)
                if entry.file_type().is_file()
                    && entry.path().extension().is_some_and(|ext| ext == "rs") =>
            {
                files_set.insert(entry.path().to_path_buf());
            }
            Ok(_non_rust_file) => {}
            Err(e) => {
                let path = e.path().unwrap_or(root).to_path_buf();
                non_fatal_errors.push(DiscoveryError::walkdir(path, e));
            }
        }
    }
}

/// One target for each root file, and the others.
fn dedup_targets_by_root(targets: Vec<TargetSpec>) -> (Vec<TargetSpec>, Vec<TargetSpec>) {
    let mut best_by_root: HashMap<PathBuf, TargetSpec> = HashMap::new();
    let mut others = Vec::new();
    for target in targets {
        match best_by_root.entry(target.root.clone()) {
            Entry::Vacant(v) => {
                v.insert(target);
            }
            Entry::Occupied(mut o) => {
                let is_better = target_precedence_key(&target) < target_precedence_key(o.get());
                others.push(match is_better {
                    true => o.insert(target),
                    false => target,
                });
            }
        }
    }

    let mut deduped: Vec<TargetSpec> = best_by_root.into_values().collect();
    for targets in [&mut deduped, &mut others] {
        targets.sort_by(|a, b| {
            a.kind
                .cmp(&b.kind)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.root.cmp(&b.root))
        });
    }
    (deduped, others)
}

fn target_precedence_key(target: &TargetSpec) -> (u8, &str) {
    let kind_rank = match target.kind {
        TargetKind::Lib => 0,
        TargetKind::Bin => 1,
        TargetKind::Test => 2,
        TargetKind::Example => 3,
        TargetKind::Bench => 4,
    };
    (kind_rank, target.name.as_str())
}

/// Output of the entire discovery phase, containing context for all target crates.
///
/// This struct automatically implements `Send + Sync` because its members
/// (`HashMap<String, CrateContext>` and `HashMap<PathBuf, Vec<String>>`)
/// are composed of types that are `Send + Sync`.
///
/// `HashMap` is used here because this structure is generated once during the
/// single-threaded discovery phase and is expected to be used as read-only
/// context by the parallel parsing phase (Phase 2). If Phase 2 required
/// concurrent *writes* to this shared structure, `dashmap::DashMap` would be
/// necessary.
#[derive(Debug, Clone, serde::Serialize)]
pub struct DiscoveryOutput {
    /// Context information for each successfully discovered crate, keyed by the absolute crate
    /// root path.
    pub crate_contexts: HashMap<PathBuf, CrateContext>,
    pub workspace: Option<workspace::WorkspaceManifestMetadata>,
    /// A list of non-fatal errors (warnings) encountered during discovery.
    /// The caller can inspect this list to decide how to handle issues like
    /// walkdir errors or module scanning problems that didn't prevent the
    /// overall discovery process from completing for the affected crate(s).
    /// Note: Missing `src` directories are treated as critical errors and will
    /// cause `run_discovery_phase` to return `Err`, not just add a warning here.
    pub warnings: Vec<DiscoveryError>,
}

impl DiscoveryOutput {
    /// Returns a reference to the `CrateContext` for the given crate root path, if found.
    ///
    /// # Example
    /// ```
    /// use syn_parser::discovery::{run_discovery_phase, DiscoveryOutput};
    /// use tempfile::tempdir;
    /// use std::fs;
    ///
    /// let root = tempdir().unwrap();
    /// let crate_root = root.path().join("demo");
    /// fs::create_dir_all(crate_root.join("src")).unwrap();
    /// fs::write(
    ///     root.path().join("Cargo.toml"),
    ///     "[workspace]\nmembers = [\"demo\"]\n",
    /// ).unwrap();
    /// fs::write(
    ///     crate_root.join("Cargo.toml"),
    ///     r#"[package]
    /// name = "demo"
    /// version = "0.1.0"
    /// edition = "2021"
    /// "#,
    /// ).unwrap();
    /// fs::write(crate_root.join("src/lib.rs"), "pub fn demo() {}").unwrap();
    ///
    /// let discovery = run_discovery_phase(Some(root.path()), &[crate_root.clone()]).unwrap();
    /// let context = discovery.get_crate_context(&crate_root).unwrap();
    /// assert_eq!(context.name, "demo");
    /// ```
    pub fn get_crate_context(&self, crate_root_path: &Path) -> Option<&CrateContext> {
        self.crate_contexts.get(crate_root_path)
    }

    /// Returns an iterator over the crate root paths and their corresponding `CrateContext`.
    ///
    /// # Example
    /// ```
    /// use syn_parser::discovery::run_discovery_phase;
    /// use tempfile::tempdir;
    /// use std::fs;
    ///
    /// let root = tempdir().unwrap();
    /// fs::write(
    ///     root.path().join("Cargo.toml"),
    ///     "[workspace]\nmembers = [\"crate_a\", \"crate_b\"]\n",
    /// ).unwrap();
    /// for (name, version) in [("crate_a", "0.1.0"), ("crate_b", "0.2.0")] {
    ///     let crate_root = root.path().join(name);
    ///     fs::create_dir_all(crate_root.join("src")).unwrap();
    ///     fs::write(
    ///         crate_root.join("Cargo.toml"),
    ///         format!(
    ///             "[package]\nname = \"{}\"\nversion = \"{}\"\nedition = \"2021\"\n",
    ///             name, version
    ///         ),
    ///     )
    ///     .unwrap();
    ///     fs::write(crate_root.join("src/lib.rs"), format!("pub fn {}_fn() {{}}\n", name)).unwrap();
    /// }
    ///
    /// let crate_paths = ["crate_a", "crate_b"]
    ///     .into_iter()
    ///     .map(|name| root.path().join(name))
    ///     .collect::<Vec<_>>();
    /// let discovery = run_discovery_phase(Some(root.path()), &crate_paths).unwrap();
    ///
    /// let mut names: Vec<_> = discovery
    ///     .iter_crate_contexts()
    ///     .map(|(_, ctx)| ctx.name.as_str())
    ///     .collect();
    /// names.sort();
    /// assert_eq!(names, ["crate_a", "crate_b"]);
    /// ```
    pub fn iter_crate_contexts(&self) -> impl Iterator<Item = (&PathBuf, &CrateContext)> + '_ {
        self.crate_contexts.iter()
    }

    /// Returns a slice containing all non-fatal warnings collected during discovery.
    ///
    /// # Example
    /// ```
    /// use syn_parser::discovery::{DiscoveryError, DiscoveryOutput};
    /// use std::collections::HashMap;
    /// use std::path::PathBuf;
    ///
    /// let warning = DiscoveryError::MissingPackageName {
    ///     path: PathBuf::from("/tmp/bad/Cargo.toml"),
    /// };
    /// let discovery = DiscoveryOutput {
    ///     crate_contexts: HashMap::new(),
    ///     workspace: None,
    ///     warnings: vec![warning.clone()],
    /// };
    ///
    /// assert!(matches!(
    ///     discovery.warnings(),
    ///     [DiscoveryError::MissingPackageName { .. }]
    /// ));
    /// ```
    pub fn warnings(&self) -> &[DiscoveryError] {
        &self.warnings
    }

    /// Returns `true` if any non-fatal warnings were collected during discovery.
    ///
    /// # Example
    /// ```
    /// use syn_parser::discovery::{DiscoveryError, DiscoveryOutput};
    /// use std::collections::HashMap;
    /// use std::path::PathBuf;
    ///
    /// let discovery = DiscoveryOutput {
    ///     crate_contexts: HashMap::new(),
    ///     workspace: None,
    ///     warnings: vec![DiscoveryError::MissingPackageName {
    ///         path: PathBuf::from("/tmp/bad/Cargo.toml"),
    ///     }],
    /// };
    ///
    /// assert!(discovery.has_warnings());
    ///
    /// let clean = DiscoveryOutput {
    ///     crate_contexts: HashMap::new(),
    ///     workspace: None,
    ///     warnings: vec![],
    /// };
    /// assert!(!clean.has_warnings());
    /// ```
    pub fn has_warnings(&self) -> bool {
        !self.warnings.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ploke_common::workspace_root;
    use std::fs;
    use tempfile::tempdir;

    fn write_basic_crate(crate_root: &Path, name: &str, version: &str) {
        fs::create_dir_all(crate_root.join("src")).unwrap();
        fs::write(
            crate_root.join("Cargo.toml"),
            format!(
                r#"[package]
name = "{name}"
version = "{version}"
edition = "2021"
"#
            ),
        )
        .unwrap();
        fs::write(crate_root.join("src/lib.rs"), "pub fn demo() {}\n").unwrap();
    }

    #[test]
    // test basic toml parsing of target crate
    fn test_toml_basic() -> Result<(), DiscoveryError> {
        let fixture_workspace_root = workspace_root().join("tests/fixture_workspace/ws_fixture_00"); // Use workspace root for context
        eprintln!("fixture_workspace = {}", fixture_workspace_root.display());
        assert!(
            fixture_workspace_root.is_dir(),
            "target fixture workspace expected to be a directory"
        );

        let crate_dir = fixture_workspace_root.join("fixture_toml");
        eprintln!("fixture_crate = {}", crate_dir.display());
        assert!(
            crate_dir.is_dir(),
            "target fixture crate expected to be a directory"
        );

        let discovery_result = run_discovery_phase(
            Some(&fixture_workspace_root),
            std::slice::from_ref(&crate_dir),
        );
        println!("{discovery_result:#?}");
        let output = discovery_result?;
        let context = output
            .crate_contexts
            .get(&crate_dir)
            .expect("fixture_toml context missing");
        assert_eq!(
            context.version, "0.0.0",
            "version should be inherited from workspace"
        );
        Ok(())
    }

    #[test]
    fn test_workspace_metadata_is_normalized_for_membership_lookup() -> Result<(), DiscoveryError> {
        let fixture_workspace_root = workspace_root().join("tests/fixture_workspace/ws_fixture_00");
        let crate_dir = fixture_workspace_root.join("fixture_toml");
        let output = run_discovery_phase(
            Some(&fixture_workspace_root),
            std::slice::from_ref(&crate_dir),
        )?;

        let workspace = output
            .workspace
            .expect("workspace metadata should be cached");
        let workspace_section = workspace
            .workspace
            .expect("workspace metadata should include a workspace section");

        assert_eq!(workspace_section.path, fixture_workspace_root);
        assert!(workspace_section.members.contains(&crate_dir));
        Ok(())
    }

    #[test]
    fn test_workspace_path_mismatch_returns_explicit_error() {
        let tmp = tempdir().unwrap();

        let expected_workspace = tmp.path().join("expected");
        let discovered_workspace = tmp.path().join("discovered");
        let crate_root = discovered_workspace.join("member");

        fs::create_dir_all(&expected_workspace).unwrap();
        fs::write(
            expected_workspace.join("Cargo.toml"),
            "[workspace]\nmembers = []\n",
        )
        .unwrap();

        write_basic_crate(&crate_root, "member", "0.1.0");
        fs::write(
            discovered_workspace.join("Cargo.toml"),
            "[workspace]\nmembers = [\"member\"]\n",
        )
        .unwrap();

        let err = run_discovery_phase(Some(&expected_workspace), std::slice::from_ref(&crate_root))
            .expect_err("crate should fail when it resolves into a different workspace");

        assert!(matches!(
            err,
            DiscoveryError::WorkspacePathMismatch {
                crate_path,
                expected_workspace_path,
                discovered_workspace_path,
            } if crate_path == crate_root
                && expected_workspace_path == expected_workspace
                && discovered_workspace_path == discovered_workspace
        ));
    }

    #[test]
    fn discovery_includes_tests_only_package_targets() -> Result<(), DiscoveryError> {
        let tmp = tempdir().unwrap();
        let crate_root = tmp.path().join("tests_only_pkg");
        fs::create_dir_all(crate_root.join("tests")).unwrap();
        fs::write(
            crate_root.join("Cargo.toml"),
            r#"[package]
name = "tests_only_pkg"
version = "0.1.0"
edition = "2021"
"#,
        )
        .unwrap();
        fs::write(
            crate_root.join("tests").join("integration.rs"),
            "fn smoke() {}\n",
        )
        .unwrap();

        let out = discovery_phase(None, std::slice::from_ref(&crate_root))?;
        let ctx = out
            .crate_contexts
            .get(&crate_root)
            .expect("crate context missing");

        assert!(
            ctx.targets
                .iter()
                .any(|t| t.kind == TargetKind::Test && t.name == "integration"),
            "expected implicit integration test target"
        );
        assert!(
            ctx.files
                .iter()
                .any(|f| f.ends_with("tests/integration.rs")),
            "expected test source file in discovered file set"
        );
        Ok(())
    }

    #[test]
    fn discovery_selector_limits_targets_only() -> Result<(), DiscoveryError> {
        let tmp = tempdir().unwrap();
        let crate_root = tmp.path().join("multi_target_pkg");
        fs::create_dir_all(crate_root.join("src")).unwrap();
        fs::create_dir_all(crate_root.join("tests")).unwrap();
        fs::write(
            crate_root.join("Cargo.toml"),
            r#"[package]
name = "multi_target_pkg"
version = "0.1.0"
edition = "2021"
"#,
        )
        .unwrap();
        fs::write(
            crate_root.join("src").join("lib.rs"),
            "pub fn lib_fn() {}\n",
        )
        .unwrap();
        fs::write(
            crate_root.join("tests").join("integration.rs"),
            "fn integration() {}\n",
        )
        .unwrap();

        let selector = TargetSelector {
            kind: TargetKind::Test,
            name: "integration".to_string(),
        };

        let out = run_discovery_phase_with_target(
            None,
            std::slice::from_ref(&crate_root),
            Some(&selector),
        )?;
        let ctx = out
            .crate_contexts
            .get(&crate_root)
            .expect("crate context missing");

        assert_eq!(ctx.targets.len(), 1, "selector should limit targets");
        assert_eq!(ctx.targets[0].kind, TargetKind::Test);
        assert_eq!(ctx.targets[0].name, "integration");
        assert!(
            ctx.files.iter().any(|f| f.ends_with("src/lib.rs")),
            "files set should remain superset and include src/lib.rs"
        );
        Ok(())
    }

    #[test]
    fn discovery_uses_explicit_test_targets_when_autotests_disabled() -> Result<(), DiscoveryError>
    {
        let tmp = tempdir().unwrap();
        let crate_root = tmp.path().join("explicit_test_pkg");
        fs::create_dir_all(crate_root.join("custom-tests")).unwrap();
        fs::create_dir_all(crate_root.join("tests")).unwrap();
        fs::write(
            crate_root.join("Cargo.toml"),
            r#"[package]
name = "explicit_test_pkg"
version = "0.1.0"
edition = "2021"
autotests = false

[[test]]
name = "explicit_case"
path = "custom-tests/explicit_case.rs"
"#,
        )
        .unwrap();
        fs::write(
            crate_root.join("custom-tests").join("explicit_case.rs"),
            "fn explicit_case() {}\n",
        )
        .unwrap();
        fs::write(
            crate_root.join("tests").join("implicit.rs"),
            "fn implicit() {}\n",
        )
        .unwrap();

        let out = discovery_phase(None, std::slice::from_ref(&crate_root))?;
        let ctx = out
            .crate_contexts
            .get(&crate_root)
            .expect("crate context missing");

        assert!(
            ctx.targets
                .iter()
                .any(|t| t.kind == TargetKind::Test && t.name == "explicit_case"),
            "expected explicit [[test]] target"
        );
        assert!(
            !ctx.targets
                .iter()
                .any(|t| t.kind == TargetKind::Test && t.name == "implicit"),
            "autotests=false should disable implicit tests/*.rs targets"
        );
        Ok(())
    }

    #[test]
    fn discovery_dedups_targets_by_root_path_with_stable_precedence() -> Result<(), DiscoveryError>
    {
        let tmp = tempdir().unwrap();
        let crate_root = tmp.path().join("dedup_targets_pkg");
        fs::create_dir_all(crate_root.join("src")).unwrap();
        fs::write(
            crate_root.join("Cargo.toml"),
            r#"[package]
name = "dedup_targets_pkg"
version = "0.1.0"
edition = "2021"

[[bin]]
name = "named_bin"
path = "src/main.rs"
"#,
        )
        .unwrap();
        fs::write(crate_root.join("src/main.rs"), "fn main() {}\n").unwrap();

        let out = discovery_phase(None, std::slice::from_ref(&crate_root))?;
        let ctx = out
            .crate_contexts
            .get(&crate_root)
            .expect("crate context missing");

        let main_targets: Vec<_> = ctx
            .targets
            .iter()
            .filter(|t| t.root.ends_with("src/main.rs"))
            .collect();
        assert_eq!(
            main_targets.len(),
            1,
            "src/main.rs should dedup to one target"
        );
        assert_eq!(
            main_targets[0].name, "named_bin",
            "cargo_toml merges bin products for the same path; explicit [[bin]] name is preserved"
        );
        Ok(())
    }

    #[test]
    fn discovery_with_glob_workspace_member_expands_simple_wildcard() {
        let tmp = tempdir().unwrap();
        let workspace_root = tmp.path().join("glob_ws");
        let crate_root = workspace_root.join("crates/member_one");

        fs::create_dir_all(crate_root.join("src")).unwrap();
        fs::write(
            workspace_root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/*\"]\n",
        )
        .unwrap();
        fs::write(
            crate_root.join("Cargo.toml"),
            r#"[package]
name = "member_one"
version = "0.1.0"
edition = "2021"
"#,
        )
        .unwrap();
        fs::write(crate_root.join("src/lib.rs"), "pub fn demo() {}\n").unwrap();

        let workspace_metadata = try_parse_manifest(&workspace_root, ManifestKind::WorkspaceRoot)
            .expect("workspace fixture should parse")
            .workspace
            .expect("workspace section should be present");
        let expanded_member_path = workspace_metadata
            .members
            .first()
            .expect("workspace should include one member")
            .clone();

        assert_eq!(workspace_metadata.members.len(), 1);
        assert_eq!(expanded_member_path, crate_root);

        let discovery = run_discovery_phase_with_target(
            Some(&workspace_root),
            std::slice::from_ref(&expanded_member_path),
            None,
        )
        .expect("expanded member path should be discoverable");

        assert!(
            discovery.crate_contexts.contains_key(&expanded_member_path),
            "discovery output should include expanded workspace member path"
        );
    }

    #[test]
    fn discovery_with_glob_workspace_member_expands_prefix_star_suffix_dirs() {
        let tmp = tempdir().unwrap();
        let workspace_root = tmp.path().join("glob_ws_prefix_suffix");

        let axum_core = workspace_root.join("axum-core");
        let axum_extra = workspace_root.join("axum-extra");

        for member in [&axum_core, &axum_extra] {
            fs::create_dir_all(member.join("src")).unwrap();
            fs::write(
                member.join("Cargo.toml"),
                format!(
                    r#"[package]
name = "{}"
version = "0.1.0"
edition = "2021"
"#,
                    member.file_name().unwrap().to_string_lossy()
                ),
            )
            .unwrap();
            fs::write(member.join("src/lib.rs"), "pub fn demo() {}\n").unwrap();
        }

        fs::write(
            workspace_root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"axum-*\"]\n",
        )
        .unwrap();

        let workspace_metadata = try_parse_manifest(&workspace_root, ManifestKind::WorkspaceRoot)
            .expect("workspace fixture should parse")
            .workspace
            .expect("workspace section should be present");

        assert_eq!(
            workspace_metadata.members.len(),
            2,
            "expected two glob matches"
        );
        assert_eq!(workspace_metadata.members[0], axum_core);
        assert_eq!(workspace_metadata.members[1], axum_extra);

        let discovery = run_discovery_phase_with_target(
            Some(&workspace_root),
            &workspace_metadata.members,
            None,
        )
        .expect("expanded member paths should be discoverable");

        for member in [&axum_core, &axum_extra] {
            assert!(
                discovery.crate_contexts.contains_key(member),
                "discovery output should include expanded workspace member path {}",
                member.display()
            );
        }
    }

    #[test]
    fn discovery_output_serializes_warning_errors_as_strings() {
        let discovery = DiscoveryOutput {
            crate_contexts: HashMap::new(),
            warnings: vec![DiscoveryError::NonFatalErrors(Box::new(vec![
                DiscoveryError::MissingPackageName {
                    path: PathBuf::from("/tmp/bad/Cargo.toml"),
                },
            ]))],
            workspace: None,
        };

        let json = serde_json::to_string(&discovery).expect("discovery output should serialize");
        assert!(json.contains("crate_contexts"));
        assert!(json.contains("warnings"));
        assert!(json.contains("NonFatalErrors"));
        assert!(json.contains("MissingPackageName"));
    }
}
