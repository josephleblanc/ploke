//! Which reading of a file belongs to which `mod` line.
//!
//! A file that several `mod` lines lead to is several modules, as in rustc, which reads it again for each. So does ploke:
//! `super::` and the macros of the text above are others in each. The reading of the first line has the IDs that the file
//! has if it is used once. In every other one, the ID of the `mod` line is the parent of the file's module, and so in the
//! ID of everything in it.
//!
//! **An item can take over the ID of its twin.** If the first line goes, or a new one comes before it, another line is
//! the first, and what it leads to then has those IDs. The text is the same, but the module is another.
//!
//! The first is found by following the `mod` lines from the root of each target: the library, then programs, then other
//! targets. Lines that a macro makes come after those that are written.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use fxhash::FxHashMap;

use super::ModuleTreeError;
use super::module_files::Place;
use super::module_tree::PathNormalize;
use crate::error::SynParserError;
use crate::parser::graph::{CodeGraph, GraphAccess};
use crate::parser::nodes::ModuleNodeId;
use crate::parser::relations::SyntacticRelation;

/// What a `mod` line leads to.
#[derive(Debug, Clone)]
pub(crate) enum Reading {
    /// The module of the file.
    Module(ModuleNodeId),
    /// The file is around the line. rustc refuses that.
    Circle,
    /// The file does not parse in the edition of this line, but in that of the first.
    Unparsed(Box<SynParserError>),
}

/// What the `mod` lines lead to, of the files in a graph.
#[derive(Debug, Clone, Default)]
pub(crate) struct ReadModules {
    of_lines: BTreeMap<ModuleNodeId, Reading>,
    /// The modules that have a `mod` line in their ID.
    copies: BTreeSet<ModuleNodeId>,
}

impl ReadModules {
    pub(crate) fn append(&mut self, mut other: Self) {
        self.of_lines.append(&mut other.of_lines);
        self.copies.append(&mut other.copies);
    }

    pub(crate) fn lines(&self) -> impl Iterator<Item = (ModuleNodeId, &Reading)> {
        self.of_lines.iter().map(|(line, reading)| (*line, reading))
    }

    pub(crate) fn is_copy(&self, module: ModuleNodeId) -> bool {
        self.copies.contains(&module)
    }
}

/// A file that has to be read once more, for this `mod` line.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Wanted {
    pub(crate) line: ModuleNodeId,
    /// The open file that has the line.
    pub(crate) from: usize,
    /// The open file that is the first reading.
    pub(crate) first: usize,
}

/// The readings of the files of one package, while they are opened.
#[derive(Default)]
pub(crate) struct Readings {
    /// The roots of the targets. The first ones come first.
    roots: Vec<PathBuf>,
    /// Which line has the first reading. `None`: the file is the root of a target.
    first: HashMap<PathBuf, Option<ModuleNodeId>>,
    /// By the place of the reading in the list of open files.
    of_lines: HashMap<ModuleNodeId, usize>,
    /// The other lines, each with the place of the file that has it.
    without: BTreeMap<ModuleNodeId, (usize, Reading)>,
    files: Vec<File>,
    by_path: HashMap<PathBuf, usize>,
}

struct File {
    path: PathBuf,
    /// The module of the whole file.
    module: ModuleNodeId,
    is_copy: bool,
    /// The modules in each module, by their place in the graph.
    children: FxHashMap<ModuleNodeId, Vec<usize>>,
    /// How many modules and relations the graph had then.
    size: (usize, usize),
}

impl File {
    fn update(&mut self, graph: &CodeGraph) {
        let size = (graph.modules().len(), graph.relations().len());
        if self.size == size {
            return;
        }
        self.size = size;
        let modules = graph.modules().iter().enumerate();
        let places: FxHashMap<_, _> = modules.map(|(place, module)| (module.id, place)).collect();
        self.children.clear();
        for relation in graph.relations() {
            if let SyntacticRelation::Contains { source, target } = relation
                && let Ok(target) = ModuleNodeId::try_from(*target)
                && let Some(place) = places.get(&target)
            {
                self.children.entry(*source).or_default().push(*place);
            }
        }
    }
}

impl Readings {
    pub(crate) fn new(roots: impl Iterator<Item = PathBuf>) -> Self {
        let roots: Vec<_> = roots.map(|root| root.normalize()).collect();
        Self {
            first: roots.iter().map(|root| (root.clone(), None)).collect(),
            roots,
            ..Self::default()
        }
    }

    /// For a file that was [`Wanted`] and that does not parse.
    pub(crate) fn add_unparsed(&mut self, wanted: Wanted, error: SynParserError) {
        let reading = Reading::Unparsed(Box::new(error));
        self.without.insert(wanted.line, (wanted.from, reading));
    }

    /// Adds the next open file. `line`: if it was [`Wanted`].
    pub(crate) fn add(&mut self, path: &Path, graph: &CodeGraph, line: Option<ModuleNodeId>) {
        let (path, number) = (path.normalize(), self.files.len());
        match line {
            Some(line) => _ = self.of_lines.insert(line, number),
            None => _ = self.by_path.insert(path.clone(), number),
        }
        self.files.push(File {
            path,
            module: graph.modules()[0].id,
            is_copy: line.is_some(),
            children: FxHashMap::default(),
            size: (0, 0),
        });
    }

    pub(crate) fn is_copy(&self, number: usize) -> bool {
        self.files[number].is_copy
    }

    /// The place of the reading of a `mod` line in the list of open files.
    pub(crate) fn of_line(&self, line: ModuleNodeId) -> Option<usize> {
        self.of_lines.get(&line).copied()
    }

    /// Follows the `mod` lines that are known so far to the open files. Gives the readings that are missing, and whether a
    /// line has got one.
    pub(crate) fn follow<'a>(
        &mut self,
        graph_of: impl Fn(usize) -> &'a CodeGraph,
    ) -> Result<(BTreeSet<Wanted>, bool), ModuleTreeError> {
        for (number, file) in self.files.iter_mut().enumerate() {
            file.update(graph_of(number));
        }
        let (mut wanted, mut has_new) = (BTreeSet::new(), false);
        let mut seen = HashSet::new();
        // The readings on the way, each with the one that it is mounted in.
        let mut visits: Vec<(usize, Option<usize>)> = Vec::new();
        for root in &self.roots {
            let Some(&number) = self.by_path.get(root) else {
                continue;
            };
            visits.push((number, None));
            let place = Place::of_file(root, None)?;
            let mut open = VecDeque::from([(self.files[number].module, place, visits.len() - 1)]);
            while let Some((parent, place, visit)) = open.pop_front() {
                let number = visits[visit].0;
                let graph = graph_of(number);
                let children = self.files[number].children.get(&parent);
                for child in children.into_iter().flatten() {
                    let child = &graph.modules()[*child];
                    let calls = graph.macro_calls();
                    let place =
                        place.for_module(child, |id| calls.iter().find(|call| call.id == id))?;
                    if child.is_inline() {
                        open.push_back((child.id, place.of_inline(child), visit));
                        continue;
                    }
                    // Two targets can have the same root.
                    if !seen.insert(child.id) {
                        continue;
                    }
                    let mut files = place.files_of(child)?.into_iter();
                    let found = files
                        .find_map(|(path, place)| Some((*self.by_path.get(&path)?, path, place)));
                    let Some((first, path, place)) = found else {
                        continue;
                    };
                    let around = |visit: &usize| visits[*visit].1;
                    let mut around = std::iter::successors(Some(visit), around);
                    let line = child.id;
                    if around.any(|visit| self.files[visits[visit].0].path == path) {
                        self.without.insert(line, (number, Reading::Circle));
                        continue;
                    }
                    let keeper = self.first.entry(path.clone()).or_insert_with(|| {
                        has_new = true;
                        self.of_lines.insert(line, first);
                        Some(line)
                    });
                    let reading = match *keeper == Some(line) {
                        true => first,
                        false => match self.of_lines.get(&line) {
                            Some(reading) => *reading,
                            None if self.without.contains_key(&line) => continue,
                            None => {
                                let from = number;
                                wanted.insert(Wanted { line, from, first });
                                continue;
                            }
                        },
                    };
                    visits.push((reading, Some(visit)));
                    open.push_back((self.files[reading].module, place, visits.len() - 1));
                }
            }
        }
        Ok((wanted, has_new))
    }

    /// What the graph of each open file has to say of itself, in their order.
    pub(crate) fn of_files(&self) -> Vec<ReadModules> {
        let mut found: Vec<_> = self.files.iter().map(|_| ReadModules::default()).collect();
        for (line, number) in &self.of_lines {
            let module = self.files[*number].module;
            found[*number]
                .of_lines
                .insert(*line, Reading::Module(module));
        }
        for (line, (number, reading)) in &self.without {
            found[*number].of_lines.insert(*line, reading.clone());
        }
        for (file, found) in self.files.iter().zip(&mut found) {
            if file.is_copy {
                found.copies.insert(file.module);
            }
        }
        found
    }
}
