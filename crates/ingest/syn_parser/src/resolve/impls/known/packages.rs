//! The records of the packages that some code depends on.
//!
//! As in rustc, a package is read once all packages below it are, and what it offers is looked up in their records, never in
//! their source again. Only the libraries count, with the features and the system of the build.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Weak,
        atomic::{AtomicUsize, Ordering},
    },
};

use ploke_core::file_hash::InputsHash;

use super::{
    super::{
        lower::internal,
        ty::{PackageId, StdId},
    },
    Index, Known, Reach, Record, StdRecord,
    both_builds::Form,
    kept::{AlsoRead, Kept, Key},
    make::record_of_package,
    shared::Shared,
    stored::Ours,
    tree::{Module, NamedItem, Tree},
};
use crate::{
    discovery::CrateContext,
    error::SynParserError,
    parser::{
        KnownPackages, ParsedCodeGraph, ScriptProblem, Unrecorded,
        expand::{Below as Kind, Number, Packages, Scan},
        std_source::{StdVersion, UsedStd},
        visitor::{cfg_attr::asks_script, read_package},
    },
    resolve::module_tree::PathNormalize,
};

/// The records of the packages below the code of one workspace. Each is made when something first needs it, and stays.
pub struct PackageRecords {
    packages: Arc<Packages>,
    std: Known,
    made: Vec<Made>,
    numbers: HashMap<Number, Result<PackageId, Unrecorded>>,
    /// The folders of the members that are read as code together. They get no record.
    code: BTreeSet<PathBuf>,
    /// What lies below each of them.
    below_code: HashMap<Number, Below>,
    missing: BTreeSet<NoRecord>,
    /// By the packages that are in them, as long as somebody has them.
    shared: HashMap<BTreeSet<PackageId>, Weak<Shared>>,
    files: Option<Files>,
    only_files: bool,
    /// See [`Known::origin`].
    origin: usize,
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

/// The packages that code can use.
#[derive(Clone, Default)]
struct Below {
    names: Names,
    /// See [`Known::has_gaps`].
    has_gaps: bool,
    /// The members of [`PackageRecords::code`] among them, and what lies below these.
    members: Vec<String>,
    through: BTreeSet<PackageId>,
}

impl PackageRecords {
    /// For the workspace that `context` is in, with the standard library that it was read with. Without a record of that,
    /// the part of it is used which ploke always knows.
    pub fn new(known: &KnownPackages, context: &CrateContext) -> Self {
        Self::of_scan(&known.scan(), context, context.used.std.as_ref())
    }

    fn of_scan(scan: &Scan<'_>, context: &CrateContext, std: Option<&UsedStd>) -> Self {
        static ORIGINS: AtomicUsize = AtomicUsize::new(1);
        Self {
            packages: scan.packages_of(context),
            std: std.map_or_else(|| super::known().clone(), |std| std.record.0.clone()),
            made: Vec::new(),
            numbers: HashMap::new(),
            code: BTreeSet::new(),
            below_code: HashMap::new(),
            missing: BTreeSet::new(),
            shared: HashMap::new(),
            files: None,
            only_files: false,
            origin: ORIGINS.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// See [`KnownPackages::script_problems`].
    pub fn script_problems(&self) -> Vec<ScriptProblem> {
        self.packages.script_problems()
    }

    /// Reads no package. One whose record is in no file is an [`Unrecorded::NotMade`].
    pub fn only_files(self) -> Self {
        Self {
            only_files: true,
            ..self
        }
    }

    /// Takes the records of downloads from this folder, and puts those that it makes there. Not without a record of the
    /// standard library: what ploke always knows of it says nothing of its release.
    pub fn with_files(self, folder: PathBuf, context: &CrateContext) -> Self {
        match &context.used.std {
            Some(std) => self.with_files_for(folder, std),
            None => self,
        }
    }

    fn with_files_for(mut self, folder: PathBuf, std: &UsedStd) -> Self {
        let std = Key::of(&[&std.version.label()]);
        self.files = Some(Files {
            folder,
            by_key: HashMap::from([(std.clone(), PackageId::STD)]),
            std,
        });
        self
    }

    /// What decides what code of `context` knows of outside packages: by each name that it has for one, the key of the record
    /// or why there is none.
    fn keys_of(&mut self, context: &CrateContext) -> Result<String, SynParserError> {
        let mut text = String::new();
        for in_tests in [false, true] {
            self.below(context, None, in_tests)?;
            let mut open = vec![(context.clone(), None)];
            let mut members = BTreeSet::new();
            while let Some((context, number)) = open.pop() {
                let in_tests = in_tests && number.is_none();
                for (name, found) in self.packages.below(&context, number, in_tests) {
                    let found = match found {
                        Ok(number) if self.is_code(number) => {
                            if members.insert(number)
                                && let Some(Kind::Library(context)) = self.packages.as_below(number)
                            {
                                open.push((context, Some(number)));
                            }
                            "code".to_string()
                        }
                        Ok(number) => match &self.numbers[&number] {
                            Ok(package) => {
                                let key = self.of(*package).key.as_ref();
                                key.map_or("no key", Key::text).to_string()
                            }
                            Err(why) => format!("{why:?}"),
                        },
                        Err(why) => format!("{why:?}"),
                    };
                    text += &format!("{name} {found}\n");
                }
                text.push('\n');
            }
        }
        Ok(text)
    }

    fn is_code(&self, number: Number) -> bool {
        self.code
            .contains(&self.packages.folder(number).normalize())
    }

    /// Makes the records of all that the package of `context` can use. It is not read itself.
    pub(super) fn make_below(&mut self, context: &CrateContext) -> Result<(), SynParserError> {
        self.below(context, None, true).map(drop)
    }

    /// [`Self::add_to`] for members of the workspace that are read as code together. What one has of another is taken from
    /// that code.
    pub fn add_to_members(
        &mut self,
        graphs: &mut [&mut ParsedCodeGraph],
    ) -> Result<(), SynParserError> {
        let contexts = graphs
            .iter()
            .filter_map(|graph| graph.crate_context.as_ref());
        self.code = contexts.map(|of| of.root_path.normalize()).collect();
        graphs.iter_mut().try_for_each(|graph| self.add_to(graph))
    }

    /// These members get no record, as whoever uses the records reads them as code.
    pub(super) fn beside_code<'c>(self, members: impl Iterator<Item = &'c CrateContext>) -> Self {
        Self {
            code: members.map(|of| of.root_path.normalize()).collect(),
            ..self
        }
    }

    /// Adds to `graph` what is known of all that its package can use, with its tests. From then on each question about it
    /// takes that into account.
    pub fn add_to(&mut self, graph: &mut ParsedCodeGraph) -> Result<(), SynParserError> {
        let none = || internal("a package without a manifest");
        let context = graph.crate_context.as_ref().ok_or_else(none)?;
        let normal = self.below(context, None, false)?;
        let normal = self.known(normal);
        let normal: HashSet<_> = normal.reach.keys().map(|of| &self.of(*of).folder).collect();
        let normal: HashSet<PathBuf> = normal.into_iter().cloned().collect();
        let below = self.below(context, None, true)?;
        let mut known = self.known(below);
        let reached = known.reach.keys().copied();
        known.only_tests = reached
            .filter(|package| !normal.contains(&self.of(*package).folder))
            .collect();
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

    fn below(
        &mut self,
        context: &CrateContext,
        number: Option<Number>,
        in_tests: bool,
    ) -> Result<Below, SynParserError> {
        let mut below = Below::default();
        for (name, found) in self.packages.below(context, number, in_tests) {
            let found = match found {
                Ok(number) if self.is_code(number) => {
                    let of_member = self.below_member(number)?;
                    below.has_gaps |= of_member.has_gaps;
                    let direct = of_member.names.values().flatten();
                    let direct = direct.flat_map(|package| &self.of(*package).reach.packages);
                    below.through.extend(direct);
                    below.through.extend(of_member.through);
                    below.members.push(name.clone());
                    below.names.insert(name, None);
                    continue;
                }
                Ok(number) => self.record_of(number)?,
                Err(why) => Err(why),
            };
            below.names.insert(name.clone(), found.clone().ok());
            if let Err(why) = found {
                below.has_gaps |= why != Unrecorded::NotInBuild;
                let from = context.name.clone();
                self.missing.insert(NoRecord { from, name, why });
            }
        }
        Ok(below)
    }

    fn below_member(&mut self, number: Number) -> Result<Below, SynParserError> {
        if let Some(known) = self.below_code.get(&number) {
            return Ok(known.clone());
        }
        let below = match self.packages.as_below(number) {
            Some(Kind::Library(context)) => self.below(&context, Some(number), false)?,
            Some(Kind::Macros) | None => Below::default(),
        };
        self.below_code.insert(number, below.clone());
        Ok(below)
    }

    fn record_of(
        &mut self,
        number: Number,
    ) -> Result<Result<PackageId, Unrecorded>, SynParserError> {
        if let Some(known) = self.numbers.get(&number) {
            return Ok(known.clone());
        }
        let refused = |error: SynParserError| Unrecorded::Refused(error.to_string());
        let (below, context) = match self.packages.as_below(number) {
            None => {
                let none = Err(Unrecorded::Refused("it has no library".to_string()));
                self.numbers.insert(number, none.clone());
                return Ok(none);
            }
            Some(Kind::Macros) => (Below::default(), None),
            Some(Kind::Library(context)) => {
                (self.below(&context, Some(number), false)?, Some(context))
            }
        };
        if let Some(member) = below.members.first() {
            let over = Err(Unrecorded::OverMember(member.clone()));
            self.numbers.insert(number, over.clone());
            return Ok(over);
        }
        let normal = self.packages.in_normal_build(number);
        let normal = normal.map(|found| found.map(|number| self.record_of(number)));
        let normal = match normal {
            Some(Ok(found)) => Some(found?),
            Some(Err(why)) => Some(Err(why)),
            None => None,
        };
        let key = self.key(number, context.as_ref(), normal.as_ref());
        let direct = below.names.values().flatten();
        let direct = direct.map(|package| &*self.of(*package).reach);
        let is_open = below.has_gaps || direct.clone().any(|reach| reach.is_open);
        let direct = direct.flat_map(|reach| reach.packages.iter().copied());
        let mut packages: BTreeSet<_> = direct.collect();
        let known = self.known(below);
        let has_gaps = known.has_gaps;
        let place = u16::try_from(self.made.len() + 1);
        let package = PackageId(place.map_err(|_| too_many())?);
        let mut nodes = Ours::default();
        let mut loaded = BTreeSet::from([package]);
        let kept = match &context {
            Some(_) => self.load(package, key.as_ref())?,
            None => None,
        };
        let is_download = self.packages.is_download(number);
        let record = match (context, kept) {
            (None, _) => Ok(only_macros(package)),
            (Some(_), Some(Ok((record, all)))) => {
                loaded = all;
                Ok(record)
            }
            (Some(_), Some(Err(why))) => Err(Unrecorded::Refused(why)),
            (Some(_), None) if self.only_files => {
                let key = key.as_ref().map_or("no key", Key::text);
                Err(Unrecorded::NotMade(format!(
                    "{}, {key}",
                    self.packages.label(number)
                )))
            }
            (Some(context), None) => match read_package(&context, &self.packages) {
                Err(error) => {
                    if let Some(key) = key.as_ref().filter(|_| error.is_of_text()) {
                        let kept = Kept {
                            packages: Vec::new(),
                            loaded: Vec::new(),
                            read: Vec::new(),
                            record: Err(error.to_string()),
                        };
                        self.store((package, key), (&[], &BTreeSet::new()), &kept)?;
                    }
                    Err(refused(error))
                }
                Ok(output) => {
                    let graph = output.merged_graph.as_ref();
                    let graph = graph.expect("a package that is read has a graph");
                    if let Some(why) = script_problem(graph) {
                        if let Some(key) = &key {
                            let kept = Kept {
                                packages: Vec::new(),
                                loaded: Vec::new(),
                                read: Vec::new(),
                                record: Err(why.clone()),
                            };
                            self.store((package, key), (&[], &BTreeSet::new()), &kept)?;
                        }
                        let none = Err(Unrecorded::Refused(why));
                        self.numbers.insert(number, none.clone());
                        return Ok(none);
                    }
                    let source = (graph, &output.module_trees[..]);
                    let (mut record, below) = record_of_package(source, &known, package)?;
                    loaded.extend(below);
                    if !is_download {
                        nodes = Ours::of(graph, package);
                    }
                    if let Some(Err(why)) = &normal {
                        let line = format!("the form of the build without tests ({why:?})");
                        record.unread.push(line);
                    }
                    let (mut bytes, mut packages) = record.to_bytes(package)?;
                    if let Some(Ok(normal)) = normal {
                        let own = Record::from_bytes(bytes.clone(), packages.clone());
                        let known = Arc::new(known.with_record(package, own));
                        let own = Form {
                            package,
                            record: known.record_of(package).expect("it was just put there"),
                            known: &known,
                        };
                        let names = Names::from([(String::new(), Some(normal))]);
                        let below = Below {
                            names,
                            ..Below::default()
                        };
                        let other = Form {
                            package: normal,
                            known: &Arc::new(self.known(below)),
                            record: &self.of(normal).record,
                        };
                        if record.leave_open(&own, &other) {
                            (bytes, packages) = record.to_bytes(package)?;
                        }
                    }
                    let read = AlsoRead::of(graph, &context, is_download);
                    if let (Some(key), Some(read)) = (&key, read) {
                        let kept = Kept {
                            packages: Vec::new(),
                            loaded: Vec::new(),
                            read,
                            record: Ok(bytes.clone()),
                        };
                        self.store((package, key), (&packages, &loaded), &kept)?;
                    }
                    Ok(Record::from_bytes(bytes, packages))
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

    /// `context`: that of a library. `None` without a folder for the files, and for what no file can have. A member that is
    /// read alone is such a thing: its own record can be needed with the IDs of its items, see [`Self::beside`].
    ///
    /// `normal`: see [`Packages::in_normal_build`].
    fn key(
        &self,
        number: Number,
        context: Option<&CrateContext>,
        normal: Option<&Result<PackageId, Unrecorded>>,
    ) -> Option<Key> {
        let files = self.files.as_ref()?;
        if self.code.is_empty() && !self.packages.is_download(number) {
            return None;
        }
        let own = self.packages.key_text(number)?;
        let mut parts = vec![files.std.text().to_string(), own];
        let below = context.map(|context| self.packages.below(context, Some(number), false));
        for (name, found) in below.into_iter().flatten() {
            parts.push(name);
            let found = found.and_then(|number| self.numbers[&number].clone());
            parts.push(match found {
                Ok(package) => self.of(package).key.as_ref()?.text().to_string(),
                Err(why) => format!("{why:?}"),
            });
        }
        if let Some(normal) = normal {
            parts.push(match normal {
                Ok(package) => self.of(*package).key.as_ref()?.text().to_string(),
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
    ) -> Result<Option<Result<(Record, BTreeSet<PackageId>), String>>, SynParserError> {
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
        let record = kept.record;
        Ok(Some(record.map(|bytes| {
            (Record::from_bytes(bytes, packages), loaded)
        })))
    }

    /// Writes `kept` with the keys of these packages.
    fn store(
        &self,
        (package, key): (PackageId, &Key),
        (packages, loaded): (&[PackageId], &BTreeSet<PackageId>),
        kept: &Kept,
    ) -> Result<(), SynParserError> {
        let Some(files) = &self.files else {
            return Ok(());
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
            read: kept.read.clone(),
            record: kept.record.clone(),
        };
        kept.store(&files.folder, key)
    }

    fn of(&self, package: PackageId) -> &Made {
        &self.made[package.0 as usize - 1]
    }

    /// What code can know that has these packages below it.
    fn known(&mut self, below: Below) -> Known {
        let Below {
            mut names,
            has_gaps,
            members: _,
            through,
        } = below;
        let mut known = self.std.clone();
        known.origin = self.origin;
        let direct = names.values().flatten();
        let direct_gaps = direct.clone().any(|package| self.of(*package).has_gaps);
        known.has_gaps =
            has_gaps || direct_gaps || through.iter().any(|package| self.of(*package).has_gaps);
        let reached = direct.flat_map(|package| &self.of(*package).reach.packages);
        let reached: BTreeSet<_> = reached.chain(&through).copied().collect();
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

/// Members of one workspace for which a record can be made that is not there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unmade {
    /// The folders of those that are read as code: see [`RecordFolders::make_by`](super::RecordFolders::make_by).
    pub members: Vec<PathBuf>,
    pub missing: BTreeSet<NoRecord>,
}

/// What the files say of outside packages, for all members that are asked about. Each file is read once. No package changes
/// in between, as far as this sees. It reads no package itself: what has no file is for [`KnownPackages::take_unmade`] once
/// this is dropped.
pub struct RecordScan<'k> {
    known: &'k KnownPackages,
    scan: Scan<'k>,
    /// The folders of the members that are read as code, or were.
    code: BTreeSet<PathBuf>,
    /// One for each workspace and release of Rust.
    all: Vec<InWorkspace>,
}

struct InWorkspace {
    version: StdVersion,
    records: PackageRecords,
    /// Those that were asked about.
    members: Vec<PathBuf>,
}

impl KnownPackages {
    /// `code`: the folders of all members that are read as code, or were.
    pub fn scan_records(&self, code: BTreeSet<PathBuf>) -> RecordScan<'_> {
        RecordScan {
            known: self,
            scan: self.scan(),
            code,
            all: Vec::new(),
        }
    }
}

impl RecordScan<'_> {
    /// Adds the records to a member that was just read. Nothing is added without a folder for the files, or to one that was
    /// read without a record of the standard library.
    pub fn add_to(&mut self, graph: &mut ParsedCodeGraph) -> Result<(), SynParserError> {
        let context = graph.crate_context.as_ref();
        let context = context.ok_or_else(|| internal("a package without a manifest"))?;
        let Some(std) = &context.used.std else {
            return Ok(());
        };
        let Some(records) = self.records_for(context, std) else {
            return Ok(());
        };
        let keys = records.keys_of(context)?;
        records.add_to(graph)?;
        let context = graph.crate_context.as_mut();
        context.expect("it was there").used.keys = Some(keys);
        Ok(())
    }

    /// As [`CrateContext::inputs_hash_with`], with what is known of the standard library and of outside packages. This makes
    /// no record. `None` also if there is one of the standard library to be made: nothing that was read before is up to date
    /// then.
    pub fn inputs_hash<'a>(
        &mut self,
        package: &CrateContext,
        parsed: impl IntoIterator<Item = &'a Path>,
    ) -> Option<InputsHash> {
        let std = self.known.kept_std(package).ok()?;
        let hash = CrateContext::with_std(package.inputs_hash_with(parsed), std.as_ref())?;
        let records = std.and_then(|std| self.records_for(package, &std));
        let keys = records.map(|records| records.keys_of(package));
        // Without an answer it is read again, and that says what is wrong.
        let keys = keys.transpose().ok()?;
        Some(keys.map_or(hash, |keys| hash.with(&keys)))
    }

    /// For each package, its folder, name and version, the packages in [`ModelledDerive::SOURCES`] that the workspace around it
    /// has with the text that was compared.
    ///
    /// [`ModelledDerive::SOURCES`]: ploke_mbe::ModelledDerive::SOURCES
    pub fn own_macros_of<'a>(
        &self,
        packages: impl IntoIterator<Item = (&'a Path, &'a str, &'a str)>,
    ) -> Vec<BTreeSet<&'static str>> {
        let packages = packages.into_iter();
        let found = packages.map(|(folder, name, version)| {
            let around = self.scan.packages_around(folder, name, version);
            around.own_sources()
        });
        found.collect()
    }

    /// See [`KnownPackages::features_in_build`].
    pub fn features_in_build(&self, package: &CrateContext) -> BTreeMap<String, Option<bool>> {
        self.scan.packages_of(package).features_in_build(package)
    }

    fn records_for(
        &mut self,
        context: &CrateContext,
        std: &UsedStd,
    ) -> Option<&mut PackageRecords> {
        let folder = self.known.records()?;
        let packages = self.scan.packages_of(context);
        let place = self.all.iter().position(|one| {
            one.version == std.version && Arc::ptr_eq(&one.records.packages, &packages)
        });
        let place = place.unwrap_or_else(|| {
            let records = PackageRecords::of_scan(&self.scan, context, Some(std));
            let records = records.with_files_for(folder.into(), std).only_files();
            self.all.push(InWorkspace {
                version: std.version.clone(),
                records: PackageRecords {
                    code: self.code.clone(),
                    ..records
                },
                members: Vec::new(),
            });
            self.all.len() - 1
        });
        let found = &mut self.all[place];
        if !found.members.contains(&context.root_path) {
            found.members.push(context.root_path.clone());
        }
        Some(&mut found.records)
    }
}

impl Drop for RecordScan<'_> {
    fn drop(&mut self) {
        for one in self.all.drain(..) {
            let missing = one.records.missing.into_iter();
            let missing = missing.filter(|one| matches!(one.why, Unrecorded::NotMade(_)));
            self.known.note_unmade(one.members, missing.collect());
        }
    }
}

impl Known {
    /// The same with the record of the code itself, for whoever reads its text.
    fn with_record(&self, package: PackageId, record: Record) -> Self {
        let mut records = self.shared.records.clone();
        records.resize(package.0 as usize + 1, None);
        records[package.0 as usize] = Some(Arc::new(record));
        Self {
            shared: Arc::new(Shared::new(records)),
            ..self.clone()
        }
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

/// Why nobody knows what the build script of the package says, if anything in its code depends on that. A record has no place for
/// a doubt about what is there, so such a package has none. Without a path, since another checkout can read this from the file.
fn script_problem(graph: &ParsedCodeGraph) -> Option<String> {
    let context = graph.crate_context.as_ref()?;
    let script = context.build_script.as_ref()?;
    script.problem()?;
    let included = graph.graph.macro_calls.iter();
    let included = included.filter_map(|call| call.included.as_ref());
    let included = included.map(|file| &file.path);
    let mut files = context.files.iter().chain(included);
    let depends = files.any(|file| {
        let text = std::fs::read_to_string(file);
        text.map_or(true, |text| asks_script(&text, &context.cfg))
    });
    depends.then(|| {
        let kind = script.kind_str();
        format!(
            "its code depends on its build script, and nobody knows what that says now ({kind})"
        )
    })
}
