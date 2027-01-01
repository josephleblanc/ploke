//! Whether Cargo would run a build script again, from what Cargo wrote down when it ran it
//! (`src/compiler/fingerprint/mod.rs` of cargo 1.101.0).
//!
//! A unit is stale when a file that it reads is newer than what it made, when a variable that it reads has another
//! value, when a unit that it needs is stale or was made later, or, for a script that named no input, when the newest
//! file of its package is another one than when it ran. What cannot be read is stale too: the result of the script
//! counts as missing, not as fresh.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use cargo_toml::{Inheritable, Manifest, OptionalFile};
use walkdir::WalkDir;

use super::{
    CargoSettings, Folders, Local, Record, ScriptDoubt, Unit, cargo_home, changed_at, units_in,
};

/// A package as the comparison needs it: its folder, the values of `CARGO_PKG_*` that Cargo keeps with a build, and
/// the packages whose units are joined to its build script.
#[derive(Clone)]
pub(super) struct Package {
    pub(super) name: String,
    pub(super) root: PathBuf,
    tracked: BTreeMap<&'static str, String>,
    /// With the folder, when it is a `path` dependency.
    neighbours: Vec<(String, Option<PathBuf>)>,
}

impl Package {
    /// `workspace`: the folder with the `Cargo.toml` that has the `[workspace.package]` the package takes from.
    pub(super) fn load(root: &Path, workspace: &Path) -> Option<Self> {
        let manifest = Manifest::from_path(root.join("Cargo.toml")).ok()?;
        let package = manifest.package.as_ref()?;
        let shared = Manifest::from_path(workspace.join("Cargo.toml"))
            .ok()
            .and_then(|manifest| manifest.workspace)
            .and_then(|workspace| workspace.package);
        let shared = shared.as_ref();
        let text = |own: &Option<Inheritable<String>>, shared: Option<&Option<String>>| match own {
            Some(Inheritable::Set(value)) => value.clone(),
            _ => shared
                .and_then(Option::as_deref)
                .unwrap_or_default()
                .to_string(),
        };
        let readme = |own: &Inheritable<OptionalFile>, shared: Option<&OptionalFile>| {
            let file = match own {
                Inheritable::Set(file) => Some(file),
                Inheritable::Inherited => shared,
            };
            match file {
                Some(OptionalFile::Path(path)) => path.to_string_lossy().into_owned(),
                _ => String::new(),
            }
        };
        let authors = match &package.authors {
            Inheritable::Set(authors) => authors.clone(),
            Inheritable::Inherited => shared
                .and_then(|shared| shared.authors.clone())
                .unwrap_or_default(),
        };
        let mut tracked = BTreeMap::new();
        tracked.insert(
            "CARGO_PKG_DESCRIPTION",
            text(&package.description, shared.map(|s| &s.description)),
        );
        tracked.insert(
            "CARGO_PKG_HOMEPAGE",
            text(&package.homepage, shared.map(|s| &s.homepage)),
        );
        tracked.insert(
            "CARGO_PKG_REPOSITORY",
            text(&package.repository, shared.map(|s| &s.repository)),
        );
        tracked.insert(
            "CARGO_PKG_LICENSE",
            text(&package.license, shared.map(|s| &s.license)),
        );
        let file = |own: &Option<Inheritable<PathBuf>>, shared: Option<&Option<PathBuf>>| match own
        {
            Some(Inheritable::Set(path)) => path.to_string_lossy().into_owned(),
            _ => shared
                .and_then(Option::as_deref)
                .map_or_else(String::new, |path| path.to_string_lossy().into_owned()),
        };
        tracked.insert(
            "CARGO_PKG_LICENSE_FILE",
            file(&package.license_file, shared.map(|s| &s.license_file)),
        );
        tracked.insert("CARGO_PKG_AUTHORS", authors.join(":"));
        tracked.insert(
            "CARGO_PKG_RUST_VERSION",
            text(&package.rust_version, shared.map(|s| &s.rust_version)),
        );
        tracked.insert(
            "CARGO_PKG_README",
            readme(&package.readme, shared.map(|s| &s.readme)),
        );
        let neighbours = neighbours(root, &manifest, package.name());
        Some(Self {
            name: package.name().to_string(),
            root: root.to_path_buf(),
            tracked,
            neighbours,
        })
    }

    /// The value that Cargo compares for a variable that a build script read, or `None` when Cargo does not keep it.
    fn tracked(&self, key: &str) -> Option<String> {
        self.tracked.get(key).cloned()
    }
}

/// The packages whose units are joined to a build script (`connect_run_custom_build_deps` of
/// `src/compiler/unit_dependencies.rs`): the package itself, the build dependencies of the script, and the packages
/// with `links` that the package depends on. The dependencies of targets are among them, as Cargo's records name
/// the package and not the place of its line.
fn neighbours(root: &Path, manifest: &Manifest, own: &str) -> Vec<(String, Option<PathBuf>)> {
    let targets = manifest.target.values();
    let tables = std::iter::once(&manifest.dependencies)
        .chain(std::iter::once(&manifest.build_dependencies))
        .chain(targets.flat_map(|target| [&target.dependencies, &target.build_dependencies]));
    let others = tables.flatten().map(|(key, dependency)| {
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

/// The question whether Cargo runs the build scripts of a workspace again, with what is read more than once.
pub(super) struct Question<'a> {
    workspace: &'a Path,
    target: &'a Path,
    triple: &'a str,
    settings: &'a CargoSettings,
    /// Under these folders Cargo does not look at the times of files (`find_stale_file`).
    skipped: Vec<PathBuf>,
    /// By the name of the package.
    units: HashMap<String, Vec<Unit>>,
    packages: HashMap<PathBuf, Option<Package>>,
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
        settings: &'a CargoSettings,
    ) -> Self {
        let skipped = cargo_home()
            .map(|home| ["git", "registry"].map(|part| home.join(part)).to_vec())
            .unwrap_or_default();
        Self {
            workspace,
            target: &folders.target,
            triple,
            settings,
            skipped,
            units: HashMap::new(),
            packages: HashMap::new(),
            sources: HashMap::new(),
            fresh: HashSet::new(),
        }
    }

    /// Why Cargo runs the script again whose output is in `unit`. When the records do not say, that is a reason
    /// too: the result counts as missing, not as fresh.
    pub(super) fn doubt(&mut self, unit: &Unit, package: &Package) -> Option<ScriptDoubt> {
        let unread = || ScriptDoubt::Unread(unit.records.clone());
        let record = unit.record("run-build-script-").ok().flatten();
        let Some((record, _)) = record.filter(|(record, _)| !record.local.is_empty()) else {
            return Some(unread());
        };
        let Some(when) = changed_at(&unit.output) else {
            return Some(ScriptDoubt::InputChanged(unit.output.clone()));
        };
        self.stale(&record, unit, package, when)
    }

    /// `Fingerprint::compare` and `check_filesystem` of Cargo, for one unit and the units it needs. The units it
    /// needs come first: a doubt about the build of the script itself says more than one about its inputs.
    fn stale(
        &mut self,
        record: &Record,
        unit: &Unit,
        package: &Package,
        when: SystemTime,
    ) -> Option<ScriptDoubt> {
        if self.fresh.contains(&unit.records) {
            return None;
        }
        for (_, name, _, number) in &record.deps {
            let Some((other, other_package)) = self.unit_of(package, *number) else {
                return Some(ScriptDoubt::DependencyChanged(name.clone()));
            };
            let Ok(Some((record, _))) = other.any_record() else {
                return Some(ScriptDoubt::DependencyChanged(other_package.name.clone()));
            };
            let Some(made) = made_at(&other) else {
                return Some(ScriptDoubt::DependencyChanged(other_package.name.clone()));
            };
            match self.stale(&record, &other, &other_package, made) {
                // What is wrong with a unit of another package is said with its name: its script is what this
                // one needs.
                Some(doubt) if other_package.name == package.name => return Some(doubt),
                Some(_) => return Some(ScriptDoubt::DependencyChanged(other_package.name.clone())),
                None => {}
            }
            // `StaleDependency`: what the unit made is newer than what this one did.
            if made > when {
                return Some(ScriptDoubt::DependencyChanged(other_package.name.clone()));
            }
        }
        for local in &record.local {
            match local {
                Local::Precalculated(text) => {
                    if let Some(doubt) = self.package_changed(text, package, when) {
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

    /// `find_stale_item` for `CheckDepInfo`: the sources of the unit against the time of its dep-info, and the
    /// variables that the build of the script read against their values now.
    fn sources_changed(&self, unit: &Unit, package: &Package) -> Option<ScriptDoubt> {
        let list = std::fs::read_dir(&unit.records)
            .into_iter()
            .flatten()
            .flatten();
        let list = list.map(|file| file.path()).find(|file| {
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
        text: &str,
        package: &Package,
        when: SystemTime,
    ) -> Option<ScriptDoubt> {
        // The form is `<seconds>.<nanoseconds>s (<path from the folder of the package>)`. A package from the
        // registry or from Git has its version there instead.
        let Some((_, path)) = text
            .strip_suffix(')')
            .and_then(|text| text.split_once("s ("))
        else {
            return None;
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
            .or_else(|| self.settings.env.get(key).cloned().flatten())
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
                let root = match path {
                    Some(root) => Some(root.clone()),
                    None => self.source_of(name),
                };
                let root = root?;
                let package = self.package(&root)?;
                return Some((unit.clone(), package));
            }
        }
        None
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
        let workspace = self.workspace;
        self.packages
            .entry(root.to_path_buf())
            .or_insert_with(|| Package::load(root, workspace))
            .clone()
    }

    /// Where a package from the registry or from Git has its source: the first file that rustc listed for a unit
    /// of it is in it, and the nearest `Cargo.toml` above that file is its manifest.
    fn source_of(&mut self, name: &str) -> Option<PathBuf> {
        if let Some(source) = self.sources.get(name) {
            return source.clone();
        }
        let source = self.units_of(name).iter().find_map(|unit| {
            let lists = WalkDir::new(&unit.files).max_depth(1).into_iter().flatten();
            let list = lists
                .map(|entry| entry.into_path())
                .find(|file| file.extension().is_some_and(|ext| ext == "d"))?;
            let first = std::fs::read_to_string(list).ok()?;
            let first = super::files_of(&first).into_iter().next()?;
            first
                .ancestors()
                .find(|folder| folder.join("Cargo.toml").is_file())
                .map(Path::to_path_buf)
        });
        self.sources.insert(name.to_string(), source.clone());
        source
    }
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
fn made_at(unit: &Unit) -> Option<SystemTime> {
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
