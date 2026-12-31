//! The records of the packages that some code depends on.
//!
//! As in rustc, a package is read once all packages below it are, and what it offers is looked up in their records, never in
//! their source again. Only the libraries count, with the features and the system of the build.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::PathBuf,
    sync::Arc,
};

use super::{
    super::ty::{PackageId, StdId},
    Known, Reach, Record, StdRecord,
    index::ByHead,
    make::record_of_package,
    tree::{Module, Tree},
};
use crate::{
    discovery::CrateContext,
    error::SynParserError,
    parser::{
        KnownPackages, Unrecorded,
        expand::{Below, Number, Packages},
        visitor::read_package,
    },
};

/// The records of the packages below the code of one workspace. Each is made when something first needs it, and stays.
pub struct PackageRecords {
    packages: Arc<Packages>,
    std: Known,
    made: Vec<Made>,
    numbers: HashMap<Number, Result<PackageId, Unrecorded>>,
    missing: BTreeSet<NoRecord>,
}

/// A package without a record.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct NoRecord {
    /// The package that can name it, and how it calls it.
    pub from: String,
    pub name: String,
    pub why: Unrecorded,
}

/// What one record has, for a comparison with another reader of the same package.
#[derive(Debug, Clone)]
pub struct PackageItems {
    /// Name and version.
    pub name: String,
    pub folder: PathBuf,
    pub features: BTreeSet<String>,
    /// As of [`StdRecord::items`].
    pub lines: Vec<String>,
    /// The macro calls that are not expanded.
    pub unread: Vec<String>,
}

struct Made {
    name: String,
    record: Arc<Record>,
    reach: Arc<Reach>,
    /// Whether one of these has no record, or one with a macro call that is not expanded.
    has_gaps: bool,
}

/// As in [`Known`].
type Names = BTreeMap<String, Option<PackageId>>;

impl PackageRecords {
    /// For the workspace that `context` is in. Without a record of the standard library, that part of it is used which ploke
    /// always knows.
    pub fn new(known: &KnownPackages, context: &CrateContext, std: Option<StdRecord>) -> Self {
        Self {
            packages: known.scan().packages_of(context),
            std: std.map_or_else(|| super::known().clone(), |std| std.0),
            made: Vec::new(),
            numbers: HashMap::new(),
            missing: BTreeSet::new(),
        }
    }

    /// What is known of all that the package can use, with its tests.
    pub fn known_to(&mut self, context: &CrateContext) -> Result<StdRecord, SynParserError> {
        let (names, has_gaps) = self.names_in(context, None)?;
        let mut known = self.known(names, has_gaps);
        let itself = format!("{} {}", context.name, context.version);
        let made = (1..).zip(&self.made);
        let itself = made.filter(|(at, made)| {
            made.name == itself && matches!(known.records.get(usize::from(*at)), Some(Some(_)))
        });
        known.itself = itself.map(|(at, _)| PackageId(at)).collect();
        Ok(StdRecord(known))
    }

    /// The packages that are named somewhere and have no record.
    pub fn missing(&self) -> impl Iterator<Item = &NoRecord> {
        self.missing.iter()
    }

    /// The items of each record of a library. A package has several if parts of the build have it with other features.
    pub fn items(&self) -> impl Iterator<Item = PackageItems> {
        let mut known = self.std.clone();
        let made = self.made.iter().map(|made| Some(made.record.clone()));
        known.records.truncate(1);
        known.records.extend(made);
        let numbers = self.numbers.iter();
        let numbers = numbers.filter_map(|(number, made)| Some((*number, *made.as_ref().ok()?)));
        let numbers: BTreeMap<_, _> = numbers.collect();
        numbers.into_iter().map(move |(number, package)| {
            let Made { name, record, .. } = self.of(package);
            PackageItems {
                name: name.clone(),
                folder: self.packages.folder(number),
                features: self.packages.features(number),
                lines: known.items(record),
                unread: record.unread.clone(),
            }
        })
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
        let ((names, has_gaps), output) = match self.packages.as_below(number) {
            None => {
                let none = Err(Unrecorded::Refused("it has no library".to_string()));
                self.numbers.insert(number, none.clone());
                return Ok(none);
            }
            Some(Below::Macros) => ((Names::new(), false), None),
            Some(Below::Library(context)) => {
                let names = self.names_in(&context, Some(number))?;
                (names, Some(read_package(&context, &self.packages)))
            }
        };
        let below = names.values().flatten();
        let below = below.map(|below| &*self.of(*below).reach);
        let is_open = has_gaps || below.clone().any(|below| below.is_open);
        let below = below.flat_map(|below| below.packages.iter().copied());
        let mut packages: BTreeSet<_> = below.collect();
        let known = self.known(names, has_gaps);
        let has_gaps = known.has_gaps;
        let place = u16::try_from(self.made.len() + 1);
        let package = PackageId(place.map_err(|_| too_many())?);
        let record = match output {
            None => Ok(only_macros(package)),
            Some(Err(error)) => Err(refused(error)),
            Some(Ok(output)) => {
                let graph = output.merged_graph.as_ref();
                let graph = graph.expect("a package that is read has a graph");
                let record = record_of_package((graph, &output.module_trees), &known, package)?;
                let (bytes, packages) = record.to_bytes(package)?;
                Ok(Record::from_bytes(bytes, packages))
            }
        };
        let made = record.map(|record| {
            packages.insert(package);
            let has_gaps = has_gaps || record.has_unread();
            self.made.push(Made {
                has_gaps,
                name: self.packages.label(number),
                record: Arc::new(record),
                reach: Arc::new(Reach { packages, is_open }),
            });
            package
        });
        self.numbers.insert(number, made.clone());
        Ok(made)
    }

    fn of(&self, package: PackageId) -> &Made {
        &self.made[package.0 as usize - 1]
    }

    /// What code can know that calls packages by `names`.
    fn known(&self, mut names: Names, has_gaps: bool) -> Known {
        let mut known = self.std.clone();
        let mut direct = names.values().flatten();
        known.has_gaps = has_gaps || direct.clone().any(|package| self.of(*package).has_gaps);
        let direct = direct.by_ref();
        let reached = direct.flat_map(|package| &self.of(*package).reach.packages);
        let reached: BTreeSet<_> = reached.copied().collect();
        let last = reached.last().map_or(0, |last| last.0 as usize);
        known.records.resize(last + 1, None);
        let mut below = Names::new();
        for package in reached {
            let Made { record, reach, .. } = self.of(package);
            known.reach.insert(package, reach.clone());
            for (of_trait, at) in &record.index.traits {
                let all: &mut ByHead<StdId> = known.by_trait.entry(*of_trait).or_default();
                all.extend(&record.index.impls[*at]);
            }
            known.records[package.0 as usize] = Some(record.clone());
            // `$crate` in a macro of a package below that has no name here.
            if let Some(library) = record.tree.roots.keys().next()
                && !names.contains_key(library)
            {
                let one = below.entry(library.clone()).or_insert(Some(package));
                *one = one.filter(|one| *one == package);
            }
        }
        names.extend(below);
        known.names = names;
        known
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
