//! The features that each package of a build has, as Cargo works them out.
//!
//! Cargo compiles a package once with what all others in the build ask for. The build here is that of the whole
//! workspace, `cargo build --workspace`, for the platform that is ingested. How far features are shared depends on
//! the `resolver`:
//!
//! - 1: everything counts, also what only build scripts, tests or other platforms need.
//! - 2 and 3: tables for other platforms do not count. What runs while others are compiled, procedural macros and
//!   build scripts, has features of its own, and so has what `cargo test` builds. They differ only in the versions
//!   that they choose, which the lock file has.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cargo_toml::{DepsSet, Edition, Manifest, Resolver};

use super::packages::{Dependent, Guess, Lost, Mark, Packages, Source, UnreadFile};
use crate::discovery::single_crate::{dependencies_from_cargo_toml, features_from_cargo_toml};
use crate::discovery::{CrateContext, DependencySpec, Features, locate_workspace_manifest};
use crate::parser::visitor::{ActiveCfg, all_features};
use crate::resolve::module_tree::PathNormalize as _;

/// What a package is built for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(super) struct Part {
    /// `cargo test`
    pub(super) for_tests: bool,
    /// Something that runs while others are compiled.
    pub(super) for_host: bool,
}

/// The same one first that most questions are about.
const PARTS: [Part; 4] = [
    part(false, false),
    part(true, false),
    part(false, true),
    part(true, true),
];

const fn part(for_tests: bool, for_host: bool) -> Part {
    Part {
        for_tests,
        for_host,
    }
}

/// One package in one part, by its folder.
type Place = (Arc<Path>, Part);

/// The features of a package.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Enabled {
    pub(super) names: BTreeSet<String>,
    /// `false` if something that is not on disk, or not known for sure, can ask for more.
    pub(super) is_sure: bool,
}

/// The features with which the build compiles a package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildFeatures {
    /// With `cargo build --workspace`.
    pub normal: BTreeSet<String>,
    /// With `cargo test --workspace`.
    pub tests: BTreeSet<String>,
}

pub(super) struct Build {
    enabled: HashMap<Place, Enabled>,
    /// The features of all packages that are no members, as one text. Any member can change them for all others.
    pub(super) outside: String,
    /// The first part in which a package, and all that it needs, is the same.
    same: HashMap<Place, Part>,
    /// Whether each package that it needs is on disk.
    pub(super) has_all: bool,
    /// The names of those that it needs and that are not on disk, or of which it can have several, each with the part that
    /// asks. Also without a lock file, where [`Self::has_all`] is never true.
    lacking: BTreeSet<(String, bool)>,
    /// With features of their own for each part, see [`Resolver`].
    has_parts: bool,
    macros: HashSet<Arc<Path>>,
    /// What each package asks for by itself, in any part.
    needs: HashMap<Arc<Path>, BTreeSet<Arc<Path>>>,
    /// The names of the libraries in the text of others.
    libraries: HashMap<Arc<Path>, String>,
    /// The manifests that somebody can change.
    pub(super) manifests: Vec<(PathBuf, Option<Mark>)>,
    /// The manifests that could not be read.
    pub(super) unread: Vec<UnreadFile>,
    pub(super) selection: Selection,
}

/// The packages that are built, and how.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Selection {
    members: Vec<PathBuf>,
    has_parts: bool,
}

impl Selection {
    pub(super) fn has(&self, package: &Path) -> bool {
        self.members.iter().any(|member| member == package)
    }

    /// `root`: the folder of a workspace, or of a package that is in none.
    pub(super) fn of(root: &Path) -> Self {
        let manifest = std::fs::read(root.join("Cargo.toml")).ok();
        let manifest = manifest.and_then(|text| Manifest::from_slice(&text).ok());
        let package = manifest.as_ref().and_then(|one| one.package.as_ref());
        let workspace = manifest.as_ref().and_then(|one| one.workspace.as_ref());
        let resolver = match (workspace, package) {
            (Some(workspace), _) if workspace.resolver.is_some() => workspace.resolver,
            (_, Some(package)) => package.resolver.or_else(|| {
                let shared = || workspace?.package.as_ref()?.edition;
                let edition = package.edition.get().ok().copied().or_else(shared);
                let edition = edition.unwrap_or_default();
                Some(match edition {
                    Edition::E2015 | Edition::E2018 => Resolver::V1,
                    Edition::E2021 => Resolver::V2,
                    _ => Resolver::V3,
                })
            }),
            _ => None,
        };
        let members = workspace.and_then(|_| locate_workspace_manifest(root).ok()?.1.workspace);
        Self {
            members: members.map_or_else(|| vec![root.to_path_buf()], |found| found.members),
            has_parts: !matches!(resolver, None | Some(Resolver::V1)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Normal,
    Build,
    Dev,
}

/// An entry of a table with dependencies.
struct Need {
    key: String,
    spec: DependencySpec,
    kind: Kind,
    /// Whether the table is for this platform.
    is_here: bool,
}

impl Need {
    fn is_optional(&self) -> bool {
        self.spec.is_optional() == Some(true)
    }
}

/// What a manifest says about features.
struct Listed {
    name: String,
    version: String,
    is_macro: bool,
    /// `[lib] name`, or else that of the package.
    library: String,
    features: Features,
    needs: Vec<Need>,
}

impl Listed {
    /// `is_final`: a download. Its manifest has nothing that comes from a workspace.
    fn read(folder: &Path, is_final: bool) -> Result<Self, Box<dyn std::error::Error>> {
        let path = folder.join("Cargo.toml");
        let text = std::fs::read_to_string(&path)?;
        let mut manifest = Manifest::from_slice(with_new_key(&text).as_bytes())?;
        if !is_final {
            manifest.complete_from_path(&path)?;
        }
        let package = manifest.package.as_ref().ok_or("there is no `[package]`")?;
        let mut needs = Vec::new();
        let mut add = |table: DepsSet, kind: Kind, is_here: bool| {
            for (key, spec) in dependencies_from_cargo_toml(table).0 {
                needs.push(Need {
                    key,
                    spec,
                    kind,
                    is_here,
                });
            }
        };
        add(manifest.dependencies, Kind::Normal, true);
        add(manifest.build_dependencies, Kind::Build, true);
        add(manifest.dev_dependencies, Kind::Dev, true);
        for (condition, target) in manifest.target {
            let is_here = ActiveCfg::has_table(&condition)?;
            add(target.dependencies, Kind::Normal, is_here);
            add(target.build_dependencies, Kind::Build, is_here);
            add(target.dev_dependencies, Kind::Dev, is_here);
        }
        let library = manifest
            .lib
            .as_ref()
            .and_then(|library| library.name.as_deref());
        Ok(Self {
            library: library.unwrap_or(package.name()).replace('-', "_"),
            name: package.name().to_string(),
            version: package.version.get()?.clone(),
            is_macro: manifest.lib.is_some_and(|library| library.proc_macro),
            features: features_from_cargo_toml(manifest.features),
            needs,
        })
    }

    /// An optional dependency is a feature too, unless some feature names it with `dep:`.
    fn is_feature(&self, key: &str) -> bool {
        let mut needs = self.needs.iter();
        let explicit = format!("dep:{key}");
        needs.any(|need| need.key == key && need.is_optional())
            && !self.features.values().flatten().any(|e| *e == explicit)
    }

    /// The features that these ones turn on, and the dependencies, each with what it is asked for. `counts`: whether
    /// this part of the build has a dependency at all.
    fn turn_on(&self, asked: &BTreeSet<String>, counts: impl Fn(&Need) -> bool) -> TurnedOn<'_> {
        let needs: Vec<_> = self.needs.iter().filter(|need| counts(need)).collect();
        let is_known = |name: &str| self.features.contains_key(name) || self.is_feature(name);
        let (mut seen, mut turned_on) = (BTreeSet::new(), HashSet::new());
        let mut passed_on: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        let mut queue: Vec<&str> = asked.iter().map(String::as_str).collect();
        while let Some(name) = queue.pop() {
            if !seen.insert(name) {
                continue;
            }
            let entries = self.features.get(name);
            if entries.is_none() && self.is_feature(name) {
                turned_on.insert(name);
            }
            for entry in entries.into_iter().flatten() {
                match (entry.strip_prefix("dep:"), entry.split_once('/')) {
                    (Some(key), _) => {
                        turned_on.insert(key);
                    }
                    (None, Some((key, feature))) => {
                        let strong = key.strip_suffix('?');
                        let key = strong.unwrap_or(key);
                        passed_on.entry(key).or_default().insert(feature);
                        // This turns on the feature with the name of the dependency too.
                        let mut same = needs.iter().filter(|need| need.key == key);
                        if strong.is_none() && same.any(|need| need.is_optional()) {
                            turned_on.insert(key);
                            if is_known(key) {
                                queue.push(key);
                            }
                        }
                    }
                    (None, None) => queue.push(entry),
                }
            }
        }
        let needs = needs
            .into_iter()
            .filter(|need| !need.is_optional() || turned_on.contains(need.key.as_str()));
        let asks = needs.map(|need| {
            let own = need.spec.features().unwrap_or_default().iter().cloned();
            let passed_on = passed_on.get(need.key.as_str()).into_iter().flatten();
            let mut features: BTreeSet<_> = own.chain(passed_on.map(|f| f.to_string())).collect();
            if need.spec.has_default_features() != Some(false) {
                features.insert("default".to_string());
            }
            (need, features)
        });
        let needs = asks.collect();
        seen.retain(|name| is_known(name));
        let features = seen.into_iter().map(str::to_string).collect();
        TurnedOn { features, needs }
    }
}

struct TurnedOn<'a> {
    features: BTreeSet<String>,
    needs: Vec<(&'a Need, BTreeSet<String>)>,
}

/// Cargo still takes `default_features`, the old name of a key.
fn with_new_key(text: &str) -> String {
    let mut rest = text;
    let mut new = String::with_capacity(text.len());
    while let Some((before, after)) = rest.split_once("default_features") {
        let is_part = |c: char| c == '_' || c == '-' || c.is_alphanumeric();
        let is_key = !before.ends_with(is_part) && !after.starts_with(is_part);
        new.push_str(before);
        new.push_str(match is_key {
            true => "default-features",
            false => "default_features",
        });
        rest = after;
    }
    new + rest
}

/// One package that asks another one for features.
struct Request {
    from: Place,
    to: PathBuf,
    kind: Kind,
    features: BTreeSet<String>,
    is_sure: bool,
}

struct Resolution<'a> {
    packages: &'a Packages,
    selection: Selection,
    manifests: HashMap<Arc<Path>, Result<Listed, UnreadFile>>,
    changeable: Vec<(PathBuf, Option<Mark>)>,
    enabled: HashMap<Place, Enabled>,
    needs: HashMap<Place, BTreeSet<(Arc<Path>, bool)>>,
    /// Packages in the lock file that are part of the build and not on disk.
    absent: Vec<(String, String)>,
    /// See [`Build::lacking`].
    lacking: BTreeSet<(String, bool)>,
    /// Something is needed that neither the disk nor the lock file tells about. Not set without a lock file: then
    /// all versions of downloads are guesses already, and Cargo has built nothing to compare with.
    is_blind: bool,
    has_all: bool,
}

impl Build {
    pub(super) fn new(packages: &Packages, selection: Selection) -> Self {
        let mut resolution = Resolution {
            packages,
            selection,
            manifests: HashMap::new(),
            changeable: Vec::new(),
            enabled: HashMap::new(),
            needs: HashMap::new(),
            absent: Vec::new(),
            lacking: BTreeSet::new(),
            is_blind: false,
            has_all: false,
        };
        resolution.run(false);
        if resolution.selection.has_parts {
            resolution.run(true);
        }
        resolution.doubt_what_absent_ones_need();
        resolution.finish()
    }

    pub(super) fn macro_folders(&self) -> impl Iterator<Item = &Path> {
        self.macros.iter().map(|folder| &**folder)
    }

    /// The features of a package in the parts of the build that run while others are compiled.
    pub(super) fn for_macros(&self, folder: &Path) -> impl Iterator<Item = &Enabled> {
        let parts = [part(false, true), part(true, true)].into_iter();
        let found = parts.filter_map(|part| self.find(folder, part));
        found.map(|(enabled, _)| enabled)
    }

    pub(super) fn is_macro(&self, folder: &Path) -> bool {
        self.macros.contains(folder)
    }

    /// The name of the library in the text of others. `None` if the package is not in the build.
    pub(super) fn library(&self, folder: &Path) -> Option<&str> {
        self.libraries.get(folder).map(String::as_str)
    }

    /// The features of a member in all parts of the build together: the code, its tests, and what runs while others
    /// are compiled. Not sure if it is in no part.
    fn of_member(&self, folder: &Path) -> Enabled {
        let folder: Arc<Path> = folder.into();
        let parts = PARTS.map(|part| self.enabled.get(&(folder.clone(), part)));
        let mut all = Enabled {
            is_sure: parts.iter().any(Option::is_some),
            ..Enabled::default()
        };
        for one in parts.into_iter().flatten() {
            all.names.extend(one.names.iter().cloned());
            all.is_sure &= one.is_sure;
        }
        all
    }

    /// The features with which a package is compiled, as far as they are known. A library that also runs while others are
    /// compiled can have other ones there, which are not in this. `None` if the package is not in the build.
    pub(super) fn compiled_with(&self, folder: &Path) -> Option<BuildFeatures> {
        // Of one whose manifest cannot be read, only what others ask for is known
        self.library(folder)?;
        let folder: Arc<Path> = folder.into();
        let runs_first = self.has_parts && self.is_macro(&folder);
        let names = |for_tests: bool| {
            let parts = [runs_first, !runs_first].map(|for_host| part(for_tests, for_host));
            let mut parts = parts.into_iter();
            let enabled = parts.find_map(|part| self.enabled.get(&(folder.clone(), part)));
            enabled.map(|enabled| enabled.names.clone())
        };
        let tests = names(self.has_parts);
        let normal = names(false).or_else(|| tests.clone())?;
        Some(BuildFeatures {
            tests: tests.unwrap_or_else(|| normal.clone()),
            normal,
        })
    }

    /// See [`CrateContext::features_in_build`].
    pub(super) fn features_of(&self, package: &CrateContext) -> BTreeMap<String, Option<bool>> {
        let enabled = self.of_member(&package.root_path.normalize());
        let in_table = package.features().keys().cloned();
        let all = all_features(package.features(), package.dependencies());
        let all = in_table.chain(all.cloned());
        let known = all.map(|name| {
            let is_on = enabled.names.contains(&name);
            (name, (is_on || enabled.is_sure).then_some(is_on))
        });
        let can_be_on = |(name, is_on): &(String, Option<bool>)| {
            *is_on != Some(false) || package.features().contains_key(name)
        };
        known.filter(can_be_on).collect()
    }

    /// The features of a package that is asked for by one in the part `from`, and its part. `None` if it is not
    /// in the build.
    pub(super) fn find(&self, folder: &Path, from: Part) -> Option<(&Enabled, Part)> {
        let folder: Arc<Path> = folder.into();
        let wanted = match self.has_parts {
            true => Part {
                for_host: from.for_host || self.is_macro(&folder),
                ..from
            },
            false => Part::default(),
        };
        // Code of a test can stand where no build has it.
        let with_tests = Part {
            for_tests: true,
            ..wanted
        };
        [wanted, with_tests].into_iter().find_map(|part| {
            let place = (folder.clone(), part);
            let same = *self.same.get(&place)?;
            Some((&self.enabled[&(place.0, same)], same))
        })
    }
}

/// A package with one set of features, and what the build makes with it.
#[derive(Debug, Clone, Copy)]
pub(super) struct BuiltWith<'a> {
    pub(super) folder: &'a Path,
    pub(super) enabled: &'a Enabled,
    /// Whether `cargo build` makes it.
    pub(super) is_in_program: bool,
    /// Whether `cargo test` does.
    pub(super) is_in_tests: bool,
    /// Whether it runs while others are compiled.
    pub(super) for_host: bool,
}

impl Build {
    /// Each package of the build, once for each set of features. Those of the standard library are not among them.
    pub(super) fn all(&self) -> Vec<BuiltWith<'_>> {
        let mut all: BTreeMap<(&Path, &BTreeSet<String>), BuiltWith<'_>> = BTreeMap::new();
        for ((folder, part), enabled) in &self.enabled {
            let found = all.entry((&**folder, &enabled.names));
            let one = found.or_insert(BuiltWith {
                folder,
                enabled,
                is_in_program: false,
                is_in_tests: false,
                for_host: false,
            });
            if !enabled.is_sure {
                one.enabled = enabled;
            }
            one.is_in_program |= !part.for_tests;
            // Without parts, the one that there is does all.
            one.is_in_tests |= part.for_tests || !self.has_parts;
            one.for_host |= part.for_host || !self.has_parts;
        }
        all.into_values().collect()
    }

    /// The package and all that it needs, in any part.
    pub(super) fn with_needs<'a>(&'a self, folder: &'a Path) -> HashSet<&'a Path> {
        let mut found = HashSet::from([folder]);
        let mut open = vec![folder];
        while let Some(folder) = open.pop() {
            for needed in self.needs.get(folder).into_iter().flatten() {
                if found.insert(&**needed) {
                    open.push(&**needed);
                }
            }
        }
        found
    }

    /// See the field. Each name once, with whether the program asks for it and not only a test.
    pub(super) fn lacking(&self) -> BTreeMap<&str, bool> {
        let mut all = BTreeMap::new();
        for (name, for_tests) in &self.lacking {
            *all.entry(&name[..]).or_default() |= !for_tests;
        }
        all
    }
}

impl Resolution<'_> {
    fn run(&mut self, for_tests: bool) {
        let mut open: Vec<Place> = Vec::new();
        let members: Vec<Arc<Path>> = self
            .selection
            .members
            .iter()
            .map(|m| (**m).into())
            .collect();
        self.read(members.iter().cloned());
        for member in &members {
            let is_macro = self.is_macro(member);
            for for_host in [false, true] {
                if !for_host || (is_macro && self.selection.has_parts) {
                    let place = (member.clone(), part(for_tests, for_host));
                    let names = BTreeSet::from(["default".to_string()]);
                    let is_sure = true;
                    self.enabled
                        .insert(place.clone(), Enabled { names, is_sure });
                    open.push(place);
                }
            }
        }
        while !open.is_empty() {
            let requests: Vec<Request> = open
                .drain(..)
                .flat_map(|place| self.requests(place))
                .collect();
            self.read(requests.iter().map(|request| (*request.to).into()));
            for request in requests {
                let Request { from, kind, .. } = request;
                let to: Arc<Path> = request.to.into();
                let runs_first = kind == Kind::Build || self.is_macro(&to);
                let for_host = self.selection.has_parts && (from.1.for_host || runs_first);
                let needs = self.needs.entry(from).or_default();
                needs.insert((to.clone(), for_host));
                let place = (to, part(for_tests, for_host));
                let before = self.enabled.get(&place);
                let mut after = before.cloned().unwrap_or(Enabled {
                    is_sure: true,
                    ..Enabled::default()
                });
                after.names.extend(request.features);
                after.is_sure &= request.is_sure;
                if before != Some(&after) {
                    self.enabled.insert(place.clone(), after);
                    if !open.contains(&place) {
                        open.push(place);
                    }
                }
            }
        }
    }

    fn is_macro(&self, folder: &Arc<Path>) -> bool {
        matches!(self.manifests.get(folder), Some(Ok(listed)) if listed.is_macro)
    }

    fn read(&mut self, folders: impl Iterator<Item = Arc<Path>>) {
        let new: HashSet<_> = folders
            .filter(|folder| !self.manifests.contains_key(folder))
            .collect();
        let new: Vec<_> = new.into_iter().collect();
        let packages = self.packages;
        let read = |folder: &Arc<Path>| {
            let folder = folder.clone();
            let is_final = packages.is_final(&folder);
            // Before it is read, so that a later change is seen.
            let mark = (!is_final).then(|| {
                let path = folder.join("Cargo.toml");
                let mark = Mark::of(&path);
                (path, mark)
            });
            let listed = Listed::read(&folder, is_final).map_err(|error| UnreadFile {
                path: folder.join("Cargo.toml"),
                error: error.to_string(),
                lost: Lost::Packages,
            });
            (folder, mark, listed)
        };
        // Not with `rayon`: others wait for the lock around this, and a thread of `rayon` that waits here could take
        // up one of them, and then waits for itself.
        let count = std::thread::available_parallelism().map_or(1, |count| count.get());
        let size = new.len().div_ceil(count).max(4);
        let read: Vec<_> = std::thread::scope(|scope| {
            let read = |part: &[Arc<Path>]| part.iter().map(read).collect::<Vec<_>>();
            let parts = new.chunks(size).map(|part| scope.spawn(move || read(part)));
            let threads: Vec<_> = parts.collect();
            let parts = threads.into_iter().map(|thread| thread.join());
            parts.flat_map(|part| part.expect("no panic")).collect()
        });
        for (folder, mark, listed) in read {
            self.changeable.extend(mark);
            self.is_blind |= listed.is_err() && self.packages.has_lock();
            self.manifests.insert(folder, listed);
        }
    }

    /// Whether a dependency of this package counts.
    fn counts(&self, (folder, part): &Place) -> impl Fn(&Need) -> bool + use<> {
        let has_parts = self.selection.has_parts;
        let is_member = self
            .selection
            .members
            .iter()
            .any(|member| **member == **folder);
        let has_tests = is_member && (part.for_tests || !has_parts);
        move |need| (need.is_here || !has_parts) && (need.kind != Kind::Dev || has_tests)
    }

    /// What this package asks others for.
    fn requests(&mut self, place: Place) -> Vec<Request> {
        let Some(Ok(listed)) = self.manifests.get(&place.0) else {
            return Vec::new();
        };
        let counts = self.counts(&place);
        let enabled = &self.enabled[&place];
        let dependent = Dependent {
            name: &listed.name,
            version: &listed.version,
            folder: &place.0,
        };
        let asks = listed.turn_on(&enabled.names, counts).needs.into_iter();
        let requests = asks.filter_map(|(need, features)| {
            let name = need.spec.package().unwrap_or(&need.key);
            let source = self.packages.source_of(name, &need.spec, &dependent);
            let is_several = |source: &Source| source.guess == Some(Guess::Several);
            if source.as_ref().is_none_or(is_several) {
                self.lacking.insert((name.to_string(), place.1.for_tests));
                let locked = self.packages.locked(name, &need.spec, &dependent);
                self.is_blind |= locked.is_empty() && self.packages.has_lock();
                self.absent.extend(locked);
            }
            let source = source?;
            Some(Request {
                from: place.clone(),
                is_sure: enabled.is_sure && !source.is_guess(),
                to: source.folder,
                kind: need.kind,
                features,
            })
        });
        requests.collect()
    }

    /// The lock file says what a package that is not on disk needs, but not with which features.
    fn doubt_what_absent_ones_need(&mut self) {
        self.has_all = self.packages.has_lock() && self.absent.is_empty() && !self.is_blind;
        let doubtful = self.packages.reached(std::mem::take(&mut self.absent));
        for ((folder, _), enabled) in &mut self.enabled {
            enabled.is_sure &= !self.is_blind;
            if let Some(Ok(listed)) = self.manifests.get(folder) {
                let id = (listed.name.clone(), listed.version.clone());
                enabled.is_sure &= !doubtful.contains(&id);
            }
        }
    }

    fn finish(mut self) -> Build {
        let mut all = std::mem::take(&mut self.enabled);
        for (place, enabled) in &mut all {
            if let Some(Ok(listed)) = self.manifests.get(&place.0) {
                enabled.names = listed.turn_on(&enabled.names, self.counts(place)).features;
            }
        }
        self.enabled = all;
        let mut same: HashMap<Place, Part> = HashMap::new();
        for (folder, own) in self.enabled.keys() {
            let place = |part: Part| (folder.clone(), part);
            let enabled = &self.enabled[&place(*own)];
            let mut parts = PARTS.into_iter();
            let first = parts.find(|part| self.enabled.get(&place(*part)) == Some(enabled));
            same.insert(place(*own), first.unwrap_or(*own));
        }
        // Two parts of a package are only the same if all that it needs is.
        loop {
            let needs = |place: &Place| {
                let needs = self.needs.get(place).into_iter().flatten();
                let needs = needs.map(|(folder, for_host)| {
                    let part = part(place.1.for_tests, *for_host);
                    (folder, same.get(&(folder.clone(), part)))
                });
                needs.collect::<Vec<_>>()
            };
            let changed: Vec<Place> = same
                .iter()
                .filter(|(place, first)| {
                    place.1 != **first && needs(place) != needs(&(place.0.clone(), **first))
                })
                .map(|(place, _)| place.clone())
                .collect();
            if changed.is_empty() {
                break;
            }
            for place in changed {
                let own = place.1;
                same.insert(place, own);
            }
        }
        let listed = self.manifests.iter();
        let listed = listed.filter_map(|(folder, listed)| Some((folder, listed.as_ref().ok()?)));
        let libraries = listed.map(|(folder, listed)| (folder.clone(), listed.library.clone()));
        let macros = self.manifests.iter();
        let macros = macros.filter(|(_, listed)| listed.as_ref().is_ok_and(|one| one.is_macro));
        let unread = self.manifests.values();
        let mut unread: Vec<_> = unread
            .filter_map(|one| one.as_ref().err().cloned())
            .collect();
        unread.sort_unstable();
        let outside = self.enabled.iter();
        let outside = outside.filter(|((folder, _), _)| !self.selection.has(folder));
        let mut outside: Vec<_> = outside.map(|one| format!("{one:?}")).collect();
        outside.sort_unstable();
        let mut needs: HashMap<_, BTreeSet<_>> = HashMap::new();
        for ((folder, _), all) in self.needs {
            let all = all.into_iter().map(|(needed, _)| needed);
            needs.entry(folder).or_default().extend(all);
        }
        Build {
            needs,
            outside: outside.join("\n"),
            has_all: self.has_all,
            lacking: self.lacking,
            unread,
            macros: macros.map(|(folder, _)| folder.clone()).collect(),
            libraries: libraries.collect(),
            has_parts: self.selection.has_parts,
            manifests: self.changeable,
            selection: self.selection,
            enabled: self.enabled,
            same,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use serde_json::Value;

    use super::*;
    use crate::parser::expand::packages::Root;

    type Features = BTreeMap<(PathBuf, bool), BTreeSet<String>>;

    /// What Cargo says that it would build. It compiles nothing for this.
    fn features_of_cargo(root: &Path, for_tests: bool) -> Features {
        let platform = "x86_64-unknown-linux-gnu";
        let mut cargo = Command::new(env!("CARGO"));
        cargo.args([if for_tests { "test" } else { "build" }, "--workspace"]);
        cargo.args(["--offline", "--target", platform]);
        cargo.args(["--unit-graph", "-Zunstable-options"]);
        cargo.env("RUSTC_BOOTSTRAP", "1").current_dir(root);
        let output = cargo.output().expect("cargo runs");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{error}");
        let graph: Value = serde_json::from_slice(&output.stdout).expect("JSON");
        let mut found = Features::new();
        for unit in graph["units"].as_array().expect("units") {
            let kinds = unit["target"]["kind"].as_array().expect("kinds");
            let source = unit["target"]["src_path"].as_str().expect("a path");
            let is_library = kinds.iter().all(|kind| {
                let kind = kind.as_str().expect("a kind");
                kind.ends_with("lib") || kind == "proc-macro"
            });
            if !is_library {
                continue;
            }
            let mut folders = Path::new(source).ancestors();
            let folder = folders.find(|folder| folder.join("Cargo.toml").is_file());
            let features = unit["features"].as_array().expect("features").iter();
            let features = features.map(|name| name.as_str().expect("a name").to_string());
            let folder = folder.expect("a package").to_path_buf();
            let names = found.entry((folder, unit["platform"].is_null()));
            names.or_default().extend(features);
        }
        found
    }

    fn packages(root: &Path) -> Packages {
        let home = Path::new(env!("CARGO"))
            .ancestors()
            .find(|f| f.ends_with(".cargo"));
        let home = std::env::var_os("CARGO_HOME")
            .map(PathBuf::from)
            .or(home.map(Path::to_path_buf));
        let home = home.or_else(|| Some(Path::new(&std::env::var_os("HOME")?).join(".cargo")));
        Packages::new(Root::with_lock(root), home)
    }

    fn features_here(root: &Path, for_tests: bool) -> Features {
        let packages = packages(root);
        let build = Build::new(&packages, Selection::of(root));
        let mut found = Features::new();
        for ((folder, part), enabled) in &build.enabled {
            assert!(enabled.is_sure, "{}", folder.display());
            if part.for_tests != (for_tests && build.has_parts) {
                continue;
            }
            found.insert((folder.to_path_buf(), part.for_host), enabled.names.clone());
            if !build.has_parts {
                found.insert((folder.to_path_buf(), true), enabled.names.clone());
            }
        }
        found
    }

    fn check(root: &Path) {
        let mut checked = 0;
        for for_tests in [false, true] {
            let cargo = features_of_cargo(root, for_tests);
            let here = features_here(root, for_tests);
            for (place, features) in &cargo {
                assert_eq!(here.get(place), Some(features), "{place:?} {for_tests}");
            }
            // With these the members are read
            let packages = packages(root);
            for member in &packages.build().selection.members {
                let is_macro = packages.build().is_macro(member);
                let place = (member.clone(), is_macro);
                let Some(features) = cargo.get(&place) else {
                    continue;
                };
                let known = packages.compiled_with(member).expect("a member");
                let known = if for_tests { known.tests } else { known.normal };
                assert_eq!(known, *features, "{place:?} {for_tests}");
                checked += 1;
            }
        }
        assert_ne!(checked, 0);
    }

    /// `tools` is asked for something else by each kind of table, and by a procedural macro.
    #[test]
    fn a_small_workspace_has_the_features_of_cargo() {
        let tools = "[features]\ndefault = [\"base\"]\nbase = []\nnormal = [\"more\"]\nmore = []\nbuild = []\n\
                     dev = []\nother = []\nhost = []\nweak = []\npassed = []\nold = []\n";
        let app = "[dependencies]\ntools = { path = \"../tools\", features = [\"normal\"], default-features = false }\n\
            middle = { path = \"../middle\", features = [\"up\"] }\n\
            faint = { path = \"../faint\", features = [\"plain\"] }\nmake = { path = \"../make\" }\n\
            [build-dependencies]\ntools = { path = \"../tools\", features = [\"build\"], default-features = false }\n\
            [dev-dependencies]\ntools = { path = \"../tools\", features = [\"dev\"] }\n\
            [target.'cfg(windows)'.dependencies]\ntools = { path = \"../tools\", features = [\"other\"] }\n";
        let extra = "[target.'cfg(unix)'.dependencies]\nsame = { path = \"../tools\", package = \"tools\", \
            default_features = false, features = [\"old\"] }\n";
        let middle = "[features]\nup = [\"tools/passed\"]\n[dependencies]\n\
            tools = { path = \"../tools\", optional = true, default-features = false }\n";
        let faint = "[features]\nplain = [\"tools?/weak\"]\n[dependencies]\n\
            tools = { path = \"../tools\", optional = true }\n";
        let make = "[lib]\nproc-macro = true\n[dependencies]\n\
            tools = { path = \"../tools\", features = [\"host\"], default-features = false }\n";
        for resolver in ["1", "2", "3"] {
            let dir = tempfile::tempdir().expect("a folder");
            let root = dir.path().canonicalize().expect("a folder");
            let members = [
                ("app", app),
                ("tools", tools),
                ("middle", middle),
                ("make", make),
                ("extra", extra),
                ("faint", faint),
            ];
            for (name, rest) in members {
                let folder = root.join(name);
                std::fs::create_dir_all(folder.join("src")).expect("a folder");
                let package = format!(
                    "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"
                );
                std::fs::write(folder.join("Cargo.toml"), package + rest).expect("a file");
                std::fs::write(folder.join("src/lib.rs"), "").expect("a file");
                std::fs::write(folder.join("build.rs"), "fn main() {}").expect("a file");
            }
            let workspace =
                format!("[workspace]\nmembers = [\"app\", \"extra\"]\nresolver = \"{resolver}\"\n");
            std::fs::write(root.join("Cargo.toml"), workspace).expect("a file");
            check(&root);
        }
    }

    /// With the manifests read by `rayon`, a thread that waited for them took up the next question, and that one
    /// waited for the first.
    #[test]
    fn questions_that_come_while_the_build_is_read_are_answered() {
        use std::sync::mpsc::channel;
        use std::time::Duration;

        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let root = root.canonicalize().expect("a folder");
        let pool = rayon::ThreadPoolBuilder::new().num_threads(4).build();
        let pool = pool.expect("threads");
        for _ in 0..8 {
            let packages = Arc::new(packages(&root));
            let (answered, answers) = channel();
            for _ in 0..8 {
                let (packages, answered) = (packages.clone(), answered.clone());
                pool.spawn(move || {
                    answered
                        .send(!packages.build().selection.members.is_empty())
                        .expect("sent")
                });
                std::thread::sleep(Duration::from_millis(3));
            }
            for _ in 0..8 {
                let answer = answers.recv_timeout(Duration::from_secs(20));
                assert_eq!(answer, Ok(true));
            }
        }
    }

    #[test]
    fn the_workspace_of_ploke_has_the_features_of_cargo() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        check(&root.canonicalize().expect("a folder"));
    }
}
