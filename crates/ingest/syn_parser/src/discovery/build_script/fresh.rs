//! Whether Cargo would run a build script again, from what Cargo wrote down when it ran it
//! (`src/compiler/fingerprint/mod.rs` of cargo 1.101.0).
//!
//! Cargo gives every unit a folder of its own, named by a hash of what the unit is built from (`compute_metadata`
//! of `src/compiler/build_runner/compilation_files.rs`): the package, the target, the profile, the features, the
//! compiler, the flags of rustc, and the same of every unit it needs. So a script runs again when the folder of
//! its unit would be another one now, even when the record in it is fresh by itself. The record is compared with
//! the units it names and with the files, and what it says of the features, the dependencies and the flags with
//! what the manifests, the lock file and the settings ask for now.
//!
//! A unit is stale when a file that it reads is newer than what it made, when a variable that it reads has another
//! value, when a unit that it needs is stale or was made later, or, for a script that named no input, when the
//! newest file of its package is another one than when it ran. What cannot be read is stale too: the result of the
//! script counts as missing, not as fresh.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use cargo_toml::{DepsSet, Inheritable, Manifest, OptionalFile};
use walkdir::WalkDir;

use crate::parser::visitor::ActiveCfg;

use super::{
    CargoSettings, Folders, Local, Record, ScriptDoubt, Unit, cargo_home, changed_at, units_in,
};

/// A dependency as the manifest asks for it now.
#[derive(Clone)]
struct Ask {
    /// The name of the package.
    name: String,
    /// The key of the line, when it is not the name of the package.
    renamed: Option<String>,
    /// The features that the line asks for.
    features: BTreeSet<String>,
    /// Whether the features of the package that are on by default count.
    defaults: bool,
    /// The folder, for a `path` dependency.
    root: Option<PathBuf>,
    /// The version that the line asks for, when it asks for one.
    requirement: Option<String>,
}

impl Ask {
    /// The name under which the code of the dependent uses it (`extern`): the key of the line when it is
    /// another one than the name of the package, else the name of the library.
    fn extern_name(&self, package: &Package) -> String {
        self.renamed.clone().unwrap_or_else(|| package.lib.clone())
    }

    /// The features that the dependent turns on: those of the line, and those that are on by default.
    fn asked_features(&self, package: &Package) -> BTreeSet<String> {
        if self.defaults {
            self.features.union(&package.defaults).cloned().collect()
        } else {
            self.features.clone()
        }
    }
}

/// A package as the comparison needs it: its folder, the values of `CARGO_PKG_*` that Cargo keeps with a build,
/// what its manifest asks of its dependencies, and the packages whose units are joined to its build script.
#[derive(Clone)]
pub(super) struct Package {
    pub(super) name: String,
    pub(super) root: PathBuf,
    /// The version in the manifest.
    version: String,
    tracked: BTreeMap<&'static str, String>,
    /// With the folder, when it is a `path` dependency.
    neighbours: Vec<(String, Option<PathBuf>)>,
    /// The name of its library, as code uses it.
    lib: String,
    /// The features that the manifest declares, as Cargo lists them in a record (`declared_features`): those of
    /// `[features]`, and one for each optional dependency that no feature names with `dep:`.
    declared: BTreeSet<String>,
    /// The features that are on by default, and all that those turn on.
    defaults: BTreeSet<String>,
    /// The name under `links`, when the manifest has it.
    links: Option<String>,
    /// What every feature of the manifest turns on, as written (`digest/std` too).
    feature_lines: BTreeMap<String, Vec<String>>,
    /// The build dependencies for this platform.
    builds: Vec<Ask>,
    /// The other dependencies for this platform.
    normals: Vec<Ask>,
}

impl Package {
    /// `features`: the features that the package is built with, when they are known; they say whether an
    /// optional dependency is on. `None` when the manifest cannot be read.
    pub(super) fn load(root: &Path, features: Option<&[&str]>) -> Option<Self> {
        // `Manifest::from_path` fills in what the package takes from `[workspace.package]`. What is inherited
        // after that could not be filled in, and says nothing: the package cannot be read.
        let manifest = Manifest::from_path(root.join("Cargo.toml")).ok()?;
        let package = manifest.package.as_ref()?;
        let text = |own: &Option<Inheritable<String>>| match own {
            None => Some(String::new()),
            Some(Inheritable::Set(value)) => Some(value.clone()),
            Some(Inheritable::Inherited) => None,
        };
        let path = |own: &Option<Inheritable<PathBuf>>| match own {
            None => Some(String::new()),
            Some(Inheritable::Set(path)) => Some(path.to_string_lossy().into_owned()),
            Some(Inheritable::Inherited) => None,
        };
        let readme = |own: &Inheritable<OptionalFile>| match own {
            Inheritable::Set(OptionalFile::Path(path)) => Some(path.to_string_lossy().into_owned()),
            Inheritable::Set(_) => Some(String::new()),
            Inheritable::Inherited => None,
        };
        let authors = match &package.authors {
            Inheritable::Set(authors) => Some(authors.join(":")),
            Inheritable::Inherited => None,
        };
        let mut tracked = BTreeMap::new();
        tracked.insert("CARGO_PKG_DESCRIPTION", text(&package.description)?);
        tracked.insert("CARGO_PKG_HOMEPAGE", text(&package.homepage)?);
        tracked.insert("CARGO_PKG_REPOSITORY", text(&package.repository)?);
        tracked.insert("CARGO_PKG_LICENSE", text(&package.license)?);
        tracked.insert("CARGO_PKG_LICENSE_FILE", path(&package.license_file)?);
        tracked.insert("CARGO_PKG_AUTHORS", authors?);
        tracked.insert("CARGO_PKG_RUST_VERSION", text(&package.rust_version)?);
        tracked.insert("CARGO_PKG_README", readme(&package.readme)?);
        let lib = manifest
            .lib
            .as_ref()
            .and_then(|lib| lib.name.clone())
            .unwrap_or_else(|| package.name().replace('-', "_"));
        Some(Self {
            name: package.name().to_string(),
            root: root.to_path_buf(),
            version: package.version().to_string(),
            tracked,
            neighbours: neighbours(root, &manifest, package.name()),
            lib,
            declared: declared_features(&manifest),
            defaults: default_features(&manifest),
            links: package.links.clone(),
            feature_lines: manifest
                .features
                .iter()
                .map(|(name, list)| (name.clone(), list.clone()))
                .collect(),
            builds: asks(root, &manifest, features, true),
            normals: asks(root, &manifest, features, false),
        })
    }

    /// The value that Cargo compares for a variable that a build script read, or `None` when Cargo does not keep it.
    fn tracked(&self, key: &str) -> Option<String> {
        self.tracked.get(key).cloned()
    }

    /// The dependency on the package with this name, as the manifest asks for it: in the build dependencies
    /// when `build`, else in the others.
    fn ask_in(&self, name: &str, build: bool) -> Option<&Ask> {
        if build {
            self.builds.iter().find(|ask| ask.name == name)
        } else {
            self.normals.iter().find(|ask| ask.name == name)
        }
    }
}

/// The dependencies of the plain tables and of the `[target.*]` tables, with the key of each table.
fn tables(manifest: &Manifest, build: bool) -> Vec<(&str, &DepsSet)> {
    let plain = if build {
        &manifest.build_dependencies
    } else {
        &manifest.dependencies
    };
    let targets = manifest.target.iter().map(|(key, target)| {
        let table = if build {
            &target.build_dependencies
        } else {
            &target.dependencies
        };
        (key.as_str(), table)
    });
    std::iter::once(("", plain)).chain(targets).collect()
}

/// The features that the manifest declares, as Cargo lists them (`features` of `src/cargo/core/resolver/features.rs`:
/// an optional dependency is a feature of its own unless some feature names it with `dep:`).
fn declared_features(manifest: &Manifest) -> BTreeSet<String> {
    let mut declared: BTreeSet<String> = manifest.features.keys().cloned().collect();
    let all = tables(manifest, false)
        .into_iter()
        .chain(tables(manifest, true))
        .flat_map(|(_, table)| table.iter());
    for (key, dependency) in all {
        let named = manifest
            .features
            .values()
            .flatten()
            .any(|feature| feature == &format!("dep:{key}"));
        if dependency.optional() && !named {
            declared.insert(key.clone());
        }
    }
    declared
}

/// The features that are on by default: `default` and all that it turns on, when the manifest declares it.
fn default_features(manifest: &Manifest) -> BTreeSet<String> {
    if manifest.features.contains_key("default") {
        turned_on_by(manifest, &["default"])
    } else {
        BTreeSet::new()
    }
}

/// The features that `names` turn on, and all that those turn on. `dep:` lines are dependencies, not features,
/// and `other/feature` is a feature of another package: Cargo lists neither with the features of the unit.
fn turned_on_by(manifest: &Manifest, names: &[&str]) -> BTreeSet<String> {
    turned_on_by_lines(
        &manifest
            .features
            .iter()
            .map(|(name, list)| (name.clone(), list.clone()))
            .collect::<BTreeMap<_, _>>(),
        names,
    )
}

fn turned_on_by_lines(lines: &BTreeMap<String, Vec<String>>, names: &[&str]) -> BTreeSet<String> {
    let mut on = BTreeSet::new();
    let mut todo: Vec<&str> = names.to_vec();
    while let Some(name) = todo.pop() {
        if on.insert(name.to_string())
            && let Some(list) = lines.get(name)
        {
            todo.extend(
                list.iter()
                    .filter(|feature| is_feature(feature))
                    .map(String::as_str),
            );
        }
    }
    on
}

/// Whether a line of `[features]` names a feature of this package.
fn is_feature(name: &str) -> bool {
    !name.starts_with("dep:") && !name.contains('/')
}

/// The packages whose units are joined to a build script (`connect_run_custom_build_deps` of
/// `src/compiler/unit_dependencies.rs`): the package itself, the build dependencies of the script, and the packages
/// with `links` that the package depends on. The dependencies of every platform are among them, as Cargo's records
/// name the package and not the place of its line.
fn neighbours(root: &Path, manifest: &Manifest, own: &str) -> Vec<(String, Option<PathBuf>)> {
    let all = tables(manifest, false)
        .into_iter()
        .chain(tables(manifest, true))
        .flat_map(|(_, table)| table.iter());
    let others = all.map(|(key, dependency)| {
        let name = dependency.package().unwrap_or(key).to_string();
        let path = dependency
            .detail()
            .and_then(|detail| detail.path.as_ref())
            .map(|path| root.join(path));
        (name, path)
    });
    std::iter::once((own.to_string(), Some(root.to_path_buf())))
        .chain(others)
        .collect()
}

/// What the manifest asks for now of its build dependencies, or of its other ones: those of the plain table and of
/// the `[target.*]` tables for this platform. An optional dependency is asked for when a feature that is on turns
/// it on; when the features are not known, it counts as asked for.
fn asks(root: &Path, manifest: &Manifest, features: Option<&[&str]>, build: bool) -> Vec<Ask> {
    let mut asks: Vec<Ask> = Vec::new();
    for (key, dependency) in tables(manifest, build)
        .into_iter()
        .filter(|(key, _)| key.is_empty() || ActiveCfg::has_table(key).unwrap_or(true))
        .flat_map(|(_, table)| table.iter())
    {
        let on = features.is_none_or(|features| {
            features.iter().any(|feature| {
                manifest
                    .features
                    .get(*feature)
                    .is_some_and(|list| list.contains(key) || list.contains(&format!("dep:{key}")))
            })
        });
        if dependency.optional() && !on {
            continue;
        }
        let detail = dependency.detail();
        let name = dependency.package().unwrap_or(key).to_string();
        let renamed =
            (dependency.package().is_some() && name != *key).then(|| key.replace('-', "_"));
        let ask = Ask {
            name: name.clone(),
            renamed,
            features: detail.map_or_else(BTreeSet::new, |detail| {
                detail
                    .features
                    .iter()
                    .filter(|feature| is_feature(feature))
                    .cloned()
                    .collect()
            }),
            defaults: detail.is_none_or(|detail| detail.default_features),
            root: detail
                .and_then(|detail| detail.path.as_ref())
                .map(|path| root.join(path)),
            requirement: dependency
                .try_req()
                .ok()
                .filter(|req| !req.is_empty() && *req != "*")
                .map(ToString::to_string),
        };
        // A dependency that two tables name is one, with everything that both ask for.
        match asks.iter_mut().find(|other| other.name == name) {
            Some(other) => {
                other.features.extend(ask.features.iter().cloned());
                other.defaults = other.defaults || ask.defaults;
                other.root = other.root.clone().or(ask.root);
                other.requirement = other.requirement.clone().or(ask.requirement);
            }
            None => asks.push(ask),
        }
    }
    asks
}

/// What a unit is, from the name of its record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// The run of a build script.
    Run,
    /// The build of a build script.
    Script,
    /// Anything else that rustc made.
    Code,
}

impl Kind {
    fn of(file: &Path) -> Self {
        let name = file
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        match name {
            name if name.starts_with("run-build-script-") => Self::Run,
            name if name.starts_with("build-script-") => Self::Script,
            _ => Self::Code,
        }
    }
}

/// A package in `Cargo.lock`.
struct Locked {
    name: String,
    version: String,
    source: Option<String>,
}

/// The question whether Cargo runs the build scripts of a workspace again, with what is read more than once.
pub(super) struct Question<'a> {
    workspace: &'a Path,
    target: &'a Path,
    triple: &'a str,
    settings: &'a CargoSettings,
    /// The features that the package is read with.
    features: BTreeSet<String>,
    /// Under these folders Cargo does not look at the times of files (`find_stale_file`).
    skipped: Vec<PathBuf>,
    /// The flags of rustc for a unit of the host, as they are now, or why they cannot be named.
    host_rustflags: Result<Vec<String>, String>,
    /// The flags of rustc for a unit of the target, as they are now. A run of a script has the flags of the unit
    /// it runs for.
    target_rustflags: Vec<String>,
    /// The packages named under `[patch.*]` in the manifest of the workspace, or the file that could not be read.
    patched: Result<BTreeSet<String>, PathBuf>,
    /// The name of the package whose script is asked about.
    own: String,
    /// The packages of `Cargo.lock`, or the file that is not there or could not be read.
    lock: Result<Vec<Locked>, PathBuf>,
    /// By the name of the package.
    units: HashMap<String, Vec<Unit>>,
    /// By folder, and by the features of the unit when they are known (`None` when they are not, which is
    /// another question: an optional dependency counts as asked for then).
    packages: HashMap<(PathBuf, Option<BTreeSet<String>>), Option<Package>>,
    /// By the name of the package: where a package that is not a `path` dependency has its source.
    sources: HashMap<String, Option<PathBuf>>,
    /// The units that were found fresh, so that one that many need is read once.
    fresh: HashSet<PathBuf>,
}

impl<'a> Question<'a> {
    pub(super) fn new(
        workspace: &'a Path,
        folders: &'a Folders,
        triple: &'a str,
        host: Option<&str>,
        settings: &'a CargoSettings,
        features: BTreeSet<String>,
    ) -> Self {
        let skipped = cargo_home()
            .map(|home| ["git", "registry"].map(|part| home.join(part)).to_vec())
            .unwrap_or_default();
        let root = workspace_root(workspace);
        let lock_file = root.join("Cargo.lock");
        let lock = std::fs::read_to_string(&lock_file)
            .ok()
            .and_then(|text| toml::from_str::<toml::Value>(&text).ok())
            .and_then(|lock| locked_packages(&lock))
            .ok_or(lock_file);
        let manifest = root.join("Cargo.toml");
        let patched = Manifest::from_path(&manifest)
            .ok()
            .map(|manifest| {
                manifest
                    .patch
                    .values()
                    .flat_map(DepsSet::keys)
                    .cloned()
                    .collect()
            })
            .ok_or(manifest);
        Self {
            workspace,
            target: &folders.target,
            triple,
            settings,
            features,
            skipped,
            host_rustflags: settings
                .host_rustflags(host.unwrap_or(triple), cross_built(&folders.target)),
            target_rustflags: settings.target_rustflags(triple),
            patched,
            own: String::new(),
            lock,
            units: HashMap::new(),
            packages: HashMap::new(),
            sources: HashMap::new(),
            fresh: HashSet::new(),
        }
    }

    /// Why Cargo runs the script again whose output is in `unit`. When the records do not say, that is a reason
    /// too: the result counts as missing, not as fresh.
    pub(super) fn doubt(&mut self, unit: &Unit, package: &Package) -> Option<ScriptDoubt> {
        self.own = package.name.clone();
        let unread = || ScriptDoubt::Unread(unit.records.clone());
        let record = unit.record("run-build-script-").ok().flatten();
        let Some((record, _)) = record.filter(|(record, _)| !record.local.is_empty()) else {
            return Some(unread());
        };
        let Some(when) = changed_at(&unit.output) else {
            return Some(ScriptDoubt::InputChanged(unit.output.clone()));
        };
        let asked = self.features.clone();
        self.stale(&record, unit, Kind::Run, package, when, &asked)
    }

    /// `Fingerprint::compare` and `check_filesystem` of Cargo, for one unit and the units it needs, and the
    /// question whether the folder of the unit is the one that Cargo would make now. The units it needs come
    /// first: a doubt about the build of the script itself says more than one about its inputs. `asked` is the
    /// features that the dependent turns on in the package of this unit.
    #[allow(clippy::too_many_arguments)]
    fn stale(
        &mut self,
        record: &Record,
        unit: &Unit,
        kind_of_record: Kind,
        package: &Package,
        when: SystemTime,
        asked: &BTreeSet<String>,
    ) -> Option<ScriptDoubt> {
        if self.fresh.contains(&unit.records) {
            return None;
        }
        if let Some(doubt) = self.built_with_changed(record, unit, kind_of_record, package, asked) {
            return Some(doubt);
        }
        for (_, name, _, number) in &record.deps {
            let Some((other, other_package)) = self.unit_of(package, *number) else {
                return Some(ScriptDoubt::DependencyChanged(name.clone()));
            };
            let Ok(Some((other_record, other_file))) = other.any_record() else {
                return Some(ScriptDoubt::DependencyChanged(other_package.name.clone()));
            };
            let Some(made) = made_at(&other) else {
                return Some(ScriptDoubt::DependencyChanged(other_package.name.clone()));
            };
            let kind = Kind::of(&other_file);
            let from_build = kind_of_record == Kind::Script;
            let next = if other_package.name == package.name {
                asked.clone()
            } else {
                self.asked_of(package, &other_package, from_build)
            };
            if let Some(doubt) = self.needs_changed(
                &other_record,
                &other,
                kind,
                &other_package,
                package,
                from_build,
            ) {
                return Some(doubt);
            }
            if let Some(doubt) =
                self.stale(&other_record, &other, kind, &other_package, made, &next)
            {
                // What is wrong with a unit of another package is said with its name: its script is what this
                // one needs. That Cargo would build it as another unit stays what it is: the unit of this
                // script is another one too, and its result is not one of two answers.
                return Some(match doubt {
                    doubt @ ScriptDoubt::BuiltWith(_) => doubt,
                    _ if other_package.name == package.name => doubt,
                    _ => ScriptDoubt::DependencyChanged(other_package.name.clone()),
                });
            }
            // `StaleDependency`: what the unit made is newer than what this one did.
            if made > when {
                return Some(ScriptDoubt::DependencyChanged(other_package.name.clone()));
            }
        }
        for local in &record.local {
            match local {
                Local::Precalculated(text) => {
                    if let Some(doubt) = self.package_changed(unit, text, package, when) {
                        return Some(doubt);
                    }
                }
                Local::RerunIfChanged { paths } => {
                    for path in paths {
                        if let Some(doubt) = self.file_changed(&package.root, path, when) {
                            return Some(ScriptDoubt::InputChanged(doubt));
                        }
                    }
                }
                Local::RerunIfEnvChanged { var, val } => {
                    if self.value_of(var, package).as_deref() != val.as_deref() {
                        return Some(ScriptDoubt::EnvChanged(var.clone()));
                    }
                }
                Local::CheckDepInfo {} => {
                    if let Some(doubt) = self.sources_changed(unit, package) {
                        return Some(doubt);
                    }
                }
            }
        }
        self.fresh.insert(unit.records.clone());
        None
    }

    /// What the record says of the unit itself, against what is asked for now: the flags of rustc, and the
    /// features that the dependent turns on in the package.
    fn built_with_changed(
        &self,
        record: &Record,
        unit: &Unit,
        kind: Kind,
        package: &Package,
        asked: &BTreeSet<String>,
    ) -> Option<ScriptDoubt> {
        let host = (kind != Kind::Run).then_some(self.host_rustflags.as_ref());
        match host {
            Some(Err(why)) => return Some(ScriptDoubt::BuiltWith(why.clone())),
            Some(Ok(wanted)) if wanted != &record.rustflags => {
                return Some(ScriptDoubt::BuiltWith(format!(
                    "rustc was given {}, and {} now",
                    list(&record.rustflags),
                    list(wanted)
                )));
            }
            Some(Ok(_)) => {}
            None if self.target_rustflags != record.rustflags => {
                return Some(ScriptDoubt::BuiltWith(format!(
                    "rustc was given {}, and {} now",
                    list(&record.rustflags),
                    list(&self.target_rustflags)
                )));
            }
            None => {}
        }
        // A run of a script does not write its features down; the build of the script does.
        if kind == Kind::Run {
            return None;
        }
        let built = match features_of(record) {
            Some(built) => built,
            None => return Some(ScriptDoubt::Unread(unit.records.clone())),
        };
        let missing: Vec<_> = asked.difference(&built).cloned().collect();
        (!missing.is_empty()).then(|| {
            ScriptDoubt::BuiltWith(format!(
                "`{}` with the features {}, and the last build had {}",
                package.name,
                list(&missing),
                list(&built)
            ))
        })
    }

    /// What the record of a unit says against what is asked for now, for every unit that a script needs, as
    /// far as it goes: the line of the package whose record names the unit (`within`), and the lines of the
    /// unit's own package for what its record names. Cargo makes another unit when a dependency is asked for with
    /// other features, in another version or from another place, or is added or taken away (`compute_metadata`
    /// has the units it needs in it). `from_build`: whether the record that names the unit is that of the build
    /// of a script, whose dependencies are the build dependencies.
    fn needs_changed(
        &mut self,
        record: &Record,
        unit: &Unit,
        kind: Kind,
        package: &Package,
        within: &Package,
        from_build: bool,
    ) -> Option<ScriptDoubt> {
        if package.name != within.name {
            let Some(ask) = within.ask_in(&package.name, from_build) else {
                return Some(ScriptDoubt::BuiltWith(format!(
                    "`{}` was a {}dependency when the {} was built, and is not one now",
                    package.name,
                    if from_build { "build " } else { "" },
                    if from_build { "script" } else { "unit" }
                )));
            };
            let on = features_of(record).unwrap_or_default();
            // The build dependencies of this script are compared both ways. For what they ask for, only
            // what is missing is another unit for sure: Cargo builds one unit for all that ask for a
            // package, so its features may be more than this one line asks for.
            let both = from_build && within.name == self.own;
            if let Some(doubt) =
                self.built_with(unit, kind, record, ask, package, within, &on, both)
            {
                return Some(doubt);
            }
        }
        let asks = match kind {
            Kind::Script => &package.builds,
            Kind::Code | Kind::Run => &package.normals,
        };
        let mut asked: BTreeSet<String> = BTreeSet::new();
        let on = features_of(record).unwrap_or_default();
        let both = kind == Kind::Script && package.name == self.own;
        for ask in asks {
            // The package of a dependency that cannot be found says nothing about what Cargo would build.
            let Some(dep) = self.package_of(package, &ask.name) else {
                return Some(ScriptDoubt::DependencyChanged(ask.name.clone()));
            };
            // The run of a script is joined to the runs of the scripts of the packages with `links` it
            // depends on (`connect_run_custom_build_deps`).
            if kind == Kind::Run && dep.links.is_none() {
                continue;
            }
            let extern_name = ask.extern_name(&dep);
            let Some((_, _, _, number)) = record
                .deps
                .iter()
                .find(|(_, name, _, _)| *name == extern_name)
            else {
                return Some(ScriptDoubt::BuiltWith(format!(
                    "`{}` is a {}dependency now, and was not when the {} was built",
                    ask.name,
                    if kind == Kind::Script { "build " } else { "" },
                    if kind == Kind::Script {
                        "script"
                    } else {
                        "unit"
                    }
                )));
            };
            let Some((dep_unit, dep_package)) = self.unit_of(package, *number) else {
                return Some(ScriptDoubt::DependencyChanged(ask.name.clone()));
            };
            let Ok(Some((dep_record, dep_file))) = dep_unit.any_record() else {
                return Some(ScriptDoubt::DependencyChanged(ask.name.clone()));
            };
            if let Some(doubt) = self.built_with(
                &dep_unit,
                Kind::of(&dep_file),
                &dep_record,
                ask,
                &dep_package,
                package,
                &on,
                both,
            ) {
                return Some(doubt);
            }
            asked.insert(extern_name);
        }
        // What the record names and no line asks for now: Cargo makes a unit without it. The own build of
        // a script is named without a line.
        for (_, name, _, number) in record
            .deps
            .iter()
            .filter(|(_, name, _, _)| !asked.contains(name))
        {
            let own = self
                .unit_of(package, *number)
                .is_some_and(|(_, package_of)| package_of.name == package.name);
            if !own {
                return Some(ScriptDoubt::BuiltWith(format!(
                    "`{name}` was a {}dependency when the {} was built, and is not one now",
                    if kind == Kind::Script { "build " } else { "" },
                    if kind == Kind::Script {
                        "script"
                    } else {
                        "unit"
                    }
                )));
            }
        }
        None
    }

    /// Whether the unit that `within` asks for by `ask` is the one Cargo would build now: the features (both
    /// ways for `both`, else what is missing; a run does not write them), what a `path` dependency declares, the
    /// folder of a `path` dependency, and what `Cargo.lock` says.
    #[allow(clippy::too_many_arguments)]
    fn built_with(
        &self,
        unit: &Unit,
        kind: Kind,
        record: &Record,
        ask: &Ask,
        package: &Package,
        within: &Package,
        on: &BTreeSet<String>,
        both: bool,
    ) -> Option<ScriptDoubt> {
        let when = if kind == Kind::Script {
            "script"
        } else {
            "unit"
        };
        if kind != Kind::Run {
            // A feature that is on in the unit of `within` turns on what its line names in the package.
            // The line names it by its key: `digest/std`, or `digest?/std` if it does not turn the dependency on.
            let key = ask.renamed.as_ref().unwrap_or(&ask.name).replace('-', "_");
            let of_ask = |line: &String| {
                let (name, feature) = line.split_once('/')?;
                let name = name.trim_end_matches('?').replace('-', "_");
                (name == key).then(|| feature.to_string())
            };
            let mut wanted = ask.asked_features(package);
            let names: Vec<&str> = on.iter().map(String::as_str).collect();
            wanted.extend(
                turned_on_by_lines(&within.feature_lines, &names)
                    .iter()
                    .flat_map(|feature| within.feature_lines.get(feature))
                    .flatten()
                    .filter_map(of_ask),
            );
            let built = match features_of(record) {
                Some(built) => built,
                None => return Some(ScriptDoubt::Unread(unit.records.clone())),
            };
            let missing: Vec<_> = wanted.difference(&built).cloned().collect();
            if !missing.is_empty() {
                return Some(ScriptDoubt::BuiltWith(format!(
                    "`{}` with the features {}, and the last build had {}",
                    ask.name,
                    list(&missing),
                    list(&built)
                )));
            }
            // The other way, for the build dependencies of the script: a feature that the last build had
            // and nothing asks for now is another unit.
            let extra: Vec<_> = built.difference(&wanted).cloned().collect();
            if both && !extra.is_empty() {
                return Some(ScriptDoubt::BuiltWith(format!(
                    "`{}` with the features {} when the {when} was built, and {} asked for now",
                    ask.name,
                    list(&extra),
                    list(&wanted)
                )));
            }
        }
        // The folder of a `path` dependency is in the hash of its unit (`PackageId`): what rustc listed for the
        // unit says from where it was built.
        if let Some(root) = &ask.root
            && let Some(built_from) = source_of_unit(unit, self.workspace, self.target)
            && super::real_path(&built_from) != super::real_path(root)
        {
            return Some(ScriptDoubt::BuiltWith(format!(
                "`{}` was built from {}, and the manifest names {} now",
                ask.name,
                built_from.display(),
                root.display()
            )));
        }
        // What the manifest of a `path` dependency declares is in the hash of its unit.
        if ask.root.is_some() && kind != Kind::Run {
            let Ok(declared) = serde_json::from_str::<BTreeSet<String>>(&record.declared_features)
            else {
                return Some(ScriptDoubt::Unread(unit.records.clone()));
            };
            if declared != package.declared {
                return Some(ScriptDoubt::BuiltWith(format!(
                    "`{}` declares the features {} now, and {} when the {when} was built",
                    ask.name,
                    list(&package.declared),
                    list(&declared)
                )));
            }
        }
        self.ask_changed(ask, package, &within.root)
    }

    /// The package of a dependency: from the folder that the manifest names, else from where Cargo has its source.
    fn package_of(&mut self, within: &Package, name: &str) -> Option<Package> {
        let root = within
            .neighbours
            .iter()
            .find(|(other, _)| other == name)?
            .1
            .clone();
        let root = match root {
            Some(root) => root,
            None => self.source_of(name)?,
        };
        self.package(&root)
    }

    /// Whether `Cargo.lock` has the dependency that the manifest asks for now: a `path` dependency in the version
    /// of its manifest, a requirement met, and a package of a registry from the patch that `[patch]` names, or
    /// from the registry when nothing does.
    fn ask_changed(&self, ask: &Ask, package: &Package, within: &Path) -> Option<ScriptDoubt> {
        let lock = match &self.lock {
            Ok(lock) => lock,
            Err(file) => return Some(ScriptDoubt::Unread(file.clone())),
        };
        let locked: Vec<&Locked> = lock.iter().filter(|l| l.name == ask.name).collect();
        if locked.is_empty() {
            return Some(ScriptDoubt::BuiltWith(format!(
                "`{}` is asked for now, and `Cargo.lock` does not name it",
                ask.name
            )));
        }
        let versions = |locked: &[&Locked]| {
            list(
                &locked
                    .iter()
                    .map(|l| l.version.as_str())
                    .collect::<Vec<_>>(),
            )
        };
        if !locked.iter().any(|l| l.version == package.version) {
            let said = if ask.root.is_some() {
                format!("`{}` is version {} now", ask.name, package.version)
            } else {
                format!("`{}` was built in version {}", ask.name, package.version)
            };
            return Some(ScriptDoubt::BuiltWith(format!(
                "{said}, and `Cargo.lock` has {}",
                versions(&locked)
            )));
        }
        let Some(requirement) = &ask.requirement else {
            return None;
        };
        let mut met = Vec::new();
        let mut untold = false;
        for locked in &locked {
            match accepts(requirement, &locked.version) {
                Some(true) => met.push(*locked),
                Some(false) => {}
                // A requirement that is not understood here says nothing.
                None => untold = true,
            }
        }
        if met.is_empty() {
            // A requirement in a form that is not read here says nothing.
            return Some(if untold {
                ScriptDoubt::Unread(within.join("Cargo.toml"))
            } else {
                ScriptDoubt::BuiltWith(format!(
                    "`{}` is asked for in a version {} now, and `Cargo.lock` has {}",
                    ask.name,
                    requirement,
                    versions(&locked)
                ))
            });
        }
        let patched = match &self.patched {
            Ok(patched) => patched.contains(&ask.name),
            Err(file) => return Some(ScriptDoubt::Unread(file.clone())),
        };
        let from_patch = |l: &Locked| {
            l.source
                .as_deref()
                .is_some_and(|s| !s.starts_with("registry+"))
        };
        met.iter().any(|l| from_patch(l) != patched).then(|| {
            ScriptDoubt::BuiltWith(format!(
                "`{}` is {}named under `[patch]` now, and `Cargo.lock` has it {}",
                ask.name,
                if patched { "" } else { "not " },
                if patched {
                    "from the registry"
                } else {
                    "from a patch"
                }
            ))
        })
    }

    /// The features that `within` asks for in the package of `other`, as its dependency: a unit of `other` is
    /// another one when they change.
    fn asked_of(&self, within: &Package, other: &Package, build: bool) -> BTreeSet<String> {
        within
            .ask_in(&other.name, build)
            .map(|ask| ask.asked_features(other))
            .unwrap_or_default()
    }

    /// A file that the script named with `rerun-if-changed`, or that the build of the script read: the path of what
    /// is newer than `when`, if any. A folder counts with its newest file (`mtime_recursive` of
    /// `src/cargo-util/paths.rs`), and a file that is not there counts as changed (`MissingFile`).
    fn file_changed(&self, root: &Path, path: &Path, when: SystemTime) -> Option<PathBuf> {
        let full = root.join(path);
        if self.skipped.iter().any(|folder| full.starts_with(folder)) {
            return None;
        }
        match mtime_recursive(&full) {
            None => Some(full),
            Some((time, newest)) if time > when => Some(newest),
            _ => None,
        }
    }

    /// Whether Cargo has the package in its own folder, from the registry or from Git.
    fn from_cargo_home(&self, package: &Package) -> bool {
        self.skipped
            .iter()
            .any(|folder| package.root.starts_with(folder))
    }

    /// `find_stale_item` for `CheckDepInfo`: the sources of the unit against the time of its dep-info, and the
    /// variables that the build of the script read against their values now.
    fn sources_changed(&self, unit: &Unit, package: &Package) -> Option<ScriptDoubt> {
        let list = std::fs::read_dir(&unit.records)
            .into_iter()
            .flatten()
            .flatten()
            .map(|file| file.path())
            .find(|file| {
                file.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("dep-"))
            });
        let Some(list) = list else {
            return Some(ScriptDoubt::ScriptChanged(unit.records.clone()));
        };
        let Some(reference) = changed_at(&list) else {
            return Some(ScriptDoubt::ScriptChanged(list));
        };
        let Some(info) = std::fs::read(&list).ok().and_then(|bytes| decode(&bytes)) else {
            return Some(ScriptDoubt::ScriptChanged(list));
        };
        for (kind, path) in &info.files {
            let root = match kind {
                0 => package.root.as_path(),
                1 => self.target,
                _ => self.workspace,
            };
            if let Some(file) = self.file_changed(root, path, reference) {
                return Some(ScriptDoubt::ScriptChanged(file));
            }
        }
        for (key, val) in &info.env {
            if self.value_of(key, package).as_deref() != val.as_deref() {
                return Some(ScriptDoubt::EnvChanged(key.clone()));
            }
        }
        None
    }

    /// A script that named no input runs again when the newest file of its package is another one
    /// (`last_modified_file` of `src/sources/path.rs`). The listing here takes more than Cargo's: what `exclude`
    /// names in the manifest and what Git ignores count too. So a file of the package that was made after the run is
    /// a change, and otherwise the file that was the newest then has to be there still.
    fn package_changed(
        &self,
        unit: &Unit,
        text: &str,
        package: &Package,
        when: SystemTime,
    ) -> Option<ScriptDoubt> {
        // The form is `<seconds>.<nanoseconds>s (<path from the folder of the package>)`. A package from the
        // registry or from Git has its version or its commit there instead, and Cargo compares nothing else of
        // it (`check_filesystem` of `src/compiler/fingerprint/mod.rs`).
        let Some((_, path)) = text
            .strip_suffix(')')
            .and_then(|text| text.split_once("s ("))
        else {
            return (!self.from_cargo_home(package))
                .then(|| ScriptDoubt::Unread(unit.records.clone()));
        };
        let Some((newest, file)) = newest_in_package(&package.root) else {
            return Some(ScriptDoubt::InputChanged(package.root.clone()));
        };
        if newest > when {
            return Some(ScriptDoubt::InputChanged(file));
        }
        let then = if Path::new(path).is_absolute() {
            PathBuf::from(path)
        } else {
            package.root.join(path)
        };
        (!then.exists()).then_some(ScriptDoubt::InputChanged(then))
    }

    /// The value of a variable as Cargo compares it: what the manifest says for the `CARGO_PKG_*` that it keeps,
    /// else what the `[env]` table of the settings says, else the variable of this process.
    fn value_of(&self, key: &str, package: &Package) -> Option<String> {
        package
            .tracked(key)
            .or_else(|| self.settings.env.get(key).cloned())
            .or_else(|| std::env::var(key).ok())
    }

    /// The unit that Cargo's record names by the number of its fingerprint, and the package it is of.
    fn unit_of(&mut self, within: &Package, number: u64) -> Option<(Unit, Package)> {
        for (name, path) in &within.neighbours {
            let found = self
                .units_of(name)
                .iter()
                .find(|unit| unit.number() == Some(number))
                .cloned();
            if let Some(unit) = found {
                // A package of a registry is in a folder of its version: the unit says which one it was
                // built from.
                let root = match path {
                    Some(root) => root.clone(),
                    None => self.source_that_made(&unit, name)?,
                };
                // The features of the unit say whether an optional dependency of its package is on.
                let features = unit
                    .any_record()
                    .ok()
                    .flatten()
                    .and_then(|(record, _)| features_of(&record))
                    .unwrap_or_default();
                let package = self.package_with(&root, &features)?;
                return Some((unit, package));
            }
        }
        None
    }

    /// [`source_of_unit`] for each kind of unit of the package `name`. The run of a script keeps no list of sources, but
    /// its record names the script that ran, which has one.
    fn source_that_made(&mut self, unit: &Unit, name: &str) -> Option<PathBuf> {
        let (workspace, target) = (self.workspace, self.target);
        let own = source_of_unit(unit, workspace, target);
        own.or_else(|| {
            let (record, file) = unit.any_record().ok()??;
            if Kind::of(&file) != Kind::Run {
                return None;
            }
            let ran: Vec<u64> = record.deps.iter().map(|(.., number)| *number).collect();
            let units = self.units_of(name).iter();
            let mut scripts =
                units.filter(|one| one.number().is_some_and(|number| ran.contains(&number)));
            scripts.find_map(|script| source_of_unit(script, workspace, target))
        })
    }

    fn units_of(&mut self, name: &str) -> &[Unit] {
        self.units.entry(name.to_string()).or_insert_with(|| {
            let for_target = self.target.join(self.triple).join(super::PROFILE);
            let mut units = units_in(&for_target, name);
            units.extend(units_in(&self.target.join(super::PROFILE), name));
            units
        })
    }

    fn package(&mut self, root: &Path) -> Option<Package> {
        self.packages
            .entry((root.to_path_buf(), None))
            .or_insert_with(|| Package::load(root, None))
            .clone()
    }

    fn package_with(&mut self, root: &Path, features: &BTreeSet<String>) -> Option<Package> {
        self.packages
            .entry((root.to_path_buf(), Some(features.clone())))
            .or_insert_with(|| {
                let names = features.iter().map(String::as_str).collect::<Vec<_>>();
                Package::load(root, Some(&names))
            })
            .clone()
    }

    /// Where a package from the registry or from Git has its source: the first file that rustc listed for a unit
    /// of it is in it, and the nearest `Cargo.toml` above that file is its manifest.
    fn source_of(&mut self, name: &str) -> Option<PathBuf> {
        if let Some(source) = self.sources.get(name) {
            return source.clone();
        }
        let (workspace, target) = (self.workspace, self.target);
        let source = self
            .units_of(name)
            .iter()
            .find_map(|unit| source_of_unit(unit, workspace, target));
        self.sources.insert(name.to_string(), source.clone());
        source
    }
}

/// The folder of the package that a unit was built from: the first file of its sources that rustc listed is in
/// it, and the nearest `Cargo.toml` above that file is its manifest. What a build script made is left out. Rustc
/// lists a file of the workspace by its path from the folder of the workspace, which is where Cargo starts it.
fn source_of_unit(unit: &Unit, workspace: &Path, target: &Path) -> Option<PathBuf> {
    let lists = WalkDir::new(&unit.files).max_depth(1).into_iter().flatten();
    let list = lists
        .map(|entry| entry.into_path())
        .find(|file| file.extension().is_some_and(|ext| ext == "d"))?;
    let first = std::fs::read_to_string(list).ok()?;
    let first = super::files_of(&first)
        .into_iter()
        .map(|file| {
            if file.is_absolute() {
                file
            } else {
                workspace.join(file)
            }
        })
        .find(|file| !file.starts_with(target))?;
    first
        .ancestors()
        .find(|folder| folder.join("Cargo.toml").is_file())
        .map(Path::to_path_buf)
}

/// Whether a build with `--target` is in the folder of the target: a folder of a target in it, with a profile.
pub(super) fn cross_built(target: &Path) -> bool {
    std::fs::read_dir(target)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            entry.path().is_dir()
                && ["debug", "release"]
                    .iter()
                    .any(|profile| entry.path().join(profile).is_dir())
        })
}

/// The features that a record says the unit was built with, as Cargo writes them (`{:?}` of a sorted list). `None`
/// for a run of a script, which does not write them down.
fn features_of(record: &Record) -> Option<BTreeSet<String>> {
    serde_json::from_str(&record.features).ok()
}

/// The packages in `Cargo.lock`. `None` when one of them says neither name nor version.
fn locked_packages(lock: &toml::Value) -> Option<Vec<Locked>> {
    let packages = lock.get("package")?.as_array()?;
    packages
        .iter()
        .map(|package| {
            Some(Locked {
                name: package.get("name")?.as_str()?.to_string(),
                version: package.get("version")?.as_str()?.to_string(),
                source: package
                    .get("source")
                    .and_then(|source| source.as_str())
                    .map(ToString::to_string),
            })
        })
        .collect()
}

/// The folder of the workspace that `folder` is in: the nearest one, `folder` included, whose `Cargo.toml` has a
/// `[workspace]` table (`find_path` of `src/cargo/util/workspace.rs`). A `Cargo.toml` that cannot be read ends
/// the search, so that nothing below it is taken for the root.
pub(super) fn workspace_root(folder: &Path) -> PathBuf {
    folder
        .ancestors()
        .find(|folder| {
            Manifest::from_path(folder.join("Cargo.toml"))
                .map(|manifest| manifest.workspace.is_some())
                .unwrap_or(false)
        })
        .unwrap_or(folder)
        .to_path_buf()
}

/// Whether `version` is among the versions that a requirement of a manifest names, for the forms that are read
/// here: a number with one to three parts, which is `^`, and `=`, `^` and `~` before one. `None` for any other form.
fn accepts(requirement: &str, version: &str) -> Option<bool> {
    let numbers = |text: &str| -> Option<Vec<u32>> {
        text.split('.')
            .map(|part| part.parse::<u32>().ok())
            .collect()
    };
    let version = numbers(version)?;
    if version.len() != 3 {
        return None;
    }
    let mut results = Vec::new();
    for term in requirement.split(',') {
        let term = term.trim();
        let (kind, number) = match term.chars().next()? {
            '=' | '^' | '~' if term.len() > 1 => (&term[..1], &term[1..]),
            '0'..='9' => ("^", term),
            _ => return None,
        };
        let number = numbers(number)?;
        if number.is_empty() || number.len() > 3 {
            return None;
        }
        // The version below which nothing counts: the first part that is not zero is one more.
        let floor: Vec<u32> = number
            .iter()
            .copied()
            .chain([0; 3].into_iter().skip(number.len()))
            .collect();
        let first = number.iter().position(|part| *part != 0);
        let above = match kind {
            "=" => None,
            "~" => Some((number.len() - 1).min(1)),
            _ => Some(first.unwrap_or(number.len() - 1).min(number.len() - 1)),
        };
        let ceiling = |part: usize| {
            let mut above = [0; 3];
            above[..=part].copy_from_slice(&floor[..=part]);
            above[part] += 1;
            above
        };
        let within = match above {
            None => version.as_slice() == floor.as_slice(),
            Some(part) => {
                version.as_slice() >= floor.as_slice() && version.as_slice() < &ceiling(part)
            }
        };
        results.push(within);
    }
    (!results.is_empty()).then(|| results.into_iter().all(|within| within))
}

/// The items in words: `nothing`, `` `a` `` or `` `a`, `b` ``.
pub(super) fn list<'a, T: AsRef<str> + 'a>(items: impl IntoIterator<Item = &'a T>) -> String {
    let items: Vec<&str> = items.into_iter().map(AsRef::as_ref).collect();
    if items.is_empty() {
        return "nothing".to_string();
    }
    items
        .iter()
        .map(|item| format!("`{item}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

impl Unit {
    /// Any record of the unit, whatever Cargo built in it.
    fn any_record(&self) -> Result<Option<(Record, PathBuf)>, String> {
        self.record("")
    }

    /// The number of the fingerprint of the unit, as the records of the units that need it name it.
    fn number(&self) -> Option<u64> {
        let files = std::fs::read_dir(&self.records)
            .into_iter()
            .flatten()
            .flatten();
        let file = files
            .map(|file| file.path())
            .find(|file| file.extension().is_some_and(|ext| ext == "json"))?;
        let text = std::fs::read_to_string(file.with_extension("")).ok()?;
        u64::from_str_radix(text.trim(), 16)
            .ok()
            .map(|number| number.swap_bytes())
    }
}

/// When a unit made what it made: the time of its output, or of the newest file in its folder with the outputs.
pub(super) fn made_at(unit: &Unit) -> Option<SystemTime> {
    changed_at(&unit.output).or_else(|| {
        let files = WalkDir::new(&unit.out_dir).into_iter().flatten();
        files.filter_map(|entry| changed_at(entry.path())).max()
    })
}

/// The dep-info of a unit as Cargo keeps it (`EncodedDepInfo` of `src/compiler/fingerprint/dep_info.rs`): the files
/// that it read, with where each path starts (0: the package, 1: the build folder, 2: the workspace), and the
/// variables that the build of a script read, with the values of that run.
struct DepInfo {
    files: Vec<(u8, PathBuf)>,
    env: Vec<(String, Option<String>)>,
}

fn decode(bytes: &[u8]) -> Option<DepInfo> {
    let mut rest = Reader(bytes);
    // The marker tells the old form of rustc apart, then comes the version.
    rest.usize();
    if rest.u8()? != u8::MAX || rest.u8()? != 1 {
        return None;
    }
    let mut files = Vec::new();
    for _ in 0..rest.usize()? {
        let kind = rest.u8()?;
        if kind > 2 {
            return None;
        }
        let path = PathBuf::from(String::from_utf8_lossy(rest.bytes()?).into_owned());
        if rest.u8()? != 0 {
            // A checksum of the file, which is not read here: Cargo compares times.
            rest.take(8)?;
            rest.bytes()?;
        }
        files.push((kind, path));
    }
    let mut env = Vec::new();
    for _ in 0..rest.usize()? {
        let key = String::from_utf8_lossy(rest.bytes()?).into_owned();
        let value = match rest.u8()? {
            0 => None,
            1 => Some(String::from_utf8_lossy(rest.bytes()?).into_owned()),
            _ => return None,
        };
        env.push((key, value));
    }
    Some(DepInfo { files, env })
}

/// The rest of a file of Cargo, with its lengths: four bytes, the lowest one first.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (first, remaining) = self.0.split_at_checked(n)?;
        self.0 = remaining;
        Some(first)
    }

    fn usize(&mut self) -> Option<usize> {
        self.take(4)
            .map(|bytes| u32::from_le_bytes(bytes.try_into().expect("4 bytes")) as usize)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|bytes| bytes[0])
    }

    fn bytes(&mut self) -> Option<&'a [u8]> {
        self.usize().and_then(|n| self.take(n))
    }
}

/// The newest time in a file or a folder, as Cargo reads it for `rerun-if-changed` (`mtime_recursive` of
/// `src/cargo-util/paths.rs`): the folder itself and every file in it, with a link counted by its own time and by
/// that of what it points to. `None` when there is nothing there.
fn mtime_recursive(path: &Path) -> Option<(SystemTime, PathBuf)> {
    let time = |data: &std::fs::Metadata| data.modified().ok();
    let times = WalkDir::new(path)
        .follow_links(true)
        .into_iter()
        .filter_map(Result::ok);
    times
        .filter_map(|entry| {
            let target = entry.metadata().ok().and_then(|data| time(&data));
            let time = if entry.path_is_symlink() {
                let link = std::fs::symlink_metadata(entry.path())
                    .ok()
                    .and_then(|data| time(&data));
                Some(link?.max(target?))
            } else {
                target
            };
            time.map(|time| (time, entry.into_path()))
        })
        .max_by_key(|(time, _)| *time)
}

/// The newest file of a package and its path, as a listing that takes more than `list_files` of
/// `src/sources/path.rs`: the folder `target` of the package and other packages in it are left out, as by Cargo,
/// but not what the manifest excludes or Git ignores.
fn newest_in_package(root: &Path) -> Option<(SystemTime, PathBuf)> {
    let is_other_package = |entry: &walkdir::DirEntry| {
        entry.file_type().is_dir() && entry.depth() > 0 && entry.path().join("Cargo.toml").is_file()
    };
    let is_target = |entry: &walkdir::DirEntry| {
        entry.file_type().is_dir()
            && entry.depth() == 1
            && entry.file_name().to_str() == Some("target")
    };
    let files = WalkDir::new(root)
        .follow_links(true)
        .into_iter()
        .filter_entry(|entry| !is_other_package(entry) && !is_target(entry))
        .filter_map(Result::ok)
        // Folders do not count, only files and links.
        .filter(|entry| !entry.file_type().is_dir() || entry.path_is_symlink());
    files
        .filter_map(|entry| changed_at(entry.path()).map(|time| (time, entry.into_path())))
        .max_by_key(|(time, path)| (*time, path.clone()))
}
