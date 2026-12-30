//! The packages that others depend on: where the source of each is, and which macros it gives.
//!
//! A package is read when a macro name leads to it, and by the same steps as the package that is parsed
//! ([`super::Expansion`]). Of its files, only the names of its modules and macros are kept.
//!
//! Which version it is comes from `Cargo.lock`. A package that was downloaded by itself often has none, or one
//! with versions that are not on disk. Then it is the highest version on disk that the manifest takes, and what
//! its macros make is marked as a guess.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::SystemTime;

use serde::Deserialize;
use walkdir::WalkDir;

use super::names::{Answer, Elsewhere, Line, Names, Way};
use super::scope::Definition;
use super::version::{Requirement, Version};
use super::words::declarations;
use crate::discovery::{CrateContext, DependencySpec, library_context};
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

/// What was read of the packages that others depend on, kept from one scan to the next for as long as the caller
/// holds this. It has the packages of the last scan only, so another workspace replaces them.
///
/// A scan takes them out and gives them back at its end. A second one at the same time finds nothing and reads for
/// itself. So nobody sees what another scan is changing.
///
/// Cargo never changes a package that it has downloaded, so those stay. Each scan reads all others again, such as
/// those with a `path`, and with them every package that leads to one.
pub struct KnownPackages {
    cargo_home: Option<PathBuf>,
    kept: Mutex<Vec<Packages>>,
}

impl Default for KnownPackages {
    /// Those in the folder of Cargo that the environment names.
    fn default() -> Self {
        let home = std::env::var_os("CARGO_HOME").map(PathBuf::from);
        let home = home.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".cargo")));
        Self {
            cargo_home: home,
            kept: Mutex::default(),
        }
    }
}

impl fmt::Debug for KnownPackages {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KnownPackages").finish_non_exhaustive()
    }
}

impl KnownPackages {
    /// Those in another folder of Cargo.
    pub fn in_home(cargo_home: PathBuf) -> Self {
        Self {
            cargo_home: Some(cargo_home),
            kept: Mutex::default(),
        }
    }

    pub(crate) fn scan(&self) -> Scan<'_> {
        let open = Mutex::default();
        Scan { known: self, open }
    }

    fn take(&self, lock_file: &Option<PathBuf>) -> Option<Packages> {
        let mut known = self.kept.lock().expect("no thread stops in between");
        let place = known.iter().position(|one| one.lock_file == *lock_file)?;
        Some(known.swap_remove(place))
    }
}

/// One scan. Packages do not change in between, as far as it sees.
pub(crate) struct Scan<'a> {
    known: &'a KnownPackages,
    open: Mutex<Vec<Arc<Packages>>>,
}

impl Scan<'_> {
    /// The packages that this one can depend on.
    pub(crate) fn packages_of(&self, package: &CrateContext) -> Arc<Packages> {
        let lock_file = Packages::lock_file_of(package);
        let mut open = self.open.lock().expect("no thread stops in between");
        if let Some(packages) = open.iter().find(|one| one.lock_file == lock_file) {
            return packages.clone();
        }
        let kept = self.known.take(&lock_file).and_then(Packages::still_valid);
        let packages = Arc::new(
            kept.unwrap_or_else(|| Packages::new(lock_file, self.known.cargo_home.clone())),
        );
        open.push(packages.clone());
        packages
    }
}

impl Drop for Scan<'_> {
    fn drop(&mut self) {
        // What a panic has left can be half done.
        let (Ok(open), false) = (self.open.get_mut(), std::thread::panicking()) else {
            return;
        };
        let packages: Vec<_> = open.drain(..).filter_map(Arc::into_inner).collect();
        if !packages.is_empty()
            && let Ok(mut kept) = self.known.kept.lock()
        {
            *kept = packages;
        }
    }
}

/// The packages of all manifests that share one `Cargo.lock`.
pub(crate) struct Packages {
    cargo_home: Option<PathBuf>,
    lock_file: Option<PathBuf>,
    lock: OnceLock<Lock>,
    /// By name, those of the registries.
    on_disk: OnceLock<HashMap<String, Vec<(Version, PathBuf)>>>,
    /// By [`Number`]. `None` for one that has to be read again: then no other one here has its number.
    known: RwLock<Vec<Option<Arc<Package>>>>,
    /// How everything was that decides which package a name means.
    marks: Vec<(PathBuf, Option<Mark>)>,
    /// Whether some folder outside of `cargo_home` was missing or not readable. That can change unnoticed.
    has_absent: AtomicBool,
}

/// Something that is different after a change.
#[derive(Debug, PartialEq, Eq)]
enum Mark {
    Text(Vec<u8>),
    /// A folder has a new time when something is added or removed in it.
    Folder(SystemTime),
}

impl Mark {
    fn of(path: &Path) -> Option<Self> {
        match path.is_dir() {
            true => path.metadata().ok()?.modified().ok().map(Self::Folder),
            false => std::fs::read(path).ok().map(Self::Text),
        }
    }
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
    /// Whether it is a finished download of Cargo.
    is_final: bool,
}

/// What led to a question.
#[derive(Default)]
pub(super) struct Trail {
    /// The `use` lines from one package to the next.
    pub(super) lines: Vec<Line>,
    /// Whether only what [`Reading::Alone`] gives is wanted.
    pub(super) is_shallow: bool,
}

impl Package {
    /// The packages that a name in this one was found to lead to.
    fn leads_to(&self) -> impl Iterator<Item = Number> {
        let read = self.names.iter().filter_map(OnceLock::get);
        read.flat_map(|names| names.found_packages())
    }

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

/// Who depends on a package.
pub(super) struct Dependent<'a> {
    pub(super) name: &'a str,
    pub(super) version: &'a str,
    pub(super) folder: &'a Path,
}

impl Packages {
    /// For a package, and others with the same [`Self::lock_file_of`].
    fn new(lock_file: Option<PathBuf>, cargo_home: Option<PathBuf>) -> Self {
        let manifest = lock_file
            .as_ref()
            .map(|file| file.with_file_name("Cargo.toml"));
        let mut deciding: Vec<_> = lock_file.iter().cloned().chain(manifest).collect();
        for place in ["registry/src", "git/checkouts"] {
            let place = cargo_home.as_ref().map(|home| home.join(place));
            deciding.extend(place.iter().flat_map(|place| folders(place)));
            deciding.extend(place);
        }
        let marks = deciding.into_iter().map(|path| {
            let mark = Mark::of(&path);
            (path, mark)
        });
        Self {
            // Before anything else is read, so that a later change is seen.
            marks: marks.collect(),
            cargo_home,
            lock_file,
            lock: OnceLock::new(),
            on_disk: OnceLock::new(),
            known: RwLock::new(Vec::new()),
            has_absent: AtomicBool::new(false),
        }
    }

    /// What of this holds for a new scan. `None` if a name can lead to another package now.
    fn still_valid(mut self) -> Option<Self> {
        let is_same = |(path, mark): &(PathBuf, Option<Mark>)| Mark::of(path) == *mark;
        if *self.has_absent.get_mut() || !self.marks.iter().all(is_same) {
            return None;
        }
        let known = self.known.get_mut().expect("no thread stops in between");
        let is_open = |package: &Option<Arc<Package>>| package.is_none();
        let can_change = |package: &Arc<Package>| !package.source.is_final;
        for place in known.iter_mut() {
            place.take_if(|package| can_change(package));
        }
        // What leads to one of these can mean something else too.
        let mut dropped = true;
        while std::mem::take(&mut dropped) {
            let absent: Vec<bool> = known.iter().map(is_open).collect();
            for place in known.iter_mut() {
                let leads_there = |package: &mut Arc<Package>| {
                    package.leads_to().any(|number| absent[number as usize])
                };
                dropped |= place.take_if(leads_there).is_some();
            }
        }
        Some(self)
    }

    /// The nearest one from the folder of the package upwards, as a workspace has it in its root.
    fn lock_file_of(package: &CrateContext) -> Option<PathBuf> {
        let folders = package.root_path.ancestors();
        let mut files = folders.map(|folder| folder.join("Cargo.lock"));
        files.find(|file| file.is_file())
    }

    fn get(&self, number: Number) -> Arc<Package> {
        let known = self.known.read().expect("no thread stops in between");
        let package = known[number as usize].clone();
        package.expect("what leads to a package is dropped with it")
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
        let is_same = |package: &Option<Arc<Package>>| {
            package
                .as_ref()
                .is_some_and(|package| package.source == source && package.asked == asked)
        };
        let known = self.known.read().expect("no thread stops in between");
        if let Some(number) = known.iter().position(is_same) {
            return Ok(number as Number);
        }
        drop(known);
        let context = library_context(&source.folder, &asked);
        let context = context.map_err(|error| {
            self.note_absent();
            Elsewhere::Unreadable {
                package: name.to_string(),
                error: error.to_string(),
            }
        })?;
        let mut known = self.known.write().expect("no thread stops in between");
        // Another thread may have been faster.
        if let Some(number) = known.iter().position(is_same) {
            return Ok(number as Number);
        }
        let package = Some(Arc::new(Package {
            source,
            asked,
            context,
            names: Default::default(),
            declared: OnceLock::new(),
        }));
        let number = known.iter().position(Option::is_none);
        let number = number.unwrap_or(known.len());
        match known.get_mut(number) {
            Some(place) => *place = package,
            None => known.push(package),
        }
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
            if !folder.is_dir() {
                self.note_absent();
                return None;
            }
            return Some(self.sure(folder));
        }
        let requirement = Requirement::parse(spec.requirement().unwrap_or("*"));
        let takes = |version: &Version| requirement.as_ref().is_some_and(|r| r.takes(version));
        if let Some(locked) = self.lock().find(name, dependent, takes) {
            if let Some(revision) = locked.revision() {
                let folder = self.in_checkouts(name, revision)?;
                return Some(self.sure(folder));
            }
            let folder = match &locked.source {
                Some(_) => self.in_registries(locked),
                None => {
                    let folder = self.patched(locked);
                    if folder.is_none() {
                        self.note_absent();
                    }
                    folder
                }
            };
            if let Some(folder) = folder {
                return Some(self.sure(folder));
            }
        }
        if spec.git().is_some() {
            return None;
        }
        let versions = self.on_disk().get(name)?.iter();
        let highest = versions.filter(|(version, _)| takes(version)).max()?;
        Some(Source {
            is_guess: true,
            ..self.sure(highest.1.clone())
        })
    }

    fn sure(&self, folder: PathBuf) -> Source {
        // Cargo writes this file last. A copy of the package elsewhere has it too, and is there to be changed.
        let mut around = folder.ancestors();
        let has_mark = around.any(|folder| folder.join(".cargo-ok").is_file());
        let home = self.cargo_home.as_ref();
        let is_download = home.is_some_and(|home| {
            ["registry/src", "git/checkouts"]
                .iter()
                .any(|place| folder.starts_with(home.join(place)))
        });
        Source {
            folder,
            is_guess: false,
            is_final: is_download && has_mark,
        }
    }

    /// See [`Self::has_absent`].
    fn note_absent(&self) {
        self.has_absent.store(true, Ordering::Relaxed);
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
            let context = library_context(folder, &AskedFeatures::All);
            matches!(context, Ok(Some(context)) if context.version == locked.version)
        })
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
            let home = self.cargo_home.iter();
            let registries = home.flat_map(|home| folders(&home.join("registry/src")));
            for package in registries.flat_map(|registry| folders(&registry)) {
                let name = package.file_name().and_then(|name| name.to_str());
                if let Some((name, version)) = name.and_then(split_version) {
                    let versions = found.entry(name.to_string()).or_default();
                    versions.push((version, package.clone()));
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
            && let Ok(Some(all)) = library_context(&package.source.folder, &AskedFeatures::All)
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

/// What is in a folder.
fn folders(folder: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries.map(|entry| entry.path())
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
        let packages = Packages::new(Some(lock_file), Some(home.path().to_path_buf()));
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
