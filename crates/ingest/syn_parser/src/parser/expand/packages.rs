//! The packages that others depend on: where the source of each is, and which macros it gives.
//!
//! A package is read when a macro name leads to it, and by the same steps as the package that is parsed
//! ([`super::Expansion`]). Of its files, only the names of its modules and macros are kept.
//!
//! Which one it is comes from `Cargo.lock`: name, version and source. If two fit, or a setting can put another in its place that
//! the file does not show, it is a guess too. A package that was downloaded by itself often has none, or one
//! with versions that are not on disk. Then it is the highest version on disk that the manifest takes, and what
//! its macros make is marked as a guess.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::SystemTime;

use ploke_core::file_hash::{FileHash, InputsHash};
use ploke_mbe::{ComparedRustc, ModelledDerive, is_same_with};
use serde::Deserialize;
use walkdir::WalkDir;

use super::built::BuiltPackage;
use super::features::{Build, BuildFeatures, Part, Selection};
use super::names::{Answer, Elsewhere, Line, NameKind, Names, Question, Way, asked_of};
use super::scope::Definition;
use super::version::{Requirement, Version};
use super::words::declarations;
use crate::discovery::build_script::{BuildScript, cargo_home, config_files, known_rustc};
use crate::discovery::{
    CrateContext, DependencyMap as _, DependencySpec, library_context, workspace_folder,
};
use crate::error::SynParserError;
use crate::parser::macro_records::MacroRecords;
use crate::parser::std_source::{StdCfg, StdRecords, ToBeMade, UsedStd};
use crate::parser::visitor::rustversion::Versions;
use crate::parser::visitor::{AskedFeatures, read_macros};
use crate::resolve::impls::{NoRecord, RecordFolders, Unmade};
use crate::resolve::module_tree::PathNormalize as _;

/// The number of a package in [`Packages`].
pub(crate) type Number = u32;

/// Rust takes it in a name, and Cargo does not take it in that of a package.
const IN_UNIQUE_NAMES: char = '·';

/// Whether it is one of [`Packages::unique_name`].
pub(crate) fn is_unique_name(name: &str) -> bool {
    name.contains(IN_UNIQUE_NAMES)
}

/// Packages that need no line in a manifest.
pub(crate) const BUILT_IN: [&str; 5] = ["alloc", "core", "proc_macro", "std", "test"];

/// How a package is read. A later way costs more, and is only tried for a name that the ones before do not give
/// and that it can give.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Reading {
    /// Only the file of its library and the files with `#[macro_use]`, for a procedural macro that a `use` there names.
    /// See [`Trail::at_root`].
    Root,
    /// Only its own macros are expanded. A `use` still leads to other packages.
    Alone,
    /// Macros of other packages too, since one of them can make the name.
    WithOthers,
    /// [`Self::Alone`] with all features, if those of the build are not known for sure. The caller compiles, so a
    /// macro that is there with some feature is the one it means.
    AllFeatures,
}

const READINGS: [Reading; 3] = [Reading::Alone, Reading::WithOthers, Reading::AllFeatures];

/// A package to be read, and how.
pub(super) type Needed = (Number, Reading);

/// A file that cannot be read, or is missing.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct UnreadFile {
    pub path: PathBuf,
    /// For [`Lost::StdTypes`] whole sentences, with what to do about it.
    pub error: String,
    pub lost: Lost,
}

/// What ploke knows less of without a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Lost {
    /// `Cargo.lock` or `Cargo.toml`: which versions and features of other packages are used.
    Packages,
    /// The record of the standard library.
    StdTypes,
}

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
    std: Option<StdRecords>,
    records: Option<PathBuf>,
    unmade: Mutex<Vec<Unmade>>,
    /// Those that a process was started for already.
    tried: Mutex<BTreeSet<NoRecord>>,
}

impl Default for KnownPackages {
    /// Those in the folder of Cargo that the environment names. Without records of the standard library, so that the result
    /// is the same on each machine: see [`Self::with_std`].
    fn default() -> Self {
        Self {
            cargo_home: cargo_home(),
            kept: Mutex::default(),
            std: None,
            records: None,
            unmade: Mutex::default(),
            tried: Mutex::default(),
        }
    }
}

impl fmt::Debug for KnownPackages {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KnownPackages").finish_non_exhaustive()
    }
}

/// A package with a build script, of which nobody knows what it says now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptProblem {
    /// With its version: `libc 0.2.180`.
    pub package: String,
    /// See [`BuildScript::open_kind`].
    pub kind: &'static str,
}

impl ScriptProblem {
    pub fn of(context: &CrateContext) -> Option<Self> {
        let kind = context.build_script.as_ref()?.open_kind()?;
        let package = format!("{} {}", context.name, context.version);
        Some(Self { package, kind })
    }
}

impl KnownPackages {
    /// Of the packages in the build that the last scan has seen.
    pub fn script_problems(&self) -> Vec<ScriptProblem> {
        let kept = self.kept.lock().expect("no thread stops in between");
        kept.iter().flat_map(Packages::script_problems).collect()
    }

    /// What `of` says of each package of the builds that these members are part of, with the text that the build reads of it,
    /// and of each that is not known. `words`: see [`BuiltPackage`].
    pub fn in_build<'a, R: Send>(
        &self,
        members: impl IntoIterator<Item = &'a CrateContext>,
        words: &[&str],
        of: impl Fn(&BuiltPackage) -> R + Send + Sync,
    ) -> Result<Vec<R>, SynParserError> {
        let scan = self.scan();
        let mut builds: Vec<Arc<Packages>> = Vec::new();
        for member in members {
            let packages = scan.packages_of(member);
            if !builds.iter().any(|one| Arc::ptr_eq(one, &packages)) {
                builds.push(packages);
            }
        }
        let builds = builds.iter();
        let found = builds.map(|packages| super::built::all(packages, words, &of));
        let found: Vec<Vec<R>> = found.collect::<Result<_, _>>()?;
        Ok(found.into_iter().flatten().collect())
    }

    /// Those in another folder of Cargo.
    pub fn in_home(cargo_home: PathBuf) -> Self {
        Self {
            cargo_home: Some(cargo_home),
            kept: Mutex::default(),
            std: None,
            records: None,
            unmade: Mutex::default(),
            tried: Mutex::default(),
        }
    }

    /// Takes the records of outside packages from this folder: see [`RecordFolders`](crate::resolve::impls::RecordFolders).
    /// Without this and where there is none, nothing is known of a package but its names and macros.
    pub fn with_records(self, folder: PathBuf) -> Self {
        Self {
            records: Some(folder),
            ..self
        }
    }

    pub(crate) fn records(&self) -> Option<&Path> {
        self.records.as_deref()
    }

    /// The records that [`Self::scan_records`] did not find since this was last asked, and that [`Self::make`] can make. What
    /// could not be made is only here again after a change of the package, or for the next ploke.
    pub fn take_unmade(&self) -> Vec<Unmade> {
        if self.std.as_ref().and_then(StdRecords::program).is_none() {
            return Vec::new();
        }
        let mut unmade =
            std::mem::take(&mut *self.unmade.lock().expect("no thread stops in between"));
        let mut tried = self.tried.lock().expect("no thread stops in between");
        unmade.retain(|one| !one.missing.is_subset(&tried));
        tried.extend(unmade.iter().flat_map(|one| one.missing.iter().cloned()));
        unmade
    }

    /// Makes these records in another process, and waits for it. The members have to be read again after that.
    pub fn make(&self, unmade: &[Unmade]) -> Result<(), SynParserError> {
        let maker = self.std.as_ref().and_then(StdRecords::program);
        let (Some((std, program)), Some(packages)) = (maker, &self.records) else {
            return Ok(());
        };
        let folders = RecordFolders {
            std: std.to_path_buf(),
            packages: packages.clone(),
            unbuilt: self.std.as_ref().and_then(StdRecords::unbuilt).cloned(),
        };
        unmade
            .iter()
            .try_for_each(|one| folders.make_by(program, &one.members))
    }

    pub(crate) fn note_unmade(&self, members: Vec<PathBuf>, missing: BTreeSet<NoRecord>) {
        let mut all = self.unmade.lock().expect("no thread stops in between");
        all.retain(|one| one.members != members);
        if !missing.is_empty() {
            all.push(Unmade { members, missing });
        }
    }

    /// Crates are read with these records of the standard library. Without this and where there is none, ploke knows only a part
    /// of it, and says so in each answer that depends on it.
    pub fn with_std(self, records: StdRecords) -> Self {
        Self {
            std: Some(records),
            ..self
        }
    }

    /// The record for the standard library that `package` is built with, which is made if it is missing: see
    /// [`StdRecords::made_by`]. An error if there is none. `None` if this has no records at all.
    pub(crate) fn std_record(&self, package: &CrateContext) -> Result<Option<UsedStd>, UnreadFile> {
        match &self.std {
            Some(records) => records.get_or_make(&package.std_version).map(Some),
            None => Ok(None),
        }
    }

    /// The same without making it.
    pub(crate) fn kept_std(&self, package: &CrateContext) -> Result<Option<UsedStd>, ToBeMade> {
        match &self.std {
            Some(records) => records.look_for(&package.std_version),
            None => Ok(None),
        }
    }

    /// See [`CrateContext::features_in_build`]. The manifests of other packages decide this too, so it can change while
    /// all files of this one stay the same.
    pub fn features_in_build(&self, package: &CrateContext) -> BTreeMap<String, Option<bool>> {
        self.scan().packages_of(package).features_in_build(package)
    }

    /// For each package, its folder, name and version, the features with which the build around it compiles it. `None` if
    /// the build does not have it.
    pub fn features_of_builds<'a>(
        &self,
        packages: impl IntoIterator<Item = (&'a Path, &'a str, &'a str)>,
    ) -> Vec<Option<BuildFeatures>> {
        let scan = self.scan();
        let packages = packages.into_iter();
        let features = packages.map(|(folder, name, version)| {
            scan.packages_around(folder, name, version)
                .compiled_with(folder)
        });
        features.collect()
    }

    pub(crate) fn scan(&self) -> Scan<'_> {
        let open = Mutex::default();
        Scan {
            known: self,
            open,
            more_features: &[],
        }
    }

    fn take(&self, root: &Root) -> Option<Packages> {
        let mut known = self.kept.lock().expect("no thread stops in between");
        let place = known.iter().position(|one| one.root == *root)?;
        Some(known.swap_remove(place))
    }
}

/// One scan. Packages do not change in between, as far as it sees.
pub(crate) struct Scan<'a> {
    known: &'a KnownPackages,
    open: Mutex<Vec<Arc<Packages>>>,
    /// See [`ParseWorkspaceConfig::more_features`](crate::ParseWorkspaceConfig::more_features).
    more_features: &'a [(PathBuf, Vec<String>)],
}

impl<'a> Scan<'a> {
    pub(crate) fn with_features(mut self, more_features: &'a [(PathBuf, Vec<String>)]) -> Self {
        self.more_features = more_features;
        self
    }

    pub(crate) fn more_features_of(&self, folder: &Path) -> BTreeSet<String> {
        let own = self.more_features.iter().filter(|(one, _)| one == folder);
        own.flat_map(|(_, names)| names).cloned().collect()
    }
}

impl Scan<'_> {
    /// See [`KnownPackages::std_record`].
    pub(crate) fn std_record(&self, package: &CrateContext) -> Result<Option<UsedStd>, UnreadFile> {
        self.known.std_record(package)
    }

    /// The packages that this one can depend on.
    pub(crate) fn packages_of(&self, package: &CrateContext) -> Arc<Packages> {
        let std = package.cfg.std();
        self.packages_in(&package.root_path, (&package.name, &package.version), std)
    }

    /// The same for the package in this folder, which is none of the standard library.
    pub(crate) fn packages_around(&self, own: &Path, name: &str, version: &str) -> Arc<Packages> {
        self.packages_in(own, (name, version), None)
    }

    fn packages_in(
        &self,
        own: &Path,
        (name, version): (&str, &str),
        std: Option<&StdCfg>,
    ) -> Arc<Packages> {
        let root = Root::of(own, name, version);
        let mut open = self.open.lock().expect("no thread stops in between");
        if let Some(packages) = open.iter().find(|one| one.root == root) {
            return packages.clone();
        }
        let kept = self.known.take(&root).and_then(Packages::still_valid);
        let packages = kept.unwrap_or_else(|| Packages {
            std: std.cloned(),
            ..Packages::new(root, self.known.cargo_home.clone())
        });
        let packages = Arc::new(packages);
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

/// The files in a folder and below it, but for `target`. `None` if there is something else, such as a link.
pub(in crate::parser) fn add_files(
    folder: &Path,
    files: &mut Vec<PathBuf>,
) -> std::io::Result<Option<()>> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_file() {
            files.push(entry.path());
        } else if !kind.is_dir() {
            return Ok(None);
        } else if entry.file_name() != "target" && add_files(&entry.path(), files)?.is_none() {
            return Ok(None);
        }
    }
    Ok(Some(()))
}

/// The folder of a workspace, or of a package that is in none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Root {
    folder: PathBuf,
    /// `None` if Cargo has not built this yet.
    lock_file: Option<PathBuf>,
}

impl Root {
    #[cfg(test)]
    pub(super) fn with_lock(folder: &Path) -> Self {
        let lock_file = Some(folder.join("Cargo.lock"));
        let folder = folder.to_path_buf();
        Self { folder, lock_file }
    }

    fn of(own: &Path, name: &str, version: &str) -> Self {
        let named = format!("\nname = \"{name}\"\nversion = \"{version}\"\n");
        let is_locked = |folder: &Path| {
            let text = std::fs::read_to_string(folder.join("Cargo.lock"));
            text.is_ok_and(|text| text.replace('\r', "").contains(&named))
        };
        // Cargo refuses to build a package that the workspace around it neither has nor excludes.
        let is_member = |folder: &Path| Selection::of(folder).has(&own.normalize());
        let mut folder = workspace_folder(own);
        if folder != own && !is_locked(&folder) && !is_member(&folder) {
            folder = own.to_path_buf();
        }
        let lock_file = Some(folder.join("Cargo.lock")).filter(|file| file.is_file());
        Self { folder, lock_file }
    }
}

/// The packages that those of one workspace can depend on.
pub(crate) struct Packages {
    cargo_home: Option<PathBuf>,
    root: Root,
    lock: OnceLock<Result<Lock, UnreadFile>>,
    build: OnceLock<Build>,
    /// By name, those of the registries.
    on_disk: OnceLock<HashMap<String, Vec<(Version, PathBuf)>>>,
    /// By name, version and revision, those of repositories.
    checked_out: Mutex<HashMap<[String; 3], Option<PathBuf>>>,
    /// See [`Self::moved_by`].
    moved_by: OnceLock<Option<PathBuf>>,
    /// See [`Self::has_own_sources`].
    has_own_sources: OnceLock<bool>,
    /// By [`Number`]. `None` for one that has to be read again: then no other one here has its number.
    known: RwLock<Vec<Option<Arc<Package>>>>,
    /// How everything was that decides which package a name means.
    marks: Vec<(PathBuf, Option<Mark>)>,
    /// Whether some folder outside of `cargo_home` was missing or not readable. That can change unnoticed.
    has_absent: AtomicBool,
    /// `Some` if the package is one of the standard library. Then those that it needs are too.
    std: Option<StdCfg>,
    /// See [`Self::known_rustc`]. A build with another compiler can come between two scans.
    known_rustc: OnceLock<Option<ComparedRustc>>,
    /// See [`Self::macro_records`].
    macro_records: OnceLock<Option<MacroRecords>>,
    /// See [`Self::all_below`].
    reached_from: Mutex<HashMap<Number, Result<Arc<[Number]>, String>>>,
}

/// Something that is different after a change.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Mark {
    Text(FileHash),
    /// A folder has a new time when something is added or removed in it.
    Folder(SystemTime),
}

impl Mark {
    pub(super) fn of(path: &Path) -> Option<Self> {
        match path.is_dir() {
            true => path.metadata().ok()?.modified().ok().map(Self::Folder),
            false => {
                let bytes = std::fs::read(path).ok()?;
                Some(Self::Text(FileHash::from_bytes(&bytes)))
            }
        }
    }
}

fn marked(path: PathBuf) -> (PathBuf, Option<Mark>) {
    let mark = Mark::of(&path);
    (path, mark)
}

fn is_same((path, mark): &(PathBuf, Option<Mark>)) -> bool {
    Mark::of(path) == *mark
}

/// What a build script told Cargo, and what is in the files that it wrote. Cargo can run it again. With another compiler,
/// other conditions of `rustversion` hold.
#[derive(PartialEq, Eq)]
struct Script {
    told: Option<BuildScript>,
    written: Vec<(PathBuf, Option<Mark>)>,
    versions: Option<Versions>,
}

impl Script {
    fn of(context: Option<&CrateContext>) -> Self {
        let told = context.and_then(|context| context.build_script.clone());
        let written = told.as_ref().map(BuildScript::inputs).unwrap_or_default();
        Self {
            written: written.into_iter().map(marked).collect(),
            told,
            versions: context.and_then(|context| context.cfg.versions().cloned()),
        }
    }
}

/// One package with the features that some other one asks for.
struct Package {
    source: Source,
    asked: AskedFeatures,
    part: Part,
    /// Whether the build has the package with these features.
    is_sure: bool,
    /// `None` if the package has no library.
    context: Option<CrateContext>,
    script: Script,
    /// For [`Reading::AllFeatures`], once that is read.
    full_script: OnceLock<Script>,
    /// By [`Reading`].
    names: [OnceLock<Arc<Names>>; 4],
    /// See [`Self::declares`].
    declared: OnceLock<HashSet<String>>,
    /// See [`Packages::is_compared`].
    is_compared: OnceLock<bool>,
}

/// Where a package is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Source {
    pub(super) folder: PathBuf,
    /// Why the build can have another one.
    pub(super) guess: Option<Guess>,
    /// Whether it is a finished download of Cargo.
    is_final: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Guess {
    /// The lock file does not have it, or it is not on the disk. This is the highest version that is.
    Unlisted,
    /// The lock file has several that fit, or says that another takes its place.
    Several,
    /// See [`Packages::moved_by`].
    Setting,
}

impl Source {
    pub(super) fn is_guess(&self) -> bool {
        self.guess.is_some()
    }
}

/// What the lock file says of a dependency.
enum Listed<'a> {
    Nothing,
    One(&'a Locked),
    /// Which of them it is cannot be told.
    Several(Vec<&'a Locked>),
}

/// Why nothing is known of a package that a manifest names.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unrecorded {
    NotOnDisk,
    /// The build does not have it: it is optional, or for another system.
    NotInBuild,
    /// Which version or features the build has is not known for sure.
    Guess,
    /// This file has settings of Cargo that can put another package in its place.
    Setting(PathBuf),
    /// ploke could not read it.
    Refused(String),
    /// It uses this member of the workspace, which is read as code. A record names nothing of that.
    OverMember(String),
    /// Nobody has read it yet, and whoever asked does not do that: see
    /// [`PackageRecords::only_files`](crate::resolve::impls::PackageRecords::only_files). With its version and the name of
    /// the file, so that it is another one after a change.
    NotMade(String),
}

/// What code can use as the package that it calls by a name.
#[derive(Clone)]
pub(crate) enum Below {
    Library(CrateContext),
    /// All that it has are macros.
    Macros,
}

/// What led to a question.
#[derive(Clone, Default)]
pub(super) struct Trail {
    /// The `use` lines from one package to the next.
    pub(super) lines: Vec<Line>,
    /// Whether only what [`Reading::Alone`] gives is wanted.
    pub(super) is_shallow: bool,
    /// Whether only what [`Reading::Root`] gives is wanted.
    pub(super) at_root: bool,
    pub(super) kind: NameKind,
}

impl Trail {
    pub(super) fn of(question: &Question) -> Self {
        Self {
            kind: question.kind,
            ..Self::default()
        }
    }
}

impl Package {
    /// Whether the build script has told Cargo nothing new since this was read, and the compiler is the same. `root`: where Cargo builds.
    fn has_same_script(&self, root: &Path) -> bool {
        let is_same = |known: &Script, asked: &AskedFeatures| {
            let now = || library_context(&self.source.folder, asked, root).ok();
            let is_fixed = known.told.is_none() && known.versions.is_none();
            is_fixed || *known == Script::of(now().flatten().as_ref())
        };
        let mut full = self.full_script.get().into_iter();
        is_same(&self.script, &self.asked) && full.all(|full| is_same(full, &AskedFeatures::All))
    }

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

/// A line in the dependency tables of a manifest, and the package that it leads to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Dependency {
    pub kind: DependencyKind,
    /// In the source: `md5`, the name of the library, or the new name if the manifest gives one.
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
    pub(super) fn new(root: Root, cargo_home: Option<PathBuf>) -> Self {
        let manifest = root.folder.join("Cargo.toml");
        let mut deciding: Vec<_> = root.lock_file.iter().cloned().chain([manifest]).collect();
        for place in ["registry/src", "git/checkouts"] {
            let place = cargo_home.as_ref().map(|home| home.join(place));
            deciding.extend(place.iter().flat_map(|place| folders(place)));
            deciding.extend(place);
        }
        deciding.extend(config_files(&root.folder, cargo_home.as_deref()).flatten());
        Self {
            // Before anything else is read, so that a later change is seen.
            marks: deciding.into_iter().map(marked).collect(),
            build: OnceLock::new(),
            cargo_home,
            root,
            lock: OnceLock::new(),
            on_disk: OnceLock::new(),
            checked_out: Mutex::default(),
            moved_by: OnceLock::new(),
            has_own_sources: OnceLock::new(),
            known: RwLock::new(Vec::new()),
            has_absent: AtomicBool::new(false),
            std: None,
            known_rustc: OnceLock::new(),
            macro_records: OnceLock::new(),
            reached_from: Mutex::default(),
        }
    }

    /// What of this holds for a new scan. `None` if a name can lead to another package now.
    fn still_valid(mut self) -> Option<Self> {
        self.known_rustc = OnceLock::new();
        self.macro_records = OnceLock::new();
        self.reached_from = Mutex::default();
        if *self.has_absent.get_mut() || !self.marks.iter().all(is_same) {
            return None;
        }
        if let Some(build) = self.build.get() {
            // With a lock file, a new member is in there.
            let selection = || Selection::of(&self.root.folder);
            let has_lock = self.root.lock_file.is_some();
            if !build.manifests.iter().all(is_same) || (!has_lock && selection() != build.selection)
            {
                return None;
            }
        }
        let known = self.known.get_mut().expect("no thread stops in between");
        let is_open = |package: &Option<Arc<Package>>| package.is_none();
        for place in known.iter_mut() {
            place.take_if(|package| {
                !package.source.is_final || !package.has_same_script(&self.root.folder)
            });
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

    fn get(&self, number: Number) -> Arc<Package> {
        let known = self.known.read().expect("no thread stops in between");
        let package = known[number as usize].clone();
        package.expect("what leads to a package is dropped with it")
    }

    /// Of those in the build that were read.
    pub(crate) fn script_problems(&self) -> Vec<ScriptProblem> {
        let known = self.known.read().expect("no thread stops in between");
        let known = known.iter().flatten();
        let known = known.filter(|package| {
            let found = self.build().find(&package.source.folder, package.part);
            found.is_some()
        });
        let known = known.filter_map(|package| {
            let kind = package.script.told.as_ref()?.open_kind()?;
            let package = package.label();
            Some(ScriptProblem { package, kind })
        });
        known.collect()
    }

    pub(crate) fn folder(&self, number: Number) -> PathBuf {
        self.get(number).source.folder.clone()
    }

    pub(crate) fn label(&self, number: Number) -> String {
        self.get(number).label()
    }

    /// A name for this version of the package alone, `bits·1·3·2`, for code that a macro makes: `$crate` in it can be a
    /// package that the code around it cannot call, or not by the name of its library.
    pub(crate) fn unique_name(&self, number: Number) -> Option<String> {
        let version = self.get(number).context.as_ref()?.version.clone();
        let version = version.replace(|c: char| !c.is_ascii_alphanumeric(), "·");
        Some(format!(
            "{}{IN_UNIQUE_NAMES}{version}",
            self.library(number)?
        ))
    }

    /// Whether the lock file has this package more than once.
    pub(crate) fn has_other_versions(&self, number: Number) -> bool {
        let package = self.get(number);
        let name = package.context.as_ref().map(|context| &context.name[..]);
        name.is_some_and(|name| {
            self.lock()
                .as_ref()
                .is_ok_and(|lock| lock.named(name).count() > 1)
        })
    }

    /// All that decides what is read as this package, but for the packages below it. Of a finished download its files are not
    /// opened, of any other package each one counts that discovery finds. `None` if one of them cannot be read.
    pub(crate) fn key_text(&self, number: Number) -> Option<String> {
        let package = self.get(number);
        let Package {
            source,
            asked,
            part,
            is_sure,
            context,
            script,
            // What is found in the source is no input.
            full_script: _,
            names: _,
            declared: _,
            is_compared: _,
        } = &*package;
        let context = context.as_ref()?;
        let files = match source.is_final {
            true => None,
            false => Some(context.inputs_hash_now()?),
        };
        // A macro is also looked for with all features: see [`Reading::AllFeatures`].
        let full = self.context_of(&source.folder, &AskedFeatures::All).ok()?;
        let full = Script::of(full.as_ref());
        let mut text = format!(
            "{source:?} {files:?}\n{asked:?} {part:?} {is_sure}\n{:?} {} {}\n{}",
            context.release,
            self.known_rustc().is_some(),
            // For a library of macros nobody asks for the keys of the packages below it.
            self.is_compared(number),
            context.cfg.key_text()
        );
        for script in [script, &full] {
            let Script {
                told,
                written,
                versions,
            } = script;
            let files = written.iter().map(|(path, _)| path.as_path());
            let files = InputsHash::of_files(files).ok()?;
            text += &format!("\n{told:?}\n{versions:?}\n{files:?}");
        }
        Some(text)
    }

    /// Whether it is a finished download of Cargo.
    pub(crate) fn is_download(&self, number: Number) -> bool {
        self.get(number).source.is_final
    }

    /// Whether [`KnownMacro`] and [`ModelledDerive`] count for the macros of this package. They say what a source makes that was
    /// compared with rustc, and that source is meant by name and version. So it has to be a download from crates.io, where a
    /// version never changes, and so has each package that it needs: a `[patch]` can put another `syn` below it. A package of
    /// a workspace changes under the same version. It counts if its text is the one in [`ModelledDerive::SOURCES`]. And each
    /// feature that one of these packages has must be known to change nothing: see [`is_same_with`](ploke_mbe::is_same_with).
    ///
    /// [`KnownMacro`]: ploke_mbe::KnownMacro
    pub(super) fn is_compared(&self, number: Number) -> bool {
        let package = self.get(number);
        *package.is_compared.get_or_init(|| {
            if self.has_own_sources() {
                return false;
            }
            let Some(context) = &package.context else {
                return false;
            };
            match self.is_published(number) {
                true => {
                    self.needs_text(context, true).is_some()
                        && self.has_compared_features(&package.source.folder, context)
                }
                false => self.own_source(&package.source.folder, context).is_some(),
            }
        })
    }

    /// The packages in [`ModelledDerive::SOURCES`] that the build has, with the text that is there. Each one can come or go
    /// with any edit, and then what its users made of it is old.
    pub(crate) fn own_sources(&self) -> BTreeSet<&'static str> {
        if self.std.is_some() || self.has_own_sources() {
            return BTreeSet::new();
        }
        let folders = self.build().macro_folders();
        let folders = folders.filter(|folder| !self.is_final(folder));
        let found = folders.filter_map(|folder| {
            let context = self.context_of(folder, &AskedFeatures::default()).ok()??;
            self.own_source(folder, &context)
        });
        found.collect()
    }

    /// The line in [`ModelledDerive::SOURCES`] for the package in this folder, by its name there.
    fn own_source(&self, folder: &Path, context: &CrateContext) -> Option<&'static str> {
        let label = format!("{} {}", context.name, context.version);
        let own = ModelledDerive::SOURCES
            .iter()
            .find(|own| own.package == label)?;
        let hash = self.source_hash(folder, context)?;
        let is_compared =
            hash.to_string() == own.hash() && self.has_compared_features(folder, context);
        is_compared.then_some(own.package)
    }

    /// Whether the package, and each that it needs, has only features with which its macros make what was compared. A member that
    /// asks for more in its tests alone changes this for all.
    fn has_compared_features(&self, folder: &Path, context: &CrateContext) -> bool {
        let is_compared = |name: &str, folder: &Path| {
            self.build().for_macros(folder).all(|enabled| {
                let mut names = enabled.names.iter();
                enabled.is_sure && names.all(|feature| is_same_with(name, feature))
            })
        };
        let own = (context.name.clone(), context.version.clone());
        let below = self.reached(vec![own.clone()]).into_iter();
        let mut below = below.filter(|package| *package != own);
        self.build().for_macros(folder).next().is_some()
            && is_compared(&context.name, folder)
            && below.all(|(name, version)| {
                let lock = self.lock().iter();
                let mut same = lock
                    .flat_map(|lock| lock.named(&name))
                    .filter(|one| one.version == version);
                same.all(|one| {
                    let folder = self.in_registries(one);
                    folder.is_some_and(|folder| is_compared(&name, &folder))
                })
            })
    }

    /// The hash of all that decides what a library of macros makes: each file in its folder, its edition, and the packages that it
    /// needs, by the checksums in the lock file. `None` if one of those is not from crates.io, or something cannot be read.
    ///
    /// It is the same in each copy of the workspace.
    fn source_hash(&self, folder: &Path, context: &CrateContext) -> Option<FileHash> {
        let mut files = Vec::new();
        add_files(folder, &mut files).ok()??;
        let mut lines = Vec::new();
        for file in files {
            let name = file.strip_prefix(folder).ok()?.iter();
            let name: Option<Vec<_>> = name.map(|part| part.to_str()).collect();
            let hash = FileHash::from_bytes(&std::fs::read(&file).ok()?);
            lines.push(format!("{} {hash}", name?.join("/")));
        }
        lines.sort();
        lines.push(format!("{:?}", context.edition));
        lines.push(self.needs_text(context, false)?);
        Some(FileHash::from_bytes(
            lines
                .join(
                    "
",
                )
                .as_bytes(),
        ))
    }

    /// All that a package needs, by the lock file, with the checksums. `None` if one of these is not from crates.io. Without a
    /// lock file nothing is known to be from elsewhere, and the package is a guess.
    fn needs_text(&self, context: &CrateContext, is_published: bool) -> Option<String> {
        let own = (context.name.clone(), context.version.clone());
        let mut lines = Vec::new();
        for (name, version) in self.reached(vec![own.clone()]) {
            if !is_published && (&name, &version) == (&own.0, &own.1) {
                continue;
            }
            let lock = self.lock().iter();
            let same = lock.flat_map(|lock| lock.named(&name));
            for one in same.filter(|one| one.version == version) {
                if one.source.as_deref() != Some(CRATES_IO) || one.replace.is_some() {
                    return None;
                }
                lines.push(format!("{name} {version} {:?}", one.checksum));
            }
        }
        lines.sort();
        Some(lines.join(
            "
",
        ))
    }

    /// Whether the settings of Cargo put a folder in the place of a registry. Cargo takes what is in there without a look at the
    /// lock file. A file that cannot be read can say so too.
    fn has_own_sources(&self) -> bool {
        let find = || {
            let mut places = config_files(&self.root.folder, self.cargo_home.as_deref());
            self.moved_by().is_some()
                || places.any(|files| {
                    let Some(file) = files.into_iter().find(|file| file.is_file()) else {
                        return false;
                    };
                    let text = std::fs::read_to_string(&file).ok();
                    let table = text.and_then(|text| toml::from_str::<toml::Table>(&text).ok());
                    let Some(table) = table else {
                        return true;
                    };
                    match table.get("source") {
                        None => false,
                        Some(toml::Value::Table(sources)) => {
                            (sources.values()).any(|source| source.get("directory").is_some())
                        }
                        Some(_) => true,
                    }
                })
        };
        *self.has_own_sources.get_or_init(find)
    }

    /// Whether it is a finished download from crates.io, where a version never changes.
    fn is_published(&self, number: Number) -> bool {
        let package = self.get(number);
        let registry = package.source.folder.parent();
        let registry = registry
            .and_then(Path::file_name)
            .and_then(|it| it.to_str());
        self.is_download(number)
            && registry.is_some_and(|name| name.starts_with("index.crates.io-"))
    }

    pub(super) fn is_guess(&self, number: Number) -> bool {
        let package = self.get(number);
        package.source.is_guess() || !package.is_sure
    }

    /// The compiler of the last build, if it has the release of Rust whose macros and derives `ploke_mbe` knows. The standard
    /// library itself is of one release, however it was built.
    pub(super) fn known_rustc(&self) -> Option<ComparedRustc> {
        let read = || match &self.std {
            Some(std) => ComparedRustc::find(std.release()),
            None => known_rustc(&self.root.folder),
        };
        *self.known_rustc.get_or_init(read)
    }

    /// What the procedural macros of the workspace made in a build that wrote it down, if that counts now.
    pub(super) fn macro_records(&self) -> Option<&MacroRecords> {
        let read = || match self.std {
            Some(_) => None,
            None => MacroRecords::of(&self.root.folder),
        };
        self.macro_records.get_or_init(read).as_ref()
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

    /// Why a package that is read may give others more macros than are found in it.
    pub(super) fn can_have_more(&self, number: Number) -> Option<Elsewhere> {
        // `std` has `#[macro_use] extern crate alloc`. Of its packages only those for tests use a procedural macro.
        if self.std.is_some() {
            return None;
        }
        let package = self.get(number);
        let unreadable = |error: String| Elsewhere::Unreadable {
            package: package.label(),
            error,
        };
        if let Elsewhere::Unreadable { error, .. } = self.why_missing(number) {
            return Some(unreadable(error));
        }
        // With other features it is read once more, see [`Reading::AllFeatures`].
        if package.source.is_guess() {
            return Some(unreadable("the build can have another version".to_string()));
        }
        if package.script.told.is_some() {
            return Some(unreadable("its build script can write more".to_string()));
        }
        let mut readings = package.names.iter().filter_map(OnceLock::get);
        let Some(names) = readings.next_back() else {
            return Some(unreadable("its macros are not read".to_string()));
        };
        let other = names.can_have_more()?;
        Some(unreadable(format!(
            "a procedural macro of `{other}` can make more"
        )))
    }

    /// Why a `use` may find a macro in this package that nobody has read. A library of procedural macros gives nothing else than
    /// those that its text has.
    pub(super) fn can_give_more(&self, number: Number) -> Option<Elsewhere> {
        let package = self.get(number);
        let is_library = matches!(self.as_below(number), Some(Below::Library(_)) | None);
        if is_library || package.source.is_guess() {
            return self.can_be_made(number);
        }
        match self.why_missing(number) {
            why @ Elsewhere::Unreadable { .. } => Some(why),
            _ => None,
        }
    }

    /// Why something in a package that is read, or in one that it needs, may be made by what nobody reads: a procedural macro, or
    /// a file that only its build script writes. Without these it has no more names than its text and the `macro_rules!` say.
    pub(super) fn can_be_made(&self, number: Number) -> Option<Elsewhere> {
        if self.std.is_some() {
            return None;
        }
        let known = || {
            self.reached_from
                .lock()
                .expect("no thread stops in between")
        };
        let reached = known().get(&number).cloned();
        let reached = reached.unwrap_or_else(|| {
            let reached = self.all_below(number);
            known().insert(number, reached.clone());
            reached
        });
        // Some of them can have been read since then.
        let unread = |number: &Number| {
            if let Elsewhere::Unreadable { error, .. } = self.why_missing(*number) {
                return Some(error);
            }
            let package = self.get(*number);
            let mut read = package.names.iter().filter_map(OnceLock::get);
            let is_open = read.any(|names| names.has_open_module());
            is_open.then(|| by_the_script_of(&package))
        };
        let error = match &reached {
            Ok(all) => all.iter().find_map(unread)?,
            Err(error) => error.clone(),
        };
        Some(Elsewhere::Unreadable {
            package: self.label(number),
            error,
        })
    }

    /// This package and all that it needs, or why one of them can make what nobody reads.
    fn all_below(&self, first: Number) -> Result<Arc<[Number]>, String> {
        let mut reached = vec![first];
        let mut next = 0;
        while let Some(number) = reached.get(next).copied() {
            next += 1;
            let package = self.get(number);
            let label = package.label();
            let context = match self.as_below(number) {
                Some(Below::Macros) => {
                    return Err(format!("a procedural macro of `{label}` can make more"));
                }
                Some(Below::Library(context)) => context,
                None => continue,
            };
            if package.source.is_guess() || !package.is_sure {
                return Err(format!(
                    "the build can have `{label}` in another version or with other features"
                ));
            }
            if package.script.told.is_some() {
                return Err(by_the_script_of(&package));
            }
            for (name, found) in self.below(&context, Some(number), false) {
                match found {
                    Ok(below) if reached.contains(&below) => {}
                    Ok(below) => reached.push(below),
                    Err(Unrecorded::NotInBuild) => {}
                    Err(
                        Unrecorded::NotOnDisk
                        | Unrecorded::Guess
                        | Unrecorded::Setting(_)
                        | Unrecorded::Refused(_)
                        | Unrecorded::OverMember(_)
                        | Unrecorded::NotMade(_),
                    ) => return Err(format!("`{name}`, which `{label}` needs, is not known")),
                }
            }
        }
        Ok(reached.into())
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
            .map_or_else(Default::default, |context| {
                let library = context.targets.first();
                library.map_or(context.edition, |library| library.edition)
            })
    }

    /// The workspace that is built, or the package that is in none.
    pub(super) fn built_in(&self) -> &Path {
        &self.root.folder
    }

    pub(super) fn build(&self) -> &Build {
        let build = || Build::new(self, Selection::of(&self.root.folder));
        self.build.get_or_init(build)
    }

    /// The part of the build that a package is asked for in.
    pub(super) fn part(
        &self,
        reader: Option<&AsDependency>,
        folder: &Path,
        in_tests: bool,
    ) -> Part {
        match reader {
            Some(reader) => self.get(reader.number).part,
            None => Part {
                for_tests: in_tests,
                for_host: self.build().is_macro(folder),
            },
        }
    }

    /// The packages that `context` can name, each with that name. `number`: its own number if it is a dependency itself.
    /// `in_tests`: of a member, whether as the build of its tests has them.
    pub(crate) fn below(
        &self,
        context: &CrateContext,
        number: Option<Number>,
        in_tests: bool,
    ) -> Vec<(String, Result<Number, Unrecorded>)> {
        let dependent = Dependent {
            name: &context.name,
            version: &context.version,
            folder: &context.root_path,
        };
        let normal = context.dependencies.inner_map();
        let dev = context.dev_dependencies.inner_map().iter();
        let dev =
            dev.filter(|(name, _)| in_tests && number.is_none() && !normal.contains_key(*name));
        let part = match number {
            Some(number) => self.get(number).part,
            None => self.part(None, &context.root_path, in_tests),
        };
        // Always in the same order: records get their numbers in it, and a doubt can depend on which of two is lower.
        let mut all: Vec<_> = normal.iter().chain(dev).collect();
        all.sort_by_key(|(name, _)| *name);
        let all = all.into_iter().map(|(name, spec)| {
            let package = spec.package().unwrap_or(name);
            let asked = asked_of(context, name, spec);
            let found = self.find(package, spec, &asked, (&dependent, part));
            let found = found.map_err(|why| match why {
                Elsewhere::Unreadable { error, .. } => Unrecorded::Refused(error),
                _ if self.build().has_all => Unrecorded::NotInBuild,
                _ => Unrecorded::NotOnDisk,
            });
            let found = found.and_then(|number| {
                let of = self.get(number);
                match self.build().find(&of.source.folder, part) {
                    _ if of.source.guess == Some(Guess::Several) => Err(Unrecorded::Guess),
                    _ if of.source.guess == Some(Guess::Setting) => {
                        let file = self.moved_by().cloned().unwrap_or_default();
                        Err(Unrecorded::Setting(file))
                    }
                    None => Err(Unrecorded::NotInBuild),
                    // The lock file would name what this package needs, and it only has the other one for others.
                    Some(_) if of.source.is_guess() && of.is_sure && self.build().has_all => {
                        Err(Unrecorded::NotInBuild)
                    }
                    Some(_) if !of.is_sure || of.source.is_guess() => Err(Unrecorded::Guess),
                    Some(_) => Ok(number),
                }
            });
            // Without a new name, it is called as its library is.
            let own = found.as_ref().ok().and_then(|number| self.library(*number));
            let own = own.filter(|_| spec.package().is_none());
            (own.unwrap_or_else(|| name.replace('-', "_")), found)
        });
        all.collect()
    }

    /// What the package `number` is for others. `None` if it has no library.
    pub(crate) fn as_below(&self, number: Number) -> Option<Below> {
        let package = self.get(number);
        match self.build().is_macro(&package.source.folder) {
            true => Some(Below::Macros),
            false => package.context.clone().map(Below::Library),
        }
    }

    /// The package that a manifest means, or why it is not read. `asked`: the features if the build does not have
    /// the package. `from`: the part of the build that needs it.
    pub(super) fn find(
        &self,
        name: &str,
        spec: &DependencySpec,
        asked: &AskedFeatures,
        (dependent, from): (&Dependent, Part),
    ) -> Result<Number, Elsewhere> {
        let source = self.source_of(name, spec, dependent);
        let source = source.ok_or_else(|| Elsewhere::NotOnDisk(name.to_string()))?;
        let built = self.build().find(&source.folder, from);
        let (asked, is_sure, part) = match built {
            Some((enabled, part)) => {
                let names = enabled.names.clone();
                let default = false;
                (
                    AskedFeatures::These { names, default },
                    enabled.is_sure,
                    part,
                )
            }
            None => (asked.clone(), false, from),
        };
        self.numbered(name, source, (asked, is_sure, part))
    }

    /// The other form of a package that the build has once more without tests, with other features for it or for something
    /// below it. `None` if there is only one.
    pub(crate) fn in_normal_build(&self, number: Number) -> Option<Result<Number, Unrecorded>> {
        let package = self.get(number);
        if !package.part.for_tests {
            return None;
        }
        let normal = Part {
            for_tests: false,
            ..package.part
        };
        let (enabled, part) = self.build().find(&package.source.folder, normal)?;
        if part.for_tests {
            return None;
        }
        let names = enabled.names.clone();
        let default = false;
        let asked = AskedFeatures::These { names, default };
        let source = package.source.clone();
        let found = self.numbered(&package.label(), source, (asked, enabled.is_sure, part));
        Some(found.map_err(|why| Unrecorded::Refused(format!("{why:?}"))))
    }

    /// The number of a package in one part of the build. It gets one if nobody has asked for it yet.
    fn numbered(
        &self,
        name: &str,
        source: Source,
        (asked, is_sure, part): (AskedFeatures, bool, Part),
    ) -> Result<Number, Elsewhere> {
        let is_same = |package: &Option<Arc<Package>>| {
            package.as_ref().is_some_and(|package| {
                (&package.source, &package.asked, package.part) == (&source, &asked, part)
            })
        };
        let known = self.known.read().expect("no thread stops in between");
        if let Some(number) = known.iter().position(is_same) {
            return Ok(number as Number);
        }
        drop(known);
        let context = self.context_of(&source.folder, &asked).map_err(|error| {
            self.note_absent();
            Elsewhere::Unreadable {
                package: name.to_string(),
                error,
            }
        })?;
        let mut known = self.known.write().expect("no thread stops in between");
        // Another thread may have been faster.
        if let Some(number) = known.iter().position(is_same) {
            return Ok(number as Number);
        }
        let package = Some(Arc::new(Package {
            script: Script::of(context.as_ref()),
            full_script: OnceLock::new(),
            source,
            asked,
            part,
            is_sure,
            context,
            names: Default::default(),
            declared: OnceLock::new(),
            is_compared: OnceLock::new(),
        }));
        let number = known.iter().position(Option::is_none);
        let number = number.unwrap_or(known.len());
        match known.get_mut(number) {
            Some(place) => *place = package,
            None => known.push(package),
        }
        Ok(number as Number)
    }

    pub(super) fn source_of(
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
        let guess = match self.locked_as(name, spec, dependent) {
            Listed::Nothing => Guess::Unlisted,
            Listed::Several(_) => Guess::Several,
            Listed::One(locked) if locked.replace.is_some() => Guess::Several,
            Listed::One(locked) => {
                if let Some(revision) = locked.revision() {
                    let folder = self.in_checkouts(locked, revision)?;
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
                Guess::Unlisted
            }
        };
        if spec.git().is_some() {
            return None;
        }
        let requirement = Requirement::parse(spec.requirement().unwrap_or("*"));
        let takes = |version: &Version| requirement.as_ref().is_some_and(|r| r.takes(version));
        let versions = self.on_disk().get(name)?.iter();
        let highest = versions.filter(|(version, _)| takes(version)).max()?;
        Some(Source {
            guess: Some(guess),
            ..self.sure(highest.1.clone())
        })
    }

    fn sure(&self, folder: PathBuf) -> Source {
        Source {
            is_final: self.is_final(&folder),
            guess: self.moved_by().map(|_| Guess::Setting),
            folder,
        }
    }

    /// The file of Cargo's settings that can put a folder in the place of any package: `paths = [".."]`. The lock file says
    /// nothing of it. A file that cannot be read can have such a line too, and so can one that it includes.
    fn moved_by(&self) -> Option<&PathBuf> {
        let find = || {
            // The standard library is built without them.
            if self.std.is_some() {
                return None;
            }
            let mut places = config_files(&self.root.folder, self.cargo_home.as_deref());
            places.find_map(|files| {
                let file = files.into_iter().find(|file| file.is_file())?;
                let text = std::fs::read_to_string(&file).ok();
                let table = text.and_then(|text| toml::from_str::<toml::Table>(&text).ok());
                let is_harmless = |table: &toml::Table| {
                    !["paths", "include"]
                        .iter()
                        .any(|key| table.contains_key(*key))
                };
                (!table.as_ref().is_some_and(is_harmless)).then_some(file)
            })
        };
        self.moved_by.get_or_init(find).as_ref()
    }

    /// Whether this is a finished download of Cargo.
    pub(super) fn is_final(&self, folder: &Path) -> bool {
        // A copy of the package elsewhere has the mark too, and is there to be changed.
        let home = self.cargo_home.as_ref();
        let is_download = home.is_some_and(|home| {
            ["registry/src", "git/checkouts"]
                .iter()
                .any(|place| folder.starts_with(home.join(place)))
        });
        // Cargo writes this file last.
        let mut around = folder.ancestors();
        is_download && around.any(|folder| folder.join(".cargo-ok").is_file())
    }

    fn locked_as(&self, name: &str, spec: &DependencySpec, dependent: &Dependent) -> Listed<'_> {
        match self.lock() {
            Ok(lock) => lock.find(name, spec, dependent, || self.is_patched(name)),
            Err(_) => Listed::Nothing,
        }
    }

    pub(super) fn has_lock(&self) -> bool {
        self.root.lock_file.is_some()
    }

    /// The name and version that the lock file has for a dependency, or those of all that it can be.
    pub(super) fn locked(
        &self,
        name: &str,
        spec: &DependencySpec,
        dependent: &Dependent,
    ) -> Vec<(String, String)> {
        let all = match self.locked_as(name, spec, dependent) {
            Listed::Nothing => Vec::new(),
            Listed::One(locked) => vec![locked],
            Listed::Several(all) => all,
        };
        let ids = all.into_iter();
        ids.map(|one| (one.name.clone(), one.version.clone()))
            .collect()
    }

    /// These packages and all that they need by the lock file.
    pub(super) fn reached(&self, mut open: Vec<(String, String)>) -> HashSet<(String, String)> {
        let mut reached = HashSet::new();
        while let Some(package) = open.pop() {
            if !reached.contains(&package) {
                let lock = self.lock().iter();
                open.extend(lock.flat_map(|lock| lock.needs_of(&package.0, &package.1)));
                reached.insert(package);
            }
        }
        reached
    }

    /// See [`Self::has_absent`].
    fn note_absent(&self) {
        self.has_absent.store(true, Ordering::Relaxed);
    }

    fn in_registries(&self, locked: &Locked) -> Option<PathBuf> {
        let version = Version::parse(&locked.version)?;
        let versions = self.on_disk().get(&locked.name)?.iter();
        let same = versions.filter(|(found, _)| *found == version);
        let same = same.map(|(_, folder)| folder);
        same.filter(|folder| self.is_from_source(folder, locked))
            .min()
            .cloned()
    }

    /// Whether the download in `folder` is from the registry that the lock file names. Two can have a package with the same name
    /// and version. The folder of a registry has its host and a number, so what tells is the checksum that its index has.
    fn is_from_source(&self, folder: &Path, locked: &Locked) -> bool {
        let Some(registry) = folder.parent().and_then(Path::file_name) else {
            return false;
        };
        let is_main = registry
            .to_str()
            .is_some_and(|name| name.starts_with("index.crates.io-"))
            && locked.source.as_deref() == Some(CRATES_IO);
        if is_main || self.std.is_some() {
            return true;
        }
        let index = self
            .cargo_home
            .as_ref()
            .map(|home| home.join("registry/index").join(registry));
        let known = index.and_then(|index| checksum_in(&index, &locked.name, &locked.version));
        known.is_some() && known == locked.checksum
    }

    fn patches(&self) -> Vec<(String, toml::Value)> {
        let read = || {
            let manifest = std::fs::read_to_string(self.root.folder.join("Cargo.toml")).ok()?;
            let mut manifest: toml::Table = toml::from_str(&manifest).ok()?;
            let toml::Value::Table(sources) = manifest.remove("patch")? else {
                return None;
            };
            let patches = sources.into_iter().filter_map(|(_, source)| match source {
                toml::Value::Table(source) => Some(source),
                _ => None,
            });
            let named = patches.flatten().map(|(key, patch)| {
                let package = patch.get("package").and_then(|name| name.as_str());
                (package.map_or(key, str::to_string), patch)
            });
            Some(named.collect())
        };
        read().unwrap_or_default()
    }

    fn is_patched(&self, name: &str) -> bool {
        self.patches().iter().any(|(package, _)| package == name)
    }

    /// The folder that a `[patch]` table of the workspace gives. The lock file has no source for such a package.
    fn patched(&self, locked: &Locked) -> Option<PathBuf> {
        let root = &self.root.folder;
        let patches = self.patches().into_iter();
        let folders = patches.filter_map(|(package, patch)| {
            let folder = root.join(patch.get("path")?.as_str()?).normalize();
            (package == locked.name).then_some(folder)
        });
        // Two versions can be patched.
        let folders: BTreeSet<_> = folders
            .filter(|folder| {
                let context = library_context(folder, &AskedFeatures::All, root);
                matches!(context, Ok(Some(context)) if context.version == locked.version)
            })
            .collect();
        only(folders)
    }

    /// `library_names` of `context` for the dependencies without a `path`.
    pub(crate) fn library_names(&self, context: &CrateContext) -> BTreeMap<String, String> {
        let dependent = Dependent {
            name: &context.name,
            version: &context.version,
            folder: &context.root_path,
        };
        let normal = context.dependencies.inner_map().iter();
        let all = normal.chain(context.dev_dependencies.inner_map());
        // A name that the manifest gives counts for all.
        let own = all.filter(|(_, spec)| spec.package().is_none() && spec.path().is_none());
        let names = own.filter_map(|(key, spec)| {
            let source = self.source_of(key, spec, &dependent)?;
            let name = self.build().library(&source.folder)?;
            (name != key.replace('-', "_")).then(|| (key.clone(), name.to_string()))
        });
        names.collect()
    }

    /// What a package depends on, by its manifest and `Cargo.lock`.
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
            let locked = match self.locked_as(package, spec, &dependent) {
                Listed::One(locked) => Some(locked),
                Listed::Nothing | Listed::Several(_) => None,
            };
            let folder = self.source_of(package, spec, &dependent);
            let folder = folder.filter(|source| !source.is_guess());
            Dependency {
                kind,
                name: context.name_in_source(name),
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

    fn lock(&self) -> &Result<Lock, UnreadFile> {
        self.lock.get_or_init(|| {
            let Some(path) = &self.root.lock_file else {
                return Ok(Lock::default());
            };
            let unread = |error: String| UnreadFile {
                path: path.clone(),
                error,
                lost: Lost::Packages,
            };
            let text = std::fs::read_to_string(path).map_err(|error| unread(error.to_string()))?;
            let lock: Lock = toml::from_str(&text).map_err(|error| unread(error.to_string()))?;
            Ok(lock.with_index())
        })
    }

    /// See [`CrateContext::features_in_build`].
    pub(crate) fn features_in_build(
        &self,
        package: &CrateContext,
    ) -> BTreeMap<String, Option<bool>> {
        self.build().features_of(package)
    }

    /// See [`Build::compiled_with`].
    pub(crate) fn compiled_with(&self, folder: &Path) -> Option<BuildFeatures> {
        self.build().compiled_with(&folder.normalize())
    }

    /// The features that the build gives to the packages which are no members. Their macros, types and impls depend on them,
    /// and the manifest of each member decides them for all.
    pub(crate) fn features_outside(&self) -> &str {
        &self.build().outside
    }

    /// The files that say which packages there are and could not be read. Without them, versions and features are guesses.
    pub(crate) fn unread_files(&self) -> Vec<UnreadFile> {
        let lock = self.lock().as_ref().err().into_iter();
        lock.chain(&self.build().unread).cloned().collect()
    }

    fn on_disk(&self) -> &HashMap<String, Vec<(Version, PathBuf)>> {
        self.on_disk.get_or_init(|| {
            let mut found: HashMap<_, Vec<_>> = HashMap::new();
            let registries = match &self.std {
                // The source has all that it needs, in the versions it was built with.
                Some(std) => vec![std.folder().join("vendor")],
                None => {
                    let home = self.cargo_home.iter();
                    home.flat_map(|home| folders(&home.join("registry/src")))
                        .collect()
                }
            };
            let registries = registries.into_iter();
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
    fn in_checkouts(&self, locked: &Locked, revision: &str) -> Option<PathBuf> {
        let id = [&locked.name, &locked.version, revision].map(str::to_string);
        let mut known = self.checked_out.lock().expect("no thread stops in between");
        let find = || self.find_in_checkouts(locked, revision);
        known.entry(id).or_insert_with(find).clone()
    }

    fn find_in_checkouts(&self, locked: &Locked, revision: &str) -> Option<PathBuf> {
        let checkouts = self.cargo_home.as_ref()?.join("git/checkouts");
        // Cargo names the folder by the first characters of the revision. Two copies of a repository have the same in it.
        let mut folders = folders(&checkouts)
            .flat_map(|repository| folders(&repository))
            .filter(|folder| {
                let short = folder.file_name().and_then(|name| name.to_str());
                short.is_some_and(|short| revision.starts_with(short))
            });
        folders.find_map(|folder| {
            let files = WalkDir::new(folder).sort_by_file_name();
            let files = files.into_iter().flatten();
            let manifests = files.filter(|file| file.file_name() == "Cargo.toml");
            let named = manifests.filter_map(|file| {
                let text = std::fs::read_to_string(file.path()).ok()?;
                let package = toml::from_str::<PackageName>(&text).ok()?.package?;
                let folder = file.path().parent()?.to_path_buf();
                (package.name == locked.name).then_some((package.version, folder))
            });
            let named: Vec<_> = named.collect();
            // A repository can have tests with a package of the same name.
            let folders = named.iter().filter(|(version, _)| {
                let version = version.as_ref().and_then(|version| version.as_str());
                named.len() == 1 || version.is_none_or(|version| version == locked.version)
            });
            only(folders.map(|(_, folder)| folder.clone()))
        })
    }

    /// What a question to this package gives. `name`: what the question ends in.
    fn ask<T>(
        &self,
        number: Number,
        name: &str,
        trail: &Trail,
        question: impl Fn(&Names, &Trail) -> Answer<T>,
    ) -> Answer<T> {
        let package = self.get(number);
        if package.context.is_none() {
            return Answer::Unknown;
        }
        if trail.kind != NameKind::Bang {
            let Some(names) = package.names[Reading::Root as usize].get() else {
                return Answer::Needs(vec![(number, Reading::Root)]);
            };
            if trail.at_root {
                return question(names, trail);
            }
            // A doubt about another package is no reason to read all of this one.
            let mut trail = trail.clone();
            trail.at_root = true;
            match question(names, &trail) {
                Answer::Unknown => {}
                answer => return answer,
            }
        }
        for reading in READINGS {
            // With the features of the build, what is not there is not there for rustc either.
            if reading == Reading::AllFeatures && package.is_sure && !package.source.is_guess() {
                break;
            }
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
            match question(names, trail) {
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
        self.ask(number, name, trail, |names, trail| {
            names.macro_from_outside(self, path, name, trail)
        })
    }

    /// The module at `path`, from the root of the package. It can be one of another package.
    pub(super) fn module_in(&self, number: Number, path: &[String], trail: &Trail) -> Answer<Way> {
        let Some(name) = path.last() else {
            return Answer::Found(Way::Package(number, Vec::new()));
        };
        self.ask(number, name, trail, |names, trail| {
            names.module_from_outside(self, path, trail)
        })
    }

    /// `None` if it has no library.
    fn context_of(
        &self,
        folder: &Path,
        asked: &AskedFeatures,
    ) -> Result<Option<CrateContext>, String> {
        match &self.std {
            Some(std) => {
                let context = std.package(folder, asked);
                context.map_err(|error| error.to_string())
            }
            None => {
                let context = library_context(folder, asked, &self.root.folder);
                context.map_err(|error| error.to_string())
            }
        }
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
            && let Ok(Some(all)) = self.context_of(&package.source.folder, &AskedFeatures::All)
        {
            let _ = package.full_script.set(Script::of(Some(&all)));
            context.cfg = all.cfg;
        }
        let mut above = above.to_vec();
        above.push(number);
        let as_dependency = AsDependency {
            number,
            expands_others: reading == Reading::WithOthers,
            only_root: reading == Reading::Root,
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
    /// Whether the files of modules are left out, but for those with `#[macro_use]`.
    pub(super) only_root: bool,
    /// This package and those that wait for it. Cargo refuses a circle, but a manifest can have one.
    pub(super) above: Vec<Number>,
}

fn by_the_script_of(package: &Package) -> String {
    format!("the build script of `{}` can write more", package.label())
}

/// The only one, if there are not two.
fn only<T>(all: impl IntoIterator<Item = T>) -> Option<T> {
    let mut all = all.into_iter();
    all.next().filter(|_| all.next().is_none())
}

/// How the lock file names the registry that Cargo uses if nobody says another.
const CRATES_IO: &str = "registry+https://github.com/rust-lang/crates.io-index";

/// The checksum of a package in what Cargo keeps of the index of a registry: `make_dep_path` and `SummariesCache` in its
/// `sources/registry/index`.
fn checksum_in(index: &Path, name: &str, version: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Release {
        vers: String,
        cksum: String,
    }
    let name = name.to_lowercase();
    let folder = match name.len() {
        1 | 2 => name.len().to_string(),
        3 => format!("3/{}", name.get(..1)?),
        _ => format!("{}/{}", name.get(..2)?, name.get(2..4)?),
    };
    let text = std::fs::read(index.join(".cache").join(folder).join(name)).ok()?;
    let mut releases = text.split(|byte| *byte == 0).filter_map(|part| {
        let release: Release = serde_json::from_slice(part).ok()?;
        (release.vers == version).then_some(release.cksum)
    });
    releases.next()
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
    /// It can also be that of the workspace.
    version: Option<toml::Value>,
}

/// `Cargo.lock`
#[derive(Default, Deserialize)]
struct Lock {
    #[serde(default)]
    package: Vec<Locked>,
    /// The places in `package` of each name.
    #[serde(skip)]
    by_name: HashMap<String, Vec<usize>>,
}

#[derive(Deserialize)]
struct Locked {
    name: String,
    version: String,
    source: Option<String>,
    checksum: Option<String>,
    /// `[replace]` puts this one in its place.
    replace: Option<String>,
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

    /// Whether an entry in a list of dependencies means this one.
    fn is_meant(&self, entry: &str) -> bool {
        let mut parts = entry.splitn(3, ' ');
        // The source stands there without the revision.
        let bare = |source: &str| source.split('#').next().map(str::to_string);
        let source = |text: &str| bare(text.trim_start_matches('(').trim_end_matches(')'));
        parts.next() == Some(&self.name)
            && parts.next().is_none_or(|version| version == self.version)
            && parts
                .next()
                .map(source)
                .is_none_or(|asked| asked == self.source.as_deref().map(bare).flatten())
    }

    /// Whether the version is one that a manifest takes. Without a requirement, each is.
    fn is_taken(&self, spec: &DependencySpec) -> bool {
        spec.requirement().is_none_or(|text| {
            let version = Version::parse(&self.version);
            let requirement = Requirement::parse(text);
            requirement
                .zip(version)
                .is_some_and(|(asked, own)| asked.takes(&own))
        })
    }

    /// Whether it is from where the manifest says. A `[patch]` changes that.
    fn is_from(&self, spec: &DependencySpec) -> bool {
        let source = self.source.as_deref();
        match (spec.path(), spec.git()) {
            (Some(_), _) => source.is_none(),
            (None, Some(url)) => {
                let git = source.and_then(|source| source.strip_prefix("git+"));
                let own = git.map(|git| git.split(['?', '#']).next().unwrap_or_default());
                own.is_some_and(|own| repository(own) == repository(url))
            }
            (None, None) => source.is_some_and(|source| !source.starts_with("git+")),
        }
    }

    /// Whether it is the branch, tag or revision that the manifest says.
    fn has_reference(&self, spec: &DependencySpec) -> bool {
        let source = self
            .source
            .as_deref()
            .and_then(|source| source.split('#').next());
        let own = source.and_then(|source| Some(source.split_once('?')?.1.to_string()));
        let asked = [
            ("branch", spec.branch()),
            ("tag", spec.tag()),
            ("rev", spec.rev()),
        ];
        let asked = asked
            .into_iter()
            .find_map(|(key, name)| Some(format!("{key}={}", name?)));
        own == asked
    }
}

/// Without what Cargo leaves out when it compares two: `CanonicalUrl`.
fn repository(url: &str) -> String {
    let url = url.trim_end_matches('/');
    let url = match url.contains("github.com") {
        true => url.to_lowercase(),
        false => url.to_string(),
    };
    url.strip_suffix(".git").unwrap_or(&url).to_string()
}

impl Lock {
    fn with_index(mut self) -> Self {
        for (place, package) in self.package.iter().enumerate() {
            let places = self.by_name.entry(package.name.clone()).or_default();
            places.push(place);
        }
        self
    }

    fn named(&self, name: &str) -> impl Iterator<Item = &Locked> {
        let places = self.by_name.get(name).into_iter().flatten();
        places.map(|place| &self.package[*place])
    }

    /// The names and versions of what a package depends on.
    fn needs_of(&self, name: &str, version: &str) -> Vec<(String, String)> {
        let same = self.named(name).filter(|one| one.version == version);
        let listed = same.flat_map(|one| &one.dependencies);
        let needs = listed.flat_map(|entry| {
            let named = self.named(entry.split(' ').next().unwrap_or_default());
            named.filter(move |one| one.is_meant(entry))
        });
        needs
            .map(|one| (one.name.clone(), one.version.clone()))
            .collect()
    }

    /// What a dependency is. If the file does not have the one that depends on it, it is that of another project.
    fn find(
        &self,
        name: &str,
        spec: &DependencySpec,
        dependent: &Dependent,
        is_patched: impl Fn() -> bool,
    ) -> Listed<'_> {
        let same = self.named(dependent.name);
        let same = same.filter(|package| package.version == dependent.version);
        let entries: Vec<_> = same.flat_map(|package| &package.dependencies).collect();
        let is_listed = |one: &Locked| entries.iter().any(|entry| one.is_meant(entry));
        let named = self.named(name);
        // One package can depend on two versions of another, each with a name of its own.
        let mut all: Vec<_> = named
            .filter(|one| is_listed(one) && one.is_taken(spec))
            .collect();
        if all.len() > 1 && !is_patched() {
            let of_source = all.iter().copied().filter(|one| one.is_from(spec));
            let of_source: Vec<_> = of_source.collect();
            let exact = of_source
                .iter()
                .copied()
                .filter(|one| one.has_reference(spec));
            let found = match (&of_source[..], spec.git()) {
                (_, Some(_)) => only(exact),
                (_, None) => only(of_source.iter().copied()),
            };
            all = found.map_or(all, |one| vec![one]);
        }
        match all[..] {
            [] => Listed::Nothing,
            [one] => Listed::One(one),
            _ => Listed::Several(all),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::nodes::{CallGap, CallOutcome};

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
        let lock: Lock = toml::from_str::<Lock>(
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
        .expect("reads")
        .with_index();
        let find = |dependent: &str, version: &str, name: &str, asks: &str| {
            let folder = Path::new("");
            let dependent = Dependent {
                name: dependent,
                version,
                folder,
            };
            let spec = DependencySpec::Version(asks.to_string());
            match lock.find(name, &spec, &dependent, || false) {
                Listed::One(found) => Some(found.version.as_str()),
                _ => None,
            }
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
        let registry = home
            .path()
            .join("registry/src/index.crates.io-1949cf8c6b5b557f");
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
        let root = Root {
            folder: home.path().to_path_buf(),
            lock_file: Some(lock_file),
        };
        let packages = Packages::new(root, Some(home.path().to_path_buf()));
        let folder = |packages: &Packages, dependent: &str, name: &str, asks: &str| {
            let dependent = Dependent {
                name: dependent,
                version: "0.1.0",
                folder: home.path(),
            };
            let spec = DependencySpec::Version(asks.to_string());
            let source = packages.source_of(name, &spec, &dependent)?;
            let folder = source.folder.file_name()?.to_str()?.to_string();
            Some((folder, source.is_guess()))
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

    /// The packages of `home/app`, whose lock file has `locked` below the package `app`, and in `files` what else there is.
    fn packages_with(home: &Path, needs: &str, locked: &str, files: &[(&str, &str)]) -> Packages {
        let app = format!(
            "[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [{needs}]\n{locked}"
        );
        write_in(home, "app/Cargo.lock", &app);
        write_in(home, "app/Cargo.toml", &package("app", ""));
        for (path, text) in files {
            write_in(home, path, text);
        }
        let root = Root::with_lock(&home.join("app"));
        Packages::new(root, Some(home.to_path_buf()))
    }

    /// The folder in `home` of what `line` means in the manifest of `app`, and why that is a guess.
    fn found(packages: &Packages, name: &str, line: &str) -> Option<(String, Option<Guess>)> {
        #[derive(Deserialize)]
        struct Line {
            line: DependencySpec,
        }
        let Line { line } = toml::from_str(&format!("line = {line}")).expect("a dependency");
        let dependent = Dependent {
            name: "app",
            version: "0.1.0",
            folder: &packages.root.folder,
        };
        let source = packages.source_of(name, &line, &dependent)?;
        let home = packages.cargo_home.as_ref().expect("a home");
        let folder = source.folder.strip_prefix(home).expect("in it");
        Some((folder.to_str()?.to_string(), source.guess))
    }

    fn locked(name: &str, version: &str, source: &str, rest: &str) -> String {
        format!(
            "[[package]]\nname = \"{name}\"\nversion = \"{version}\"\nsource = \"{source}\"\n{rest}"
        )
    }

    const MAIN: &str = "registry/src/index.crates.io-1949cf8c6b5b557f";

    /// `old = { package = "bits", git = ".." }` beside `bits = "2"`: the first one in the lock file is not that of both.
    #[test]
    fn a_repository_and_a_registry_have_a_package_of_one_name() {
        for git_version in ["1.3.2", "2.9.1"] {
            let dir = tempfile::tempdir().expect("a folder");
            let git = "git+https://example.com/bits.git";
            let other = "git+https://example.com/fork?branch=next";
            let needs = format!(
                "\"bits {git_version} ({git})\", \"bits 2.9.1 ({CRATES_IO})\", \"bits 0.1.0\""
            );
            let lock = [
                locked("bits", git_version, &format!("{git}#abcdef0123"), ""),
                locked("bits", "0.1.0", &format!("{other}#fedcba9876"), ""),
                locked("bits", "2.9.1", CRATES_IO, ""),
            ]
            .concat();
            let bits = |version: &str| package("bits", "").replace("0.1.0", version);
            let packages = packages_with(
                dir.path(),
                &needs,
                &lock,
                &[
                    (&format!("{MAIN}/bits-2.9.1/Cargo.toml"), &bits("2.9.1")),
                    (
                        "git/checkouts/bits-1/abcdef0/Cargo.toml",
                        &bits(git_version),
                    ),
                    // Beside a test with a package of the same name
                    (
                        "git/checkouts/fork-1/fedcba9/tests/a/Cargo.toml",
                        &bits("0.0.1"),
                    ),
                    ("git/checkouts/fork-1/fedcba9/z/Cargo.toml", &bits("0.1.0")),
                ],
            );
            let found = |line: &str| found(&packages, "bits", line);
            let sure = |folder: &str| Some((folder.to_string(), None));
            assert_eq!(found("\"2\""), sure(&format!("{MAIN}/bits-2.9.1")));
            // Cargo compares the names of repositories without the ending.
            let line = "{ git = \"https://example.com/bits\" }";
            assert_eq!(found(line), sure("git/checkouts/bits-1/abcdef0"));
            let line = "{ git = \"https://example.com/fork\", branch = \"next\" }";
            assert_eq!(found(line), sure("git/checkouts/fork-1/fedcba9/z"));
            // The lock file is of another state of the manifest.
            let line = "{ git = \"https://example.com/fork\", branch = \"old\" }";
            assert_eq!(found(line), None);
        }
    }

    /// Both registries have `bits` 2.9.1, and only the checksum tells which folder is from which.
    #[test]
    fn two_registries_have_one_version() {
        let dir = tempfile::tempdir().expect("a folder");
        let company = "registry+https://a.example.com/index";
        let release = |sum: &str| {
            format!(
                "\u{1}\0etag\02.9.1\0{{\"name\":\"bits\",\"vers\":\"2.9.1\",\"cksum\":\"{sum}\"}}\0"
            )
        };
        let bits = package("bits", "");
        let files = [
            (
                "registry/src/a.example.com-2/bits-2.9.1/Cargo.toml",
                bits.clone(),
            ),
            (
                "registry/src/a.example.com-1/bits-2.9.1/Cargo.toml",
                bits.clone(),
            ),
            (&format!("{MAIN}/bits-2.9.1/Cargo.toml"), bits),
            (
                "registry/index/a.example.com-1/.cache/bi/ts/bits",
                release("11"),
            ),
            (
                "registry/index/a.example.com-2/.cache/bi/ts/bits",
                release("22"),
            ),
        ];
        let files = files.each_ref().map(|(path, text)| (*path, &text[..]));
        let line = "{ version = \"2\", registry = \"company\" }";
        for (sum, folder) in [("11", Some("1")), ("22", Some("2")), ("33", None)] {
            let lock = locked("bits", "2.9.1", company, &format!("checksum = \"{sum}\"\n"));
            let packages = packages_with(dir.path(), "\"bits\"", &lock, &files);
            let found = found(&packages, "bits", line).expect("some folder");
            match folder {
                Some(end) => {
                    let folder = format!("registry/src/a.example.com-{end}/bits-2.9.1");
                    assert_eq!(found, (folder, None));
                }
                None => assert_eq!(found.1, Some(Guess::Unlisted)),
            }
        }
        let lock = locked("bits", "2.9.1", CRATES_IO, "checksum = \"44\"\n");
        let packages = packages_with(dir.path(), "\"bits\"", &lock, &files);
        let expected = (format!("{MAIN}/bits-2.9.1"), None);
        assert_eq!(found(&packages, "bits", "\"2\""), Some(expected));
    }

    /// `paths` can put another package in the place of each, and the lock file does not say so.
    #[test]
    fn a_setting_of_cargo_makes_each_package_a_guess() {
        let bits = (
            &*format!("{MAIN}/bits-2.9.1/Cargo.toml"),
            &*package("bits", ""),
        );
        let near = ("near/Cargo.toml", &*package("near", ""));
        let harmless =
            "[build]\ntarget-dir = \"out\"\n[source.crates-io]\nreplace-with = \"mirror\"\n";
        for (config, guess) in [
            (
                ("app/.cargo/config.toml", "paths = [\"../bits\"]"),
                Some(Guess::Setting),
            ),
            (
                ("config.toml", "paths = [\"../bits\"]"),
                Some(Guess::Setting),
            ),
            (
                ("app/.cargo/config", "include = \"more.toml\""),
                Some(Guess::Setting),
            ),
            (("app/.cargo/config.toml", "no table"), Some(Guess::Setting)),
            (("app/.cargo/config.toml", harmless), None),
        ] {
            let dir = tempfile::tempdir().expect("a folder");
            let lock = locked("bits", "2.9.1", CRATES_IO, "");
            let packages = packages_with(dir.path(), "\"bits\"", &lock, &[bits, near, config]);
            let folder = format!("{MAIN}/bits-2.9.1");
            assert_eq!(
                found(&packages, "bits", "\"2\""),
                Some((folder, guess)),
                "{config:?}"
            );
            let line = "{ path = \"../near\" }";
            assert_eq!(
                found(&packages, "near", line),
                Some(("near".to_string(), guess))
            );
        }
    }

    /// `[replace]` in the manifest of the workspace, and two that nobody can tell apart.
    #[test]
    fn what_the_lock_file_leaves_open_is_a_guess() {
        let dir = tempfile::tempdir().expect("a folder");
        let bits = package("bits", "");
        let files = ["1.3.2", "2.9.1"].map(|version| format!("{MAIN}/bits-{version}/Cargo.toml"));
        let files = files.each_ref().map(|path| (&path[..], &bits[..]));
        let replaced = locked("bits", "2.9.1", CRATES_IO, "replace = \"bits 2.9.1\"\n");
        let both = [
            locked("bits", "1.3.2", CRATES_IO, ""),
            locked("bits", "2.9.1", CRATES_IO, ""),
        ]
        .concat();
        for lock in [replaced, both] {
            let packages = packages_with(dir.path(), "\"bits\"", &lock, &files);
            let expected = (format!("{MAIN}/bits-2.9.1"), Some(Guess::Several));
            assert_eq!(
                found(&packages, "bits", "\">=1\""),
                Some(expected),
                "{lock}"
            );
        }
    }

    fn write_in(dir: &Path, path: &str, text: &str) {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
        std::fs::write(path, text).expect("a file");
    }

    fn package(name: &str, rest: &str) -> String {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{rest}")
    }

    /// `other` can have a module `load`. That is a reason to read `other`, and not to read all of `load`.
    #[test]
    fn a_glob_of_one_package_leaves_another_unread() {
        let dir = tempfile::tempdir().expect("a folder");
        let write = |path: &str, text: &str| write_in(dir.path(), path, text);
        let needs =
            "[dependencies]\nload = { path = \"../load\" }\nother = { path = \"../other\" }\n";
        write("app/Cargo.toml", &package("app", needs));
        write("app/src/lib.rs", "use other::*;\n#[load::wrap] fn act() {}");
        write(
            "load/Cargo.toml",
            &package("load", "[lib]\nproc-macro = true\n"),
        );
        let wrap = "#[proc_macro_attribute] pub fn wrap(_: T, item: T) -> T { item }";
        write("load/src/lib.rs", wrap);
        write("other/Cargo.toml", &package("other", ""));
        write("other/src/lib.rs", "mod deep;\npub use deep::*;");
        write("other/src/deep.rs", "pub struct Lamp;");
        let known = KnownPackages::in_home(dir.path().join("home"));
        let graph = crate::parse_crate_with_packages(&dir.path().join("app"), &known);
        let graph = graph.expect("parses").merged_graph.expect("one graph");
        let kept = known.kept.lock().expect("no panic").pop();
        let kept = kept.expect("the packages are kept");
        let is_read = |name: &str| {
            let known = kept.known.read().expect("no panic");
            let mut packages = known.iter().flatten();
            let package = packages.find(|one| one.source.folder.ends_with(name));
            let package = package.expect("it was asked");
            package.names[Reading::Alone as usize].get().is_some()
        };
        assert!(is_read("other"));
        assert!(!is_read("load"));
        let [call] = &graph.graph.macro_calls[..] else {
            panic!("{:?}", graph.graph.macro_calls);
        };
        assert!(
            matches!(&call.outcome, CallOutcome::Gap(CallGap::Procedural { package, .. }) if package == "load 0.1.0"),
            "{:?}",
            call.outcome
        );
    }

    /// What a macro makes was compared for one source with some features. Cargo builds it with all that anybody asks for.
    #[test]
    fn a_macro_counts_as_compared_only_with_features_that_change_nothing() {
        let (one, two) = ("resolver = \"1\"", "resolver = \"2\"");
        // For each: what `app` needs, what `other` needs, and whether `serde_derive` is as it was compared
        for (resolver, app, other, expected) in [
            (two, "[dependencies]\nserde_derive = \"1\"", "", true),
            (
                two,
                "[dependencies]\nserde_derive = { version = \"1\", features = [\"deserialize_in_place\"] }",
                "",
                false,
            ),
            (
                two,
                "[dependencies]\nserde_derive = \"1\"",
                "[dependencies]\nserde_derive = { version = \"1\", features = [\"deserialize_in_place\"] }",
                false,
            ),
            // Only the tests of another member
            (
                two,
                "[dependencies]\nserde_derive = \"1\"",
                "[dev-dependencies]\nserde_derive = { version = \"1\", features = [\"deserialize_in_place\"] }",
                false,
            ),
            // One that nobody has looked at
            (
                two,
                "[dependencies]\nserde_derive = { version = \"1\", features = [\"new\"] }",
                "",
                false,
            ),
            // Of a package below
            (
                two,
                "[dependencies]\nserde_derive = \"1\"\n[build-dependencies]\nsyn = { version = \"2\", features = [\"full\"] }",
                "",
                true,
            ),
            (
                two,
                "[dependencies]\nserde_derive = \"1\"\n[build-dependencies]\nsyn = { version = \"2\", features = [\"new\"] }",
                "",
                false,
            ),
            // The program has a `syn` of its own, but not with the first resolver.
            (
                two,
                "[dependencies]\nserde_derive = \"1\"\nsyn = { version = \"2\", features = [\"new\"] }",
                "",
                true,
            ),
            (
                one,
                "[dependencies]\nserde_derive = \"1\"\nsyn = { version = \"2\", features = [\"new\"] }",
                "",
                false,
            ),
            // No line for the package below, and it has a feature
            (
                two,
                "[dependencies]\nserde_derive = \"1\"\n[build-dependencies]\nlow = { version = \"1\", features = [\"new\"] }",
                "",
                false,
            ),
        ] {
            let dir = tempfile::tempdir().expect("a folder");
            let write = |path: &str, text: &str| write_in(dir.path(), path, text);
            write(
                "Cargo.toml",
                &format!("[workspace]\n{resolver}\nmembers = [\"app\", \"other\"]\n"),
            );
            for (name, needs) in [("app", app), ("other", other)] {
                write(&format!("{name}/Cargo.toml"), &package(name, needs));
                write(&format!("{name}/src/lib.rs"), "");
            }
            let library = |name: &str, version: &str, rest: &str| {
                let folder = format!("home/{MAIN}/{name}-{version}");
                let text = package(name, rest).replace("0.1.0", version);
                write(&format!("{folder}/Cargo.toml"), &text);
                write(&format!("{folder}/src/lib.rs"), "");
                write(&format!("{folder}/.cargo-ok"), "");
            };
            library(
                "serde_derive",
                "1.0.228",
                "[features]\ndefault = []\ndeserialize_in_place = []\nnew = []\n[lib]\nproc-macro = true\n\
                 [dependencies]\nsyn = \"2\"\nlow = \"1\"\n",
            );
            library(
                "syn",
                "2.0.100",
                "[features]\ndefault = [\"derive\"]\nderive = []\nfull = []\nnew = []\n",
            );
            library("low", "1.0.0", "[features]\nnew = []\n");
            let lock = [
                "version = 4\n".to_string(),
                locked(
                    "serde_derive",
                    "1.0.228",
                    CRATES_IO,
                    "dependencies = [\"low\", \"syn\"]\n",
                ),
                locked("syn", "2.0.100", CRATES_IO, ""),
                locked("low", "1.0.0", CRATES_IO, ""),
            ];
            let members = ["app", "other"].map(|name| {
                format!(
                    "[[package]]\nname = \"{name}\"\nversion = \"0.1.0\"\ndependencies = [\"low\", \"serde_derive\", \"syn\"]\n"
                )
            });
            write("Cargo.lock", &[lock.concat(), members.concat()].concat());
            let root = Root::with_lock(&dir.path().normalize());
            let packages = Packages::new(root, Some(dir.path().join("home")));
            let folder = dir
                .path()
                .join("home")
                .join(MAIN)
                .join("serde_derive-1.0.228");
            let context = packages.context_of(&folder, &AskedFeatures::default());
            let context = context.expect("a manifest").expect("a library");
            assert_eq!(
                packages.has_compared_features(&folder, &context),
                expected,
                "{resolver}\n{app}\n{other}"
            );
        }
    }

    /// The workspace of ploke itself.
    fn own_workspace() -> Packages {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        Packages::new(Root::with_lock(&root.normalize()), cargo_home())
    }

    #[test]
    fn the_own_macros_have_the_source_that_was_compared() {
        let packages = own_workspace();
        let context = |folder: &Path| {
            let context = packages.context_of(folder, &AskedFeatures::default());
            context.expect("a manifest").expect("a library")
        };
        let found = packages
            .build()
            .macro_folders()
            .map(|folder| (folder, context(folder)));
        let found: Vec<_> = found.collect();
        let mut hashes = Vec::new();
        for own in ModelledDerive::SOURCES {
            let label = |context: &CrateContext| format!("{} {}", context.name, context.version);
            let (folder, context) = (found.iter())
                .find(|(_, context)| label(context) == own.package)
                .unwrap_or_else(|| panic!("no {}", own.package));
            let hash = packages
                .source_hash(folder, context)
                .expect("it has a hash");
            hashes.push((own.package, hash.to_string()));
            assert!(
                context.features().keys().next().is_none(),
                "features of {}",
                own.package
            );
        }
        let compared = ModelledDerive::SOURCES.iter();
        let compared: Vec<_> = compared
            .map(|own| (own.package, own.hash().to_string()))
            .collect();
        assert_eq!(
            hashes, compared,
            "a macro, or a package that it needs, is another one than the one that the rules in \
             `ploke-mbe/src/modelled/own.rs` follow. Until that is repaired, nobody knows what it makes. Follow the change \
             there, take each new way through the macro in `ploke-mbe/tests/rustc/own.rs`, run `make.sh` beside it, and write the \
             new hash into `ModelledDerive::SOURCES`",
        );
        let all: BTreeSet<_> = ModelledDerive::SOURCES
            .iter()
            .map(|own| own.package)
            .collect();
        assert_eq!(packages.own_sources(), all);
    }

    /// Without a lock file nobody knows the features, so `load` is read with all of them too.
    #[test]
    fn a_download_with_a_build_script_stays() {
        let dir = tempfile::tempdir().expect("a folder");
        let write = |path: &str, text: &str| write_in(dir.path(), path, text);
        let load = "home/registry/src/index.crates.io-1949cf8c6b5b557f/load-0.1.0";
        write(
            "app/Cargo.toml",
            &package("app", "[dependencies]\nload = \"0.1\"\n"),
        );
        write("app/src/lib.rs", "load::load! {}");
        write(
            &format!("{load}/Cargo.toml"),
            &package("load", "[features]\nmore = []\n"),
        );
        write(&format!("{load}/build.rs"), "fn main() {}");
        write(&format!("{load}/.cargo-ok"), "");
        let library = "#[cfg(feature = \"more\")]\n#[macro_export]\nmacro_rules! load { () => {} }";
        write(&format!("{load}/src/lib.rs"), library);
        let known = KnownPackages::in_home(dir.path().join("home"));
        crate::parse_crate_with_packages(&dir.path().join("app"), &known).expect("parses");
        let kept = known.kept.lock().expect("no panic").pop();
        let kept = kept
            .and_then(Packages::still_valid)
            .expect("nothing has changed");
        let load = kept.get(0);
        assert!(load.names.iter().any(|names| names.get().is_some()));
        assert!(load.script.told.is_some());
    }
}
