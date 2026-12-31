//! The records of the packages that some code depends on.
//!
//! As in rustc, a package is read once all packages below it are, and what it offers is looked up in their records, never in
//! their source again. Only the libraries count, with the features and the system of the build.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Weak},
};

use super::{
    super::{
        lower::internal,
        ty::{PackageId, StdId},
    },
    Index, Known, Reach, Record, StdRecord,
    kept::{Kept, Key, ReadOutside},
    make::record_of_package,
    shared::Shared,
    stored::Ours,
    tree::{Module, NamedItem, Tree},
};
use crate::{
    discovery::CrateContext,
    error::SynParserError,
    parser::{
        KnownPackages, ParsedCodeGraph, Unrecorded,
        expand::{Below, Number, Packages},
        visitor::read_package,
    },
    resolve::module_tree::PathNormalize,
};

/// The records of the packages below the code of one workspace. Each is made when something first needs it, and stays.
pub struct PackageRecords {
    packages: Arc<Packages>,
    std: Known,
    made: Vec<Made>,
    numbers: HashMap<Number, Result<PackageId, Unrecorded>>,
    missing: BTreeSet<NoRecord>,
    /// By the packages that are in them, as long as somebody has them.
    shared: HashMap<BTreeSet<PackageId>, Weak<Shared>>,
    files: Option<Files>,
}

/// Where the records of downloads are kept.
struct Files {
    folder: PathBuf,
    /// Which standard library the packages are read with.
    std: Key,
    by_key: HashMap<Key, PackageId>,
}

/// A package without a record.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct NoRecord {
    /// The package that can name it, and how it calls it.
    pub from: String,
    pub name: String,
    pub why: Unrecorded,
}

struct Made {
    /// See [`Kept`].
    key: Option<Key>,
    name: String,
    /// See [`Packages::unique_name`], and whether code can use it because of other versions.
    unique: (Option<String>, bool),
    folder: PathBuf,
    record: Arc<Record>,
    /// Only of a package that is no download. The code itself can be this one.
    nodes: Ours,
    reach: Arc<Reach>,
    /// Whether one of these has no record, or one with a macro call that is not expanded.
    has_gaps: bool,
}

/// As in [`Known`].
type Names = BTreeMap<String, Option<PackageId>>;

impl PackageRecords {
    /// For the workspace that `context` is in, with the standard library that it was read with. Without a record of that,
    /// the part of it is used which ploke always knows.
    pub fn new(known: &KnownPackages, context: &CrateContext) -> Self {
        let std = context.used.std.as_ref();
        Self {
            packages: known.scan().packages_of(context),
            std: std.map_or_else(|| super::known().clone(), |std| std.record.0.clone()),
            made: Vec::new(),
            numbers: HashMap::new(),
            missing: BTreeSet::new(),
            shared: HashMap::new(),
            files: None,
        }
    }

    /// Takes the records of downloads from this folder, and puts those that it makes there. Not without a record of the
    /// standard library: what ploke always knows of it says nothing of its release.
    pub fn with_files(mut self, folder: PathBuf, context: &CrateContext) -> Self {
        self.files = context.used.std.as_ref().map(|std| {
            let std = Key::of(&[&std.version.label()]);
            Files {
                folder,
                by_key: HashMap::from([(std.clone(), PackageId::STD)]),
                std,
            }
        });
        self
    }

    /// Makes the records of all that the package of `context` can use. It is not read itself.
    pub(super) fn make_below(&mut self, context: &CrateContext) -> Result<(), SynParserError> {
        self.names_in(context, None).map(drop)
    }

    /// Adds to `graph` what is known of all that its package can use, with its tests. From then on each question about it
    /// takes that into account.
    pub fn add_to(&mut self, graph: &mut ParsedCodeGraph) -> Result<(), SynParserError> {
        let none = || internal("a package without a manifest");
        let context = graph.crate_context.as_ref().ok_or_else(none)?;
        let (names, has_gaps) = self.names_in(context, None)?;
        let mut known = self.known(names, has_gaps);
        known.beside = self.beside(&known, graph, &context.root_path).map(Arc::new);
        let context = graph.crate_context.as_mut().ok_or_else(none)?;
        context.used.packages = Some(Arc::new(StdRecord(known)));
        Ok(())
    }

    /// See [`Known::beside`]. `root`: the folder of the package in `graph`.
    fn beside(&self, known: &Known, graph: &ParsedCodeGraph, root: &Path) -> Option<Known> {
        let root = root.normalize();
        let reached = known.reach.keys().copied();
        let itself = reached.filter(|package| self.of(*package).folder == root);
        let itself: BTreeSet<_> = itself.collect();
        if itself.is_empty() {
            return None;
        }
        // The IDs come from the place and the name of an item. So the graph has the same, whoever reads the package.
        let own = Ours::of(graph, PackageId::STD);
        let own: HashSet<_> = own.items.into_values().collect();
        let mut ours = Ours::default();
        let mut open = Vec::new();
        for package in &itself {
            let nodes = &self.of(*package).nodes;
            let is_own =
                |item: NamedItem| nodes.items.get(&item).is_some_and(|id| own.contains(id));
            let items = nodes.items.iter().filter(|(_, id)| own.contains(id));
            ours.items.extend(items.map(|(item, id)| (*item, *id)));
            let types = nodes
                .types
                .iter()
                .filter(|(at, _)| is_own(NamedItem::Type(**at)));
            ours.types.extend(types.map(|(at, id)| (*at, *id)));
            let traits = nodes
                .traits
                .iter()
                .filter(|(at, _)| is_own(NamedItem::Trait(**at)));
            ours.traits.extend(traits.map(|(at, id)| (*at, *id)));
            if nodes.items.values().any(|id| !own.contains(id)) {
                open.push(*package);
            }
        }

        let ours = Arc::new(ours);
        let mut beside = known.clone();
        beside.itself = open;
        let mut records = known.shared.records.clone();
        for (package, reach) in &known.reach {
            let place = &mut records[package.0 as usize];
            let record = place.as_ref().expect("what is reached has a record");
            if !reach.packages.is_disjoint(&itself) {
                let own = record.with_ours(&ours);
                let mut own = own.expect("the record of a package is made from bytes");
                if itself.contains(package) {
                    // The graph has these impls.
                    own.index = Index::default();
                }
                *place = Some(Arc::new(own));
            }
        }
        for package in known.reach.keys() {
            let record = records[package.0 as usize].as_ref();
            let record = record.expect("what is reached has a record");
            for (of_trait, at) in &record.index.traits {
                if let Some(own) = ours.traits.get(of_trait) {
                    let all = beside.by_own_trait.entry(*own).or_default();
                    all.extend(&record.index.impls[*at]);
                }
            }
        }
        beside.shared = Arc::new(Shared::new(records));
        beside.ours = Some(ours);
        Some(beside)
    }

    /// The packages that are named somewhere and have no record.
    pub fn missing(&self) -> impl Iterator<Item = &NoRecord> {
        self.missing.iter()
    }

    /// Of each record: the name, how often its signatures name something of another package that is known, and what of these
    /// is not, with how often.
    pub fn counts(&self) -> impl Iterator<Item = (&str, usize, &BTreeMap<String, usize>)> {
        let made = self.made.iter();
        made.map(|made| (&made.name[..], made.record.found, &made.record.open))
    }

    /// The packages that this one can name, and whether one of them is not known.
    fn names_in(
        &mut self,
        context: &CrateContext,
        number: Option<Number>,
    ) -> Result<(Names, bool), SynParserError> {
        let mut names = Names::new();
        let mut has_gaps = false;
        for (name, found) in self.packages.below(context, number) {
            let found = match found {
                Ok(number) => self.record_of(number)?,
                Err(why) => Err(why),
            };
            names.insert(name.clone(), found.clone().ok());
            if let Err(why) = found {
                has_gaps |= why != Unrecorded::NotInBuild;
                let from = context.name.clone();
                self.missing.insert(NoRecord { from, name, why });
            }
        }
        Ok((names, has_gaps))
    }

    fn record_of(
        &mut self,
        number: Number,
    ) -> Result<Result<PackageId, Unrecorded>, SynParserError> {
        if let Some(known) = self.numbers.get(&number) {
            return Ok(known.clone());
        }
        let refused = |error: SynParserError| Unrecorded::Refused(error.to_string());
        let ((names, has_gaps), context) = match self.packages.as_below(number) {
            None => {
                let none = Err(Unrecorded::Refused("it has no library".to_string()));
                self.numbers.insert(number, none.clone());
                return Ok(none);
            }
            Some(Below::Macros) => ((Names::new(), false), None),
            Some(Below::Library(context)) => {
                (self.names_in(&context, Some(number))?, Some(context))
            }
        };
        let key = self.key(number, context.as_ref());
        let below = names.values().flatten();
        let below = below.map(|below| &*self.of(*below).reach);
        let is_open = has_gaps || below.clone().any(|below| below.is_open);
        let below = below.flat_map(|below| below.packages.iter().copied());
        let mut packages: BTreeSet<_> = below.collect();
        let known = self.known(names, has_gaps);
        let has_gaps = known.has_gaps;
        let place = u16::try_from(self.made.len() + 1);
        let package = PackageId(place.map_err(|_| too_many())?);
        let mut nodes = Ours::default();
        let mut loaded = BTreeSet::from([package]);
        let kept = match &context {
            Some(_) => self.load(package, key.as_ref())?,
            None => None,
        };
        let record = match (context, kept) {
            (None, _) => Ok(only_macros(package)),
            (Some(_), Some((record, all))) => {
                loaded = all;
                Ok(record)
            }
            (Some(context), None) => match read_package(&context, &self.packages) {
                Err(error) => Err(refused(error)),
                Ok(output) => {
                    let graph = output.merged_graph.as_ref();
                    let graph = graph.expect("a package that is read has a graph");
                    let source = (graph, &output.module_trees[..]);
                    let (record, below) = record_of_package(source, &known, package)?;
                    loaded.extend(below);
                    if !self.packages.is_download(number) {
                        nodes = Ours::of(graph, package);
                    }
                    let (bytes, packages) = record.to_bytes(package)?;
                    let read = ReadOutside::of(graph, &context.root_path);
                    if let (Some(key), Some(read)) = (&key, read) {
                        let kept = Kept {
                            packages: Vec::new(),
                            loaded: Vec::new(),
                            read,
                            bytes,
                        };
                        let bytes = self.store((package, key), (&packages, &loaded), kept)?;
                        Ok(Record::from_bytes(bytes, packages))
                    } else {
                        Ok(Record::from_bytes(bytes, packages))
                    }
                }
            },
        };
        let made = record.map(|record| {
            packages.insert(package);
            let has_gaps = has_gaps || record.has_unread();
            if let (Some(files), Some(key)) = (&mut self.files, &key) {
                files.by_key.insert(key.clone(), package);
            }
            self.made.push(Made {
                key,
                has_gaps,
                name: self.packages.label(number),
                unique: (
                    self.packages.unique_name(number),
                    self.packages.has_other_versions(number),
                ),
                folder: self.packages.folder(number),
                record: Arc::new(record),
                nodes,
                reach: Arc::new(Reach {
                    packages,
                    loaded,
                    is_open,
                }),
            });
            package
        });
        self.numbers.insert(number, made.clone());
        Ok(made)
    }

    /// `context`: that of a library. `None` without a folder for the files, and for what no file can have.
    fn key(&self, number: Number, context: Option<&CrateContext>) -> Option<Key> {
        let files = self.files.as_ref()?;
        let own = self.packages.key_text(number)?;
        let mut parts = vec![files.std.text().to_string(), own];
        let below = context.map(|context| self.packages.below(context, Some(number)));
        for (name, found) in below.into_iter().flatten() {
            parts.push(name);
            let found = found.and_then(|number| self.numbers[&number].clone());
            parts.push(match found {
                Ok(package) => self.of(package).key.as_ref()?.text().to_string(),
                Err(why) => format!("{why:?}"),
            });
        }
        let parts: Vec<_> = parts.iter().map(|part| &part[..]).collect();
        Some(Key::of(&parts))
    }

    /// The record in the file of `key`, and what rustc loads with it.
    fn load(
        &self,
        package: PackageId,
        key: Option<&Key>,
    ) -> Result<Option<(Record, BTreeSet<PackageId>)>, SynParserError> {
        let (Some(files), Some(key)) = (&self.files, key) else {
            return Ok(None);
        };
        let Some(kept) = Kept::load(&files.folder, key)? else {
            return Ok(None);
        };
        let of_key = |of: &Key| match of == key {
            true => Some(package),
            false => files.by_key.get(of).copied(),
        };
        let packages = kept.packages.iter().map(of_key).collect::<Option<_>>();
        let loaded = kept.loaded.iter().map(of_key).collect::<Option<_>>();
        // The key has those of all packages below in it.
        let known = packages.zip(loaded);
        let (packages, loaded) = known.ok_or_else(|| internal("a record names another package"))?;
        Ok(Some((Record::from_bytes(kept.bytes, packages), loaded)))
    }

    /// Writes `kept` with the keys of these packages, and gives its bytes back.
    fn store(
        &self,
        (package, key): (PackageId, &Key),
        (packages, loaded): (&[PackageId], &BTreeSet<PackageId>),
        kept: Kept,
    ) -> Result<Vec<u8>, SynParserError> {
        let Some(files) = &self.files else {
            return Ok(kept.bytes);
        };
        let key_of = |of: &PackageId| match *of {
            of if of == package => Some(key.clone()),
            PackageId::STD => Some(files.std.clone()),
            of => self.of(of).key.clone(),
        };
        let packages = packages.iter().map(key_of).collect::<Option<_>>();
        let loaded = loaded.iter().map(key_of).collect::<Option<_>>();
        let known = packages.zip(loaded);
        let (packages, loaded) = known.ok_or_else(|| internal("a package below has no key"))?;
        let kept = Kept {
            packages,
            loaded,
            ..kept
        };
        kept.store(&files.folder, key)?;
        Ok(kept.bytes)
    }

    fn of(&self, package: PackageId) -> &Made {
        &self.made[package.0 as usize - 1]
    }

    /// What code can know that calls packages by `names`.
    fn known(&mut self, mut names: Names, has_gaps: bool) -> Known {
        let mut known = self.std.clone();
        let mut direct = names.values().flatten();
        known.has_gaps = has_gaps || direct.clone().any(|package| self.of(*package).has_gaps);
        let direct = direct.by_ref();
        let reached = direct.flat_map(|package| &self.of(*package).reach.packages);
        let reached: BTreeSet<_> = reached.copied().collect();
        let mut below = Names::new();
        for package in &reached {
            let package = *package;
            let Made {
                record,
                reach,
                unique,
                ..
            } = self.of(package);
            known.reach.insert(package, reach.clone());
            // `$crate` in a macro of a package below that has no name here, or not that of its library.
            let mut add = |name: &String| {
                let one = below.entry(name.clone()).or_insert(Some(package));
                *one = one.filter(|one| *one == package);
            };
            let library = record.tree.roots.keys().next();
            let named = library.and_then(|library| names.get(library));
            if let Some(library) = library
                && named.is_none()
            {
                add(library);
            }
            if let (Some(name), has_others) = unique
                && (*has_others || named.is_some_and(|named| *named != Some(package)))
            {
                add(name);
            }
        }
        names.extend(below);
        known.names = names;
        known.shared = self.shared(reached);
        known
    }

    /// The records of these packages, the same for all who have the same.
    fn shared(&mut self, packages: BTreeSet<PackageId>) -> Arc<Shared> {
        let known = self.shared.get(&packages);
        if let Some(known) = known.and_then(Weak::upgrade) {
            return known;
        }
        let last = packages.last().map_or(0, |last| last.0 as usize);
        let mut records = self.std.shared.records.clone();
        records.resize(last + 1, None);
        for package in &packages {
            records[package.0 as usize] = Some(self.of(*package).record.clone());
        }
        let shared = Arc::new(Shared::new(records));
        self.shared.insert(packages, Arc::downgrade(&shared));
        shared
    }
}

fn too_many() -> SynParserError {
    SynParserError::InternalState("more packages than a number has room for".to_string())
}

/// The record of a library of procedural macros. Nothing else in it can be named.
fn only_macros(package: PackageId) -> Record {
    let root = Module {
        more_macros: true,
        ..Module::default()
    };
    Record {
        is_whole: true,
        tree: Tree {
            roots: BTreeMap::from([(String::new(), StdId::new(package, 0))]),
            modules: vec![root].into(),
        },
        ..Record::default()
    }
}
