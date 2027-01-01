//! Storing a package that was changed. The database is then like one that is made new from all files.
//!
//! What the code of a package means depends on the signatures of the packages that it uses. So these are read with it, and the
//! packages that use it are stored again if what they can see of it has changed. If only code changed, they are not read.
//!
//! What all members share can change without any of them, above all the lock file: another version of a package from
//! crates.io has other types and macros. So each stored package whose files are others now is stored too, whatever it has to
//! do with the asked one. The whole lock file counts, also for who uses nothing of what changed there.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use ploke_transform::error::TransformError;
#[cfg(feature = "body_uses")]
use ploke_transform::transform::outdated_types;
use ploke_transform::transform::{
    CrateChange, compare_typed_graph, link_packages, read_together, stored_dependencies,
};
use syn_parser::error::SynParserError;
use syn_parser::resolve::module_tree::PathNormalize as _;
use syn_parser::{KnownPackages, ModuleTree, ParsedCodeGraph, ParserOutput};
use uuid::Uuid;

use crate::Database;
use crate::error::DbError;
use crate::macro_calls::users_to_read_again;

/// Why a package could not be brought up to date.
#[derive(Debug, thiserror::Error)]
pub enum StoreCrateError {
    #[error(transparent)]
    Parse(#[from] SynParserError),
    #[error("Failed to store the parsed crate: {0}")]
    Store(#[from] TransformError),
}

/// What [`Database::store_member`] did.
#[derive(Debug, Default)]
pub struct StoredMembers {
    /// The asked package first, then the others that were stored, by their folders.
    pub packages: Vec<(PathBuf, Result<CrateChange, StoreCrateError>)>,
    /// Other packages whose files cannot be read now. They stay as they were stored, and what needs them says so.
    pub unread: Vec<(PathBuf, SynParserError)>,
}

/// Parses the package in a folder.
pub type ReadPackage<'r> = &'r dyn Fn(&Path) -> Result<ParserOutput, SynParserError>;

type Parsed = (ParsedCodeGraph, Vec<ModuleTree>);

impl Database {
    /// Brings the package in the folder `root` up to date with its files, and with it all stored packages that this changes.
    /// `known`: what `read` keeps of other packages from one scan to the next.
    pub fn store_member(
        &self,
        root: &Path,
        known: &KnownPackages,
        read: ReadPackage<'_>,
    ) -> Result<StoredMembers, TransformError> {
        let run = Run {
            db: self,
            known,
            read,
            asked: root.normalize(),
            parsed: BTreeMap::new(),
            failed: BTreeSet::new(),
            found: StoredMembers::default(),
        };
        run.store()
    }
}

struct Run<'r> {
    db: &'r Database,
    known: &'r KnownPackages,
    read: ReadPackage<'r>,
    asked: PathBuf,
    /// Each package is read once, so that all of this is from the same text.
    parsed: BTreeMap<PathBuf, Parsed>,
    /// The folders of packages that cannot be read or stored.
    failed: BTreeSet<PathBuf>,
    found: StoredMembers,
}

impl Run<'_> {
    fn store(mut self) -> Result<StoredMembers, TransformError> {
        let asked = self.asked.clone();
        if !self.is_parsed(&asked) {
            return Ok(self.found);
        }
        let mut wanted = BTreeSet::from([asked]);
        // For a macro or a feature a package is read once: that need not take it off the list.
        let mut again = BTreeSet::new();
        let mut asked_all = false;
        while !wanted.is_empty() {
            let changed = self.store_all(&wanted)?;
            wanted = self.with_old_types()?;
            if !changed.is_empty() {
                let mut users = users_to_read_again(self.db, &changed)?;
                users.extend(self.db.crates_with_other_features(self.known)?);
                users.extend(self.db.crates_with_other_macros(self.known)?);
                // Files do not change in between. What was read already is stored by now, if it had to be.
                if !std::mem::replace(&mut asked_all, true) {
                    let is_read = |root: &Path| self.parsed.contains_key(root);
                    users.extend(self.db.crates_with_other_inputs(self.known, is_read)?);
                }
                let users = users.into_iter().filter(|root| again.insert(root.clone()));
                wanted.extend(users);
            }
            wanted.retain(|root| !self.failed.contains(root));
        }
        Ok(self.found)
    }

    /// Stores the packages in the folders `wanted`, and of those that they need the ones that changed too. Returns the folders
    /// of all that were stored.
    fn store_all(&mut self, wanted: &BTreeSet<PathBuf>) -> Result<Vec<PathBuf>, TransformError> {
        let (mut roots, mut beside) = (Vec::new(), Vec::new());
        let mut stored_before = BTreeSet::new();
        let all = self.with_used(wanted)?;
        let known = self.roots()?.into_values();
        let mut scan = self
            .known
            .scan_records(known.chain(self.parsed.keys().cloned()).collect());
        for root in all {
            let (graph, _) = &self.parsed[&root];
            let context = context_of(graph)?;
            // A type must not come from a text that the database does not have.
            if wanted.contains(&root) || !self.db.is_current_in(context, &mut scan)? {
                roots.push(root);
            } else {
                stored_before.insert(context.namespace);
                beside.push(root);
            }
        }
        let read = roots.iter().chain(&beside).collect::<BTreeSet<_>>();
        let graphs = self.parsed.iter_mut();
        for (_, (graph, _)) in graphs.filter(|(root, _)| read.contains(root)) {
            let added = scan.add_to(graph);
            added.map_err(|error| TransformError::Transformation(error.to_string()))?;
        }
        drop(scan);
        let of = |roots: &[PathBuf]| -> Vec<_> {
            let parsed = roots.iter().map(|root| &self.parsed[root]);
            parsed.map(|(graph, trees)| (graph, &trees[..])).collect()
        };
        let mut changes = Vec::new();
        let mut stored = Vec::new();
        match read_together(&of(&roots), &of(&beside)) {
            Ok(typed) => {
                for (root, typed) in roots.into_iter().zip(typed) {
                    let (graph, trees) = &self.parsed[&root];
                    let update = compare_typed_graph(self.db, graph.clone(), trees, typed);
                    let change = update.and_then(|update| {
                        self.db
                            .write_update(update, |update| update.write_unlinked(self.db))
                    });
                    match change {
                        Ok(change) => {
                            stored.push(root);
                            changes.push(change);
                        }
                        Err(error) => self.fail(root, error),
                    }
                }
            }
            Err(error) => {
                let error = error.to_string();
                for root in roots {
                    self.fail(root, TransformError::Transformation(error.clone()));
                }
            }
        }
        link_packages(self.db, &changes, &stored_before)?;
        for (root, change) in stored.iter().zip(changes) {
            self.add(root.clone(), change);
        }
        Ok(stored)
    }

    fn fail(&mut self, root: PathBuf, error: TransformError) {
        self.failed.insert(root.clone());
        self.found.packages.push((root, Err(error.into())));
    }

    /// A package can be stored twice: once for its text, and again since one that it needs was stored after it.
    fn add(&mut self, root: PathBuf, change: CrateChange) {
        let packages = &mut self.found.packages;
        let before = packages.iter_mut().find(|(known, _)| *known == root);
        match before {
            Some((_, Ok(before))) => before.add(change),
            _ => packages.push((root, Ok(change))),
        }
    }

    /// `wanted` and all stored packages that they depend on, also through others.
    fn with_used(
        &mut self,
        wanted: &BTreeSet<PathBuf>,
    ) -> Result<BTreeSet<PathBuf>, TransformError> {
        let mut found = BTreeSet::new();
        let mut next: Vec<_> = wanted.iter().cloned().collect();
        while let Some(root) = next.pop() {
            if found.contains(&root) || self.failed.contains(&root) || !self.is_parsed(&root) {
                continue;
            }
            let (graph, _) = &self.parsed[&root];
            let used = stored_dependencies(self.db, context_of(graph)?)?;
            next.extend(used.into_iter().map(|root| root.normalize()));
            found.insert(root);
        }
        Ok(found)
    }

    /// Reads the package if that was not done yet. `false` if it cannot be read, which is in [`Self::found`] then.
    fn is_parsed(&mut self, root: &Path) -> bool {
        if self.parsed.contains_key(root) {
            return true;
        }
        let root = root.to_path_buf();
        match self.parse(&root) {
            Ok(parsed) => {
                self.parsed.insert(root, parsed);
                return true;
            }
            Err(error) => {
                self.failed.insert(root.clone());
                match root == self.asked {
                    true => self.found.packages.push((root, Err(error.into()))),
                    false => self.found.unread.push((root, error)),
                }
            }
        }
        false
    }

    fn parse(&self, root: &Path) -> Result<Parsed, SynParserError> {
        let mut output = (self.read)(root)?;
        let graph = output.extract_merged_graph();
        let graph = graph.ok_or_else(|| {
            SynParserError::InternalState("Missing parsed code graph".to_string())
        })?;
        Ok((graph, output.extract_module_trees()))
    }

    /// The folders of the packages whose code was read with other signatures than those that are stored now.
    #[cfg(feature = "body_uses")]
    fn with_old_types(&self) -> Result<BTreeSet<PathBuf>, TransformError> {
        let outdated = outdated_types(self.db)?;
        let roots = self.roots()?;
        let root = |id: &Uuid| roots.get(id);
        let is_failed = |id: &Uuid| root(id).is_some_and(|root| self.failed.contains(root));
        // Reading it again gives nothing more as long as the others cannot be read.
        let users = outdated
            .iter()
            .filter(|(_, used)| !used.iter().all(is_failed));
        Ok(users.filter_map(|(user, _)| root(user).cloned()).collect())
    }

    #[cfg(not(feature = "body_uses"))]
    fn with_old_types(&self) -> Result<BTreeSet<PathBuf>, TransformError> {
        Ok(BTreeSet::new())
    }

    fn roots(&self) -> Result<BTreeMap<Uuid, PathBuf>, DbError> {
        let crates = self.db.list_crate_context_rows()?.into_iter();
        let roots = crates.map(|one| (one.namespace, PathBuf::from(one.root_path).normalize()));
        Ok(roots.collect())
    }
}

fn context_of(
    graph: &ParsedCodeGraph,
) -> Result<&syn_parser::discovery::CrateContext, TransformError> {
    let context = graph.crate_context.as_ref();
    context.ok_or_else(|| TransformError::Transformation("a graph without its crate".to_string()))
}
