//! The packages that others depend on: where the source of each is, and which macros it gives.
//!
//! A package is read when a macro name leads to it, and by the same steps as the package that is parsed
//! ([`super::Expansion`]). Of its files, only the names of its modules and macros are kept.
//!
//! Which version it is comes from `Cargo.lock`. A package that was downloaded by itself often has none, or one
//! with versions that are not on disk. Then it is the highest version on disk that the manifest takes, and what
//! its macros make is marked as a guess.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

use serde::Deserialize;
use walkdir::WalkDir;

use super::names::{Answer, Elsewhere, Line, Names, Question, Way};
use super::scope::Definition;
use super::version::{Requirement, Version};
use super::words::declarations;
use crate::discovery::build_script::cargo_home;
use crate::discovery::{
    CrateContext, DependencyMap as _, DependencySpec, library_context, workspace_folder,
};
use crate::parser::visitor::{AskedFeatures, read_macros};
use crate::resolve::module_tree::PathNormalize as _;

/// The number of a package in [`Packages`].
pub(crate) type Number = u32;

/// Packages that need no line in a manifest.
pub(super) const BUILT_IN: [&str; 5] = ["alloc", "core", "proc_macro", "std", "test"];

/// How a package is read. A later way costs more, and is only tried for a name that the ones before do not give
/// and that it can give.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Reading {
    /// Only its own macros are expanded. A `use` still leads to other packages.
    Alone,
    /// Macros of other packages too, since one of them can make the name.
    WithOthers,
    /// [`Self::Alone`] with all features. Something else in the build can ask for more than this package does.
    /// The caller compiles, so a macro that is there with some feature is the one it means.
    AllFeatures,
}

const READINGS: [Reading; 3] = [Reading::Alone, Reading::WithOthers, Reading::AllFeatures];

/// A package to be read, and how.
pub(super) type Needed = (Number, Reading);

/// The packages of all manifests that share one `Cargo.lock`.
pub(crate) struct Packages {
    cargo_home: Option<PathBuf>,
    lock_file: Option<PathBuf>,
    lock: OnceLock<Lock>,
    /// By name, those of the registries.
    on_disk: OnceLock<HashMap<String, Vec<(Version, PathBuf)>>>,
    known: RwLock<Vec<Arc<Package>>>,
}

/// One package with the features that some other one asks for.
struct Package {
    source: Source,
    asked: AskedFeatures,
    /// `None` if the package has no library.
    context: Option<CrateContext>,
    /// By [`Reading`].
    names: [OnceLock<Arc<Names>>; 3],
    /// See [`Self::declares`].
    declared: OnceLock<HashSet<String>>,
}

/// Where a package is.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Source {
    folder: PathBuf,
    /// Whether the build can have another version.
    is_guess: bool,
}

impl Source {
    fn sure(folder: PathBuf) -> Self {
        let is_guess = false;
        Self { folder, is_guess }
    }
}

/// What led to a question.
#[derive(Default)]
pub(super) struct Trail {
    /// The `use` lines from one package to the next.
    pub(super) lines: Vec<Line>,
    /// Whether only what [`Reading::Alone`] gives is wanted.
    pub(super) is_shallow: bool,
    /// See [`Question::is_derive`].
    pub(super) is_derive: bool,
}

impl Trail {
    pub(super) fn of(question: &Question) -> Self {
        Self {
            is_derive: question.is_derive,
            ..Self::default()
        }
    }
}

impl Package {
    fn label(&self) -> String {
        match &self.context {
            Some(context) => format!("{} {}", context.name, context.version),
            None => self.source.folder.display().to_string(),
        }
    }

    /// Whether some file declares a module or macro of this name, or a `use` brings it, with any features.
    fn declares(&self, name: &str) -> bool {
        let read = || {
            let files = WalkDir::new(&self.source.folder).into_iter().flatten();
            let files = files.filter(|file| file.path().extension().is_some_and(|e| e == "rs"));
            let texts = files.filter_map(|file| std::fs::read_to_string(file.path()).ok());
            let mut declared = HashSet::new();
            texts.for_each(|text| declared.extend(declarations(&text).map(str::to_string)));
            declared
        };
        self.declared.get_or_init(read).contains(name)
    }
}

/// A line in the dependency tables of a manifest, and the package that it leads to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Dependency {
    pub kind: DependencyKind,
    /// In the source: `md_5`, or the new name if the manifest gives one.
    pub name: String,
    /// In its own manifest: `md-5`.
    pub package: String,
    pub requirement: Option<String>,
    /// The version in `Cargo.lock`.
    pub locked: Option<String>,
    pub source: PackageSource,
    /// Where its source is on this machine. `None` if it is not there, or if no lock file says which version the build has.
    pub folder: Option<PathBuf>,
    pub is_optional: bool,
    /// The features that are asked for.
    pub features: Vec<String>,
}

/// Those of build scripts are not kept: no build script is parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DependencyKind {
    Normal,
    Dev,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PackageSource {
    Path,
    Git,
    Registry,
}

/// Who depends on a package.
pub(super) struct Dependent<'a> {
    pub(super) name: &'a str,
    pub(super) version: &'a str,
    pub(super) folder: &'a Path,
}

impl Packages {
    /// For a package, and others with the same [`Self::lock_file_of`].
    pub(crate) fn new(lock_file: Option<PathBuf>) -> Self {
        Self {
            cargo_home: cargo_home(),
            lock_file,
            lock: OnceLock::new(),
            on_disk: OnceLock::new(),
            known: RwLock::new(Vec::new()),
        }
    }

    /// The one of the workspace that the package is built in.
    pub(crate) fn lock_file_of(package: &CrateContext) -> Option<PathBuf> {
        let file = workspace_folder(&package.root_path).join("Cargo.lock");
        file.is_file().then_some(file)
    }

    fn get(&self, number: Number) -> Arc<Package> {
        let known = self.known.read().expect("no thread stops in between");
        known[number as usize].clone()
    }

    pub(super) fn folder(&self, number: Number) -> PathBuf {
        self.get(number).source.folder.clone()
    }

    pub(super) fn label(&self, number: Number) -> String {
        self.get(number).label()
    }

    pub(super) fn is_guess(&self, number: Number) -> bool {
        self.get(number).source.is_guess
    }

    /// Why a macro is not in the package.
    pub(super) fn why_missing(&self, number: Number) -> Elsewhere {
        let package = self.get(number);
        let label = package.label();
        let mut readings = package.names.iter().filter_map(OnceLock::get);
        match readings.find_map(|names| names.error()) {
            Some(error) => Elsewhere::Unreadable {
                package: label,
                error: error.clone(),
            },
            None => Elsewhere::Missing(label),
        }
    }

    /// The name of its library in the text of others.
    pub(super) fn library(&self, number: Number) -> Option<String> {
        let package = self.get(number);
        let library = package.context.as_ref()?.targets.first()?;
        Some(library.name.replace('-', "_"))
    }

    pub(super) fn edition(&self, number: Number) -> cargo_toml::Edition {
        let package = self.get(number);
        package
            .context
            .as_ref()
            .map_or_else(Default::default, |context| context.edition)
    }

    /// The package that a manifest means, or why it is not read.
    pub(super) fn find(
        &self,
        name: &str,
        spec: &DependencySpec,
        asked: AskedFeatures,
        dependent: &Dependent,
    ) -> Result<Number, Elsewhere> {
        let source = self.source_of(name, spec, dependent);
        let source = source.ok_or_else(|| Elsewhere::NotOnDisk(name.to_string()))?;
        let is_same = |package: &Arc<Package>| package.source == source && package.asked == asked;
        let known = self.known.read().expect("no thread stops in between");
        if let Some(number) = known.iter().position(is_same) {
            return Ok(number as Number);
        }
        drop(known);
        let builds_in = self.builds_in(dependent.folder);
        let context = library_context(&source.folder, &asked, builds_in);
        let context = context.map_err(|error| Elsewhere::Unreadable {
            package: name.to_string(),
            error: error.to_string(),
        })?;
        let mut known = self.known.write().expect("no thread stops in between");
        // Another thread may have been faster.
        let number = known.iter().position(is_same).unwrap_or_else(|| {
            known.push(Arc::new(Package {
                source: source.clone(),
                asked: asked.clone(),
                context,
                names: Default::default(),
                declared: OnceLock::new(),
            }));
            known.len() - 1
        });
        Ok(number as Number)
    }

    fn source_of(
        &self,
        name: &str,
        spec: &DependencySpec,
        dependent: &Dependent,
    ) -> Option<Source> {
        if let Some(path) = spec.path() {
            let folder = dependent.folder.join(path).normalize();
            return folder.is_dir().then(|| Source::sure(folder));
        }
        let requirement = Requirement::parse(spec.requirement().unwrap_or("*"));
        let takes = |version: &Version| requirement.as_ref().is_some_and(|r| r.takes(version));
        if let Some(locked) = self.lock().find(name, dependent, takes) {
            if let Some(revision) = locked.revision() {
                return self.in_checkouts(name, revision).map(Source::sure);
            }
            let folder = match &locked.source {
                Some(_) => self.in_registries(locked),
                None => self.patched(locked),
            };
            if let Some(folder) = folder {
                return Some(Source::sure(folder));
            }
        }
        if spec.git().is_some() {
            return None;
        }
        let versions = self.on_disk().get(name)?.iter();
        let highest = versions.filter(|(version, _)| takes(version)).max()?;
        Some(Source {
            folder: highest.1.clone(),
            is_guess: true,
        })
    }

    fn in_registries(&self, locked: &Locked) -> Option<PathBuf> {
        let version = Version::parse(&locked.version)?;
        let versions = self.on_disk().get(&locked.name)?.iter();
        let same = versions.filter(|(found, _)| *found == version);
        // Two registries can have it.
        same.map(|(_, folder)| folder).min().cloned()
    }

    /// The folder that a `[patch]` table of the workspace gives. The lock file has no source for such a package.
    fn patched(&self, locked: &Locked) -> Option<PathBuf> {
        let root = self.lock_file.as_ref()?.parent()?;
        let manifest = std::fs::read_to_string(root.join("Cargo.toml")).ok()?;
        let manifest: toml::Table = toml::from_str(&manifest).ok()?;
        let sources = manifest.get("patch")?.as_table()?.values();
        let patches = sources.filter_map(|source| source.as_table()).flatten();
        let mut folders = patches.filter_map(|(key, patch)| {
            let package = patch.get("package").and_then(|name| name.as_str());
            let folder = root.join(patch.get("path")?.as_str()?).normalize();
            (package.unwrap_or(key) == locked.name).then_some(folder)
        });
        // Two versions can be patched.
        folders.find(|folder| {
            let context = library_context(folder, &AskedFeatures::All, root);
            matches!(context, Ok(Some(context)) if context.version == locked.version)
        })
    }

    /// What the manifest of `context` depends on.
    pub(crate) fn dependencies_of(&self, context: &CrateContext) -> Vec<Dependency> {
        let dependent = Dependent {
            name: &context.name,
            version: &context.version,
            folder: &context.root_path,
        };
        let normal = context.dependencies().iter();
        let normal = normal.map(|(name, spec)| (DependencyKind::Normal, name, spec));
        let dev = context.dev_dependencies().iter();
        let dev = dev.map(|(name, spec)| (DependencyKind::Dev, name, spec));
        let all = normal.chain(dev).map(|(kind, name, spec)| {
            let package = spec.package().unwrap_or(name);
            let requirement = Requirement::parse(spec.requirement().unwrap_or("*"));
            let takes = |version: &Version| requirement.as_ref().is_some_and(|r| r.takes(version));
            let locked = self.lock().find(package, &dependent, takes);
            let folder = self.source_of(package, spec, &dependent);
            let folder = folder.filter(|source| !source.is_guess);
            Dependency {
                kind,
                name: name.replace('-', "_"),
                package: package.to_string(),
                requirement: spec.requirement().map(str::to_string),
                locked: locked.map(|locked| locked.version.clone()),
                source: match (spec.path(), spec.git()) {
                    (Some(_), _) => PackageSource::Path,
                    (None, Some(_)) => PackageSource::Git,
                    (None, None) => PackageSource::Registry,
                },
                folder: folder.map(|source| source.folder),
                is_optional: spec.is_optional() == Some(true),
                features: spec.features().unwrap_or_default().to_vec(),
            }
        });
        let mut all: Vec<_> = all.collect();
        all.sort_unstable();
        all
    }

    /// The workspace that all of them are built in. `package`: if there is no lock file.
    fn builds_in<'p>(&'p self, package: &'p Path) -> &'p Path {
        let lock_file = self.lock_file.as_deref();
        lock_file.and_then(Path::parent).unwrap_or(package)
    }

    fn lock(&self) -> &Lock {
        self.lock.get_or_init(|| {
            let text = self.lock_file.as_ref().map(std::fs::read_to_string);
            let lock = text.and_then(|text| toml::from_str(&text.ok()?).ok());
            lock.unwrap_or_default()
        })
    }

    fn on_disk(&self) -> &HashMap<String, Vec<(Version, PathBuf)>> {
        self.on_disk.get_or_init(|| {
            let mut found: HashMap<_, Vec<_>> = HashMap::new();
            let folders = |folder: &Path| std::fs::read_dir(folder).into_iter().flatten().flatten();
            let home = self.cargo_home.iter();
            let registries = home.flat_map(|home| folders(&home.join("registry/src")));
            for package in registries.flat_map(|registry| folders(&registry.path())) {
                if let Some((name, version)) = package.file_name().to_str().and_then(split_version)
                {
                    let versions = found.entry(name.to_string()).or_default();
                    versions.push((version, package.path()));
                }
            }
            found
        })
    }

    /// The folder of a package in the checkout of this revision.
    fn in_checkouts(&self, name: &str, revision: &str) -> Option<PathBuf> {
        let checkouts = self.cargo_home.as_ref()?.join("git/checkouts");
        let repositories = std::fs::read_dir(checkouts).ok()?.flatten();
        // Cargo names the folder by the first characters of the revision.
        let mut folders = repositories
            .flat_map(|repository| std::fs::read_dir(repository.path()).into_iter().flatten())
            .flatten()
            .filter(|folder| {
                let short = folder.file_name();
                short
                    .to_str()
                    .is_some_and(|short| revision.starts_with(short))
            });
        folders.find_map(|folder| {
            let files = WalkDir::new(folder.path()).sort_by_file_name();
            let files = files.into_iter().flatten();
            let mut manifests = files.filter(|file| file.file_name() == "Cargo.toml");
            manifests.find_map(|file| {
                let manifest: PackageName =
                    toml::from_str(&std::fs::read_to_string(file.path()).ok()?).ok()?;
                let is_it = manifest.package?.name == name;
                is_it.then(|| file.path().parent().map(Path::to_path_buf))?
            })
        })
    }

    /// What a question to this package gives. `name`: what the question ends in.
    fn ask<T>(
        &self,
        number: Number,
        name: &str,
        trail: &Trail,
        question: impl Fn(&Names) -> Answer<T>,
    ) -> Answer<T> {
        let package = self.get(number);
        if package.context.is_none() {
            return Answer::Unknown;
        }
        for reading in READINGS {
            let alone = package.names[Reading::Alone as usize].get();
            let can_give = match (reading, alone) {
                (Reading::Alone, _) => Answer::Found(true),
                _ if trail.is_shallow => return Answer::Unknown,
                (Reading::WithOthers, Some(alone)) => alone.others_can_make(self, name),
                _ => Answer::Found(package.declares(name)),
            };
            match can_give {
                Answer::Found(true) => {}
                Answer::Found(false) | Answer::Unknown => continue,
                Answer::Needs(needs) => return Answer::Needs(needs),
            }
            let Some(names) = package.names[reading as usize].get() else {
                return Answer::Needs(vec![(number, reading)]);
            };
            match question(names) {
                Answer::Unknown => {}
                answer => return answer,
            }
        }
        Answer::Unknown
    }

    /// See [`Names::can_declare`], for a macro of this package.
    pub(super) fn can_declare(&self, number: Number, definition: &Definition) -> bool {
        let package = self.get(number);
        let alone = package.names[Reading::Alone as usize].get();
        alone.is_none_or(|names| names.can_declare(definition))
    }

    /// See [`Names::words_to_declare`], for a macro of this package.
    pub(super) fn words_to_declare(
        &self,
        number: Number,
        definition: &Definition,
    ) -> Option<Vec<String>> {
        let package = self.get(number);
        let alone = package.names[Reading::Alone as usize].get();
        // It was found there.
        alone?.words_to_declare(definition)
    }

    /// The macro `path::name`, from the root of the package.
    pub(super) fn macro_in(
        &self,
        number: Number,
        path: &[String],
        name: &str,
        trail: &Trail,
    ) -> Answer<super::names::Meant> {
        self.ask(number, name, trail, |names| {
            names.macro_from_outside(self, path, name, trail)
        })
    }

    /// The module at `path`, from the root of the package. It can be one of another package.
    pub(super) fn module_in(&self, number: Number, path: &[String], trail: &Trail) -> Answer<Way> {
        let Some(name) = path.last() else {
            return Answer::Found(Way::Package(number, Vec::new()));
        };
        self.ask(number, name, trail, |names| {
            names.module_from_outside(self, path, trail)
        })
    }

    /// Reads a package. `above`: the packages that are being read and wait for this one.
    pub(super) fn read(&self, (number, reading): Needed, above: &[Number]) {
        let package = self.get(number);
        let place = &package.names[reading as usize];
        let Some(context) = package.context.as_ref().filter(|_| place.get().is_none()) else {
            return;
        };
        let mut context = context.clone();
        if reading == Reading::AllFeatures
            && let Ok(Some(all)) = library_context(
                &package.source.folder,
                &AskedFeatures::All,
                self.builds_in(&package.source.folder),
            )
        {
            context.cfg = all.cfg;
        }
        let mut above = above.to_vec();
        above.push(number);
        let as_dependency = AsDependency {
            number,
            expands_others: reading == Reading::WithOthers,
            above,
        };
        let names = read_macros(&context, self, as_dependency);
        // Another thread may have been faster, with the same result.
        let _ = place.set(Arc::new(names));
    }
}

/// What is different for a package that is only read for its macros.
#[derive(Debug, Clone)]
pub(crate) struct AsDependency {
    pub(super) number: Number,
    /// Whether it is expanded with the macros of its own dependencies.
    pub(super) expands_others: bool,
    /// This package and those that wait for it. Cargo refuses a circle, but a manifest can have one.
    pub(super) above: Vec<Number>,
}

/// `name-1.2.3`. The name can have parts such as `-5`, the version can have `-alpha.1`.
fn split_version(folder: &str) -> Option<(&str, Version)> {
    let mut dashes = folder.match_indices('-');
    dashes.find_map(|(at, _)| Some((&folder[..at], Version::parse(&folder[at + 1..])?)))
}

#[derive(Deserialize)]
struct PackageName {
    package: Option<Named>,
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

/// `Cargo.lock`
#[derive(Default, Deserialize)]
struct Lock {
    #[serde(default)]
    package: Vec<Locked>,
}

#[derive(Deserialize)]
struct Locked {
    name: String,
    version: String,
    source: Option<String>,
    /// `name`, `name version` or `name version (source)`: as much as is needed to be clear.
    #[serde(default)]
    dependencies: Vec<String>,
}

impl Locked {
    /// Of a repository: `git+https://..#revision`.
    fn revision(&self) -> Option<&str> {
        let source = self.source.as_ref()?.strip_prefix("git+")?;
        Some(source.rsplit_once('#')?.1)
    }
}

impl Lock {
    /// The version of a dependency. If the file does not have the one that depends on it, it is that of
    /// another project.
    fn find(
        &self,
        name: &str,
        dependent: &Dependent,
        takes: impl Fn(&Version) -> bool,
    ) -> Option<&Locked> {
        let is_dependent = |package: &&Locked| {
            package.name == dependent.name && package.version == dependent.version
        };
        let dependent = self.package.iter().find(is_dependent)?;
        let listed: BTreeSet<_> = dependent
            .dependencies
            .iter()
            .filter_map(|entry| {
                let mut parts = entry.split(' ');
                (parts.next() == Some(name)).then(|| parts.next())
            })
            .collect();
        let named = self.package.iter().filter(|package| package.name == name);
        let mut listed = named.filter(|package| {
            listed.contains(&None) || listed.contains(&Some(package.version.as_str()))
        });
        // One package can depend on two versions of another, each with a name of its own.
        listed.find(|package| {
            package.revision().is_some()
                || Version::parse(&package.version).is_some_and(|v| takes(&v))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_of_the_registry_is_a_name_and_a_version() {
        let split = |folder| split_version(folder).map(|(name, _)| name);
        assert_eq!(split("bitflags-2.9.1"), Some("bitflags"));
        assert_eq!(split("md-5-0.10.6"), Some("md-5"));
        assert_eq!(split("pin-project-1.0.0-alpha.1"), Some("pin-project"));
        assert_eq!(split("wasi-0.11.0+wasi-snapshot-preview1"), Some("wasi"));
        assert_eq!(split("nothing"), None);
    }

    #[test]
    fn the_lock_file_says_which_version_a_package_has() {
        let lock: Lock = toml::from_str(
            r#"
            [[package]]
            name = "app"
            version = "0.1.0"
            dependencies = ["bits 1.3.2", "bits 2.9.1", "only"]
            [[package]]
            name = "other"
            version = "0.1.0"
            dependencies = ["bits 1.3.2"]
            [[package]]
            name = "bits"
            version = "1.3.2"
            source = "registry+https://github.com/rust-lang/crates.io-index"
            [[package]]
            name = "bits"
            version = "2.9.1"
            [[package]]
            name = "only"
            version = "0.3.0"
            source = "git+https://example.com/only?branch=main#0123456789abcdef"
            "#,
        )
        .expect("reads");
        let find = |dependent: &str, version: &str, name: &str, asks: &str| {
            let folder = Path::new("");
            let dependent = Dependent {
                name: dependent,
                version,
                folder,
            };
            let asks = Requirement::parse(asks).unwrap();
            let found = lock.find(name, &dependent, |version| asks.takes(version));
            found.map(|found| found.version.as_str())
        };
        assert_eq!(find("app", "0.1.0", "bits", "1.0"), Some("1.3.2"));
        assert_eq!(find("app", "0.1.0", "bits", "2"), Some("2.9.1"));
        assert_eq!(find("other", "0.1.0", "bits", "1"), Some("1.3.2"));
        assert_eq!(find("app", "0.1.0", "only", "*"), Some("0.3.0"));
        // Not the same project, or not a dependency.
        assert_eq!(find("app", "0.2.0", "bits", "1.0"), None);
        assert_eq!(find("other", "0.1.0", "only", "*"), None);
        assert_eq!(lock.package[4].revision(), Some("0123456789abcdef"));
    }

    /// Three versions of `bits` are on disk, and the lock file names two of them.
    #[test]
    fn the_lock_file_comes_before_the_highest_version_on_disk() {
        let home = tempfile::tempdir().expect("a folder");
        let registry = home.path().join("registry/src/index");
        for folder in ["bits-1.3.2", "bits-1.4.0", "bits-2.9.1", "bits-extra-1.9.0"] {
            std::fs::create_dir_all(registry.join(folder)).expect("a folder");
        }
        let lock_file = home.path().join("Cargo.lock");
        let lock = r#"
            [[package]]
            name = "app"
            version = "0.1.0"
            dependencies = ["bits 1.3.2", "bits 2.9.1", "far"]
            [[package]]
            name = "bits"
            version = "1.3.2"
            source = "registry+https://github.com/rust-lang/crates.io-index"
            [[package]]
            name = "bits"
            version = "2.9.1"
            source = "registry+https://github.com/rust-lang/crates.io-index"
            [[package]]
            name = "far"
            version = "0.1.0"
            source = "registry+https://github.com/rust-lang/crates.io-index"
        "#;
        std::fs::write(&lock_file, lock).expect("a file");
        let mut packages = Packages::new(Some(lock_file));
        packages.cargo_home = Some(home.path().to_path_buf());
        let folder = |packages: &Packages, dependent: &str, name: &str, asks: &str| {
            let dependent = Dependent {
                name: dependent,
                version: "0.1.0",
                folder: home.path(),
            };
            let spec = DependencySpec::Version(asks.to_string());
            let source = packages.source_of(name, &spec, &dependent)?;
            let folder = source.folder.file_name()?.to_str()?.to_string();
            Some((folder, source.is_guess))
        };
        let bits = |version: &str| Some((format!("bits-{version}"), false));
        let guess = |version: &str| Some((format!("bits-{version}"), true));
        assert_eq!(folder(&packages, "app", "bits", "1"), bits("1.3.2"));
        assert_eq!(folder(&packages, "app", "bits", "2.0"), bits("2.9.1"));
        // Not in the lock file, so it is of another project.
        assert_eq!(folder(&packages, "other", "bits", "1"), guess("1.4.0"));
        assert_eq!(
            folder(&packages, "other", "bits", ">=1.3, <1.4"),
            guess("1.3.2")
        );
        assert_eq!(folder(&packages, "other", "bits", "3"), None);
        assert_eq!(folder(&packages, "app", "far", "*"), None);
    }
}
