//! Expands the macro calls in the place of items, so that the items they make are in the graph.
//!
//! Files are parsed alone and in parallel. Which macro a call means depends on the files that lead to its
//! file, so a file then stays open until its calls are done:
//!
//! - Inside a file, definitions, calls and `mod` lines are taken in the order of the text ([`Step`]). So the
//!   macros in scope at a call are always known.
//! - Along a `mod` line, the scope there goes to the file of the module. With `#[macro_use]`, the file that
//!   has the line waits for the scope at the end of the other one.
//! - A macro can also be named by a path or come from a `use` ([`names`]). The order of the text does not matter
//!   for that. A name that is not known may still come from another file or call, so the file waits until
//!   nothing else goes on.
//! - Several `mod` lines can lead to one file, mostly from several targets. Each gives a [`Walk`] with its own
//!   macros. The first one expands the calls, since the graph has each file once.
//! - What a call makes is a text like that of a small file. It is visited where the call stands, so its items
//!   have the IDs that they would have if they were written there. Their number after equal ones follows
//!   those that are written, so no written item changes its ID.
//!
//! The design is `docs/active/agents/2026-12-27_project-survey/design-macros.md`.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ploke_mbe::{Edition, PackageIndex, Tokens};
use rayon::prelude::*;

use super::nodes::{
    CallGap, CallOutcome, FileSpan, ImportKind, ItemSpan, MacroCallNodeId, MacroCallOwner,
    ModuleNode, ModuleNodeId, PrimaryNodeId,
};
use super::visitor::{MadePlace, OpenFile, visit_made_items};
use crate::discovery::{CrateContext, TargetKind};
use crate::parser::graph::CodeGraph;
use crate::resolve::ModuleTreeError;
use crate::resolve::module_files::Place;
use crate::resolve::module_tree::PathNormalize as _;

mod names;
mod scope;

use names::{Meant, Module, Named, Names, Question, Target};
use scope::Found;
pub(crate) use scope::{Builds, Definition, Marks, Scope};

/// As in rustc, if no target of the package asks for more.
const DEEPEST: usize = 128;

/// How many tokens one call in a file can make, with the calls inside of it. rustc has no such limit, but a
/// macro that doubles its argument and calls itself must not take all memory.
const LARGEST: usize = 2_000_000;

/// A text with items: a file, or what a macro call made.
#[derive(Clone, Debug)]
pub(crate) enum Source {
    File(Arc<str>),
    Made(Arc<MadeText>),
}

impl MadeText {
    /// The crate that `$crate` means, if it starts at this byte.
    pub(crate) fn crate_at(&self, byte: usize) -> Option<Target> {
        let PackageIndex(target) = self.tokens.crate_at(byte)?;
        Some(target as usize)
    }
}

impl Source {
    /// What stands between the brackets of a call or a definition.
    fn tokens(&self, bytes: Range<usize>) -> Result<Tokens, proc_macro2::LexError> {
        match self {
            Self::File(text) => Tokens::lex(text, bytes),
            Self::Made(made) => Ok(made.tokens.part(bytes)),
        }
    }
}

/// What a macro call made.
#[derive(Debug)]
pub(crate) struct MadeText {
    pub(crate) call: MacroCallNodeId,
    tokens: Tokens,
    /// The crate of the macro, if a call `name!` in it means `$crate::name!`.
    own: Option<Target>,
    /// The text that has the call, and where in it, if another call made that.
    outer: Option<(Arc<MadeText>, Range<usize>)>,
    /// What stands in the brackets of the call in the file, if this call stands in one that another made.
    outermost: Arc<Tokens>,
    /// The conditions on the call. They hold for each item.
    pub(crate) cfgs: Vec<String>,
    /// How many scopes are around the call.
    pub(crate) depth: usize,
    /// How many calls this one is inside of.
    level: usize,
}

/// A step in the text of a file.
#[derive(Debug, Clone)]
pub(crate) enum Step {
    Define(Definition),
    Enter(Entered),
    Use(Use),
    /// Out of it. `#[macro_use]` keeps its macros in scope.
    Leave {
        keeps_macros: bool,
    },
    /// `mod name;`
    File {
        module: ModuleNodeId,
        keeps_macros: bool,
        builds: Builds,
    },
    /// A call that is expanded. What it makes follows, up to its [`Self::Made`].
    Called(Lookup),
    /// The end of what the last call makes that has not ended.
    Made,
}

/// `mod name { .. }`, or a block with a number of its own in the file.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Entered {
    Module(ModuleNodeId),
    Block(usize),
}

/// A `use`, or an `extern crate`.
#[derive(Debug, Clone)]
pub(crate) struct Use {
    /// Where they are in `CodeGraph::use_statements`.
    pub(crate) imports: Range<usize>,
    /// The crate that `$crate` means, if the path starts with it.
    pub(crate) home: Option<Target>,
    pub(crate) builds: Builds,
}

/// What the visitor finds in a text, in the order of the text.
#[derive(Debug)]
pub(crate) enum Entry {
    Step(Step),
    Call(Call),
}

/// How a macro is called.
pub(crate) enum CallKind {
    /// `name! { argument }`
    Rules {
        path_start: usize,
        argument: Range<usize>,
        in_extern_block: bool,
    },
    /// `#[name]` on an item.
    Attribute,
}

#[derive(Debug)]
pub(crate) struct Call {
    /// Its place in `CodeGraph::macro_calls`.
    pub(crate) index: usize,
    pub(crate) source: Source,
    /// The whole call in its source.
    pub(crate) range: Range<usize>,
    pub(crate) argument: Range<usize>,
    /// The crate that `$crate` means, if the path starts with it.
    pub(crate) home: Option<Target>,
    pub(crate) in_extern_block: bool,
    pub(crate) site: Site,
    pub(crate) builds: Builds,
}

/// What a visitor has to know to go on at a call.
#[derive(Debug)]
pub(crate) struct Site {
    pub(crate) owner: MacroCallOwner,
    pub(crate) module_path: Vec<String>,
    pub(crate) scopes: Vec<PrimaryNodeId>,
    pub(crate) scope_cfgs: Vec<String>,
    pub(crate) own_cfgs: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct Lookup {
    call: usize,
    path: Vec<String>,
    /// The crate that `$crate` means, if the path starts with it and that is not the crate of the file.
    home: Option<Target>,
    builds: Builds,
    found: Definition,
}

/// An item that a call has word for word.
struct Restated {
    text: Arc<MadeText>,
    range: Range<usize>,
    /// Its bytes in the file.
    place: Range<usize>,
    is_whole: bool,
}

impl Restated {
    /// Whether the other item is a part of this one, also if a call inside of this one made it.
    fn contains(&self, other: &Self) -> bool {
        let (mut text, mut range) = (&other.text, &other.range);
        while text.call != self.text.call {
            let Some((outer, call)) = &text.outer else {
                return false;
            };
            (text, range) = (outer, call);
        }
        self.range.start <= range.start && range.end <= self.range.end
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.place.start < other.place.end && other.place.start < self.place.end
    }
}

/// The items that the calls in one file have word for word.
#[derive(Default)]
pub(crate) struct RestatedItems {
    items: Vec<Restated>,
    /// Whether some item of the current text is not in the file.
    has_made: bool,
}

impl RestatedItems {
    /// Where the item is in what the call made. Its place in the file follows in [`Self::settle`], when it is
    /// known that no other item has the same bytes.
    pub(crate) fn span_of(&mut self, text: &Arc<MadeText>, range: Range<usize>) -> ItemSpan {
        match text.tokens.restated(range.clone(), &text.outermost) {
            Some(place) => self.items.push(Restated {
                text: text.clone(),
                range: range.clone(),
                place: place.bytes,
                is_whole: place.is_whole,
            }),
            None => self.has_made = true,
        }
        ItemSpan::made_by(text.call, range)
    }

    /// Gives each item its place in the file, if an edit there changes this item and no other: it has to be
    /// whole, and no second item may have the same bytes.
    pub(crate) fn settle(mut self, graph: &mut CodeGraph) {
        if self.items.is_empty() {
            return;
        }
        let items = &mut self.items;
        items.sort_by_key(|item| (item.place.start, Reverse(item.place.end)));
        let mut is_not_alone: Vec<_> = items.iter().map(|item| !item.is_whole).collect();
        let mut around: Vec<usize> = Vec::new();
        for (index, item) in items.iter().enumerate() {
            around.retain(|other| items[*other].overlaps(item));
            for other in &around {
                let other_item = &items[*other];
                if !other_item.contains(item) && !item.contains(other_item) {
                    is_not_alone[*other] = true;
                    is_not_alone[index] = true;
                }
            }
            // One of many items with the same bytes is enough to find the others.
            let is_known = |other: &usize| items[*other].place == item.place;
            if !(is_not_alone[index] && around.iter().any(is_known)) {
                around.push(index);
            }
        }
        let mut places = HashMap::new();
        for (item, is_not_alone) in items.iter().zip(is_not_alone) {
            let call = item.text.call;
            if !is_not_alone {
                places.insert(
                    ItemSpan::made_by(call, item.range.clone()),
                    FileSpan::new(item.place.clone()),
                );
                continue;
            }
            let mut calls = graph.macro_calls.iter_mut();
            let call = calls.find(|other| other.id == call);
            let call = call.expect("it made the item");
            if call.made_text.is_none() {
                call.made_text = Some(item.text.tokens.text().to_string());
            }
        }
        let Ok(()) = graph.try_for_each_span(|_, span| {
            if let ItemSpan::Made { call, .. } = *span
                && let Some(place) = places.get(span)
            {
                *span = ItemSpan::Written {
                    place: *place,
                    call: Some(call),
                };
            }
            Ok::<_, Infallible>(())
        });
    }
}

/// An open file, as far as its steps are known.
#[derive(Default)]
struct Steps {
    /// What the visitor found, the next one last.
    left: Vec<Entry>,
    /// What the first walk has passed.
    passed: Vec<Step>,
    has_walk: bool,
    is_done: bool,
}

/// What a walk needs to go on.
enum Wait {
    /// The file of the `mod` line that is this step.
    File(usize),
    /// The macros at the end of that file.
    Walk(usize),
    /// A name that is not known, and how many were when it was looked up. `has_fallback`: it means something
    /// if it stays unknown.
    Name { known: usize, has_fallback: bool },
}

/// The way through a file from one `mod` line that leads to it, or from the root of a target. The first walk
/// expands the calls. The graph has the file once, so each further walk passes the same steps with its own
/// macros in scope. It says where a call would mean something else.
struct Walk {
    file: usize,
    /// How many of the steps are done.
    next: usize,
    is_first: bool,
    /// The builds that have the file.
    builds: Builds,
    scope: Scope,
    /// Where the files of the modules declared here are.
    place: Place,
    /// Where this is.
    module: Module,
    /// The `use` lines whose macro of the text above was known when the file was opened.
    uses_in_text: HashSet<usize>,
    /// What the last call waited for does not come.
    has_given_up: bool,
    /// The calls that this walk has looked up by path, with what was found then.
    asked: Vec<(usize, Question, Option<Meant>)>,
    /// The scopes and places around this one.
    around: Vec<(Scope, Place)>,
    /// The walk through the file that has the `mod` line.
    above: Option<usize>,
    wait: Option<Wait>,
    /// Whether each call around this place is sure to be expanded with the right macro.
    calls: Vec<bool>,
    /// How many tokens the current call in the file has made.
    made: usize,
}

/// What a call means for a further walk.
enum Meaning {
    Same {
        is_sure: bool,
    },
    /// Another macro, or none.
    Other,
    /// The builds that have the file do not have the call.
    Absent,
}

/// A `mod name;` that a walk has passed: the files that it can stand for, and what goes with it.
struct Mount {
    files: Vec<(PathBuf, Place)>,
    module: Module,
    scope: Scope,
    builds: Builds,
    keeps_macros: bool,
    /// The walk that has passed the line, and which of its steps that was.
    above: Option<(usize, usize)>,
}

/// What a walk finds for others.
#[derive(Default)]
struct Gained {
    mounts: Vec<Mount>,
    names: Vec<Named>,
}

fn module_of(file: &OpenFile, id: ModuleNodeId) -> &ModuleNode {
    file.module(id).expect("the visitor has made it")
}

/// The names that a step in this module gives to others, and whether a call makes each.
fn names_of(
    step: &Step,
    file: &OpenFile,
    module: &Module,
    around: Builds,
    is_sure: bool,
) -> Vec<(Named, bool)> {
    match step {
        Step::Define(definition) if definition.is_exported() => {
            let name = Named::exported(module.target, definition, around, is_sure);
            vec![(name, definition.is_made())]
        }
        Step::Enter(Entered::Module(id)) | Step::File { module: id, .. } => {
            let node = module_of(file, *id);
            let name = Named::module(module.child(&node.name));
            vec![(name, node.span.call().is_some())]
        }
        Step::Use(line) => {
            let builds = around.and(line.builds);
            let nodes = file.state.code_graph.use_statements[line.imports.clone()].iter();
            let names = nodes.map(|node| {
                let name = Named::import(node, line.home, module, builds);
                (name, node.span.call().is_some())
            });
            names.collect()
        }
        _ => Vec::new(),
    }
}

/// The lines `use m;` that mean a macro of the text above, by their place in `CodeGraph::use_statements`.
fn names_in_text(
    line: &Use,
    file: &OpenFile,
    scope: &Scope,
    module: &Module,
    around: Builds,
) -> Vec<(usize, Named)> {
    let builds = around.and(line.builds);
    let nodes = &file.state.code_graph.use_statements;
    let names = line.imports.clone().filter_map(|index| {
        let node = &nodes[index];
        let ([name], ImportKind::UseStatement(_)) = (&node.source_path[..], &node.kind) else {
            return None;
        };
        let found = scope.find(name, builds)?;
        Some((index, Named::import_from_text(node, found, module, builds)))
    });
    names.collect()
}

/// The module after this step.
fn enter(module: &mut Module, step: &Step, file: &OpenFile) {
    match step {
        Step::Enter(Entered::Module(id)) => *module = module.child(&module_of(file, *id).name),
        Step::Enter(Entered::Block(number)) => module.enter_block(*number),
        Step::Leave { .. } => {
            module.path.pop();
        }
        _ => {}
    }
}

/// The files that are open, with their number and whether they say `#![macro_use]`.
type Files = HashMap<PathBuf, (usize, bool)>;

/// What is the same for all calls of the package.
struct Rules<'a> {
    edition: Edition,
    /// How many calls can be inside of each other.
    deepest: usize,
    package: &'a CrateContext,
    /// Of the package.
    folder: PathBuf,
}

/// The expansion of the calls in one package.
pub(crate) struct Expansion<'a> {
    rules: Rules<'a>,
    roots: Vec<(PathBuf, Builds)>,
    files: Files,
    names: Names,
    /// By file.
    steps: Vec<Steps>,
    walks: Vec<Walk>,
    /// `mod` lines whose file is not open.
    mounts: Vec<Mount>,
}

impl<'a> Expansion<'a> {
    pub(crate) fn new(package: &'a CrateContext) -> Self {
        let roots = package.targets.iter().map(|target| {
            // `cfg(test)` holds in the files of `tests/` too.
            let normal = target.kind != TargetKind::Test;
            (target.root.normalize(), Builds { normal, test: true })
        });
        Self {
            rules: Rules {
                edition: match package.edition {
                    cargo_toml::Edition::E2015 => Edition::E2015,
                    cargo_toml::Edition::E2018 => Edition::E2018,
                    cargo_toml::Edition::E2021 => Edition::E2021,
                    _ => Edition::E2024,
                },
                deepest: DEEPEST,
                package,
                folder: package.root_path.normalize(),
            },
            roots: roots.collect(),
            files: HashMap::new(),
            names: Names::new(package),
            steps: Vec::new(),
            walks: Vec::new(),
            mounts: Vec::new(),
        }
    }

    /// Expands what can be expanded with the files that are open. `open` only grows from call to call.
    pub(crate) fn advance(&mut self, open: &mut [OpenFile]) -> Result<(), ModuleTreeError> {
        for (index, file) in open.iter_mut().enumerate().skip(self.steps.len()) {
            let path = file.path().normalize();
            let keeps_macros = file.has_attribute("macro_use");
            self.files.insert(path, (index, keeps_macros));
            let mut left = file.take_entries();
            left.reverse();
            self.steps.push(Steps {
                left,
                ..Steps::default()
            });
        }
        for (target, (root, builds)) in std::mem::take(&mut self.roots).into_iter().enumerate() {
            // A file of two targets is expanded once. No target may lose an item, so the largest one counts.
            let limit = self.files.get(&root);
            let limit = limit.and_then(|(index, _)| open[*index].recursion_limit());
            self.rules.deepest = self.rules.deepest.max(limit.unwrap_or(0));
            self.mounts.push(Mount {
                files: vec![(root.clone(), Place::of_file(&root, None)?)],
                module: Module::root(target),
                scope: Scope::default(),
                builds,
                keeps_macros: false,
                above: None,
            });
        }
        loop {
            for mount in std::mem::take(&mut self.mounts) {
                let mount = self.mount(mount, open);
                self.mounts.extend(mount);
            }
            self.pass_on_macros();
            for walk in &mut self.walks {
                if let Some(Wait::Name { known, .. }) = walk.wait
                    && known < self.names.version
                {
                    walk.wait = None;
                }
            }
            let has_expanded = self.expand_files(open)?;
            let has_walked = self.walk_again(open)?;
            if !has_expanded && !has_walked {
                return Ok(());
            }
        }
    }

    /// Lets the files go on that wait for one that does not exist or does not parse. A file that waits for
    /// one of these goes on later. If there are none, the files that wait for a name go on without it, one after
    /// the other, since each can make the name that the next one waits for. `false` if no file is asked for.
    pub(crate) fn give_up_waiting(
        &mut self,
        open: &mut [OpenFile],
    ) -> Result<bool, ModuleTreeError> {
        let mut waiting: Vec<_> = self.walks.iter_mut().collect();
        waiting.retain(|walk| matches!(walk.wait, Some(Wait::File(_))));
        for walk in &mut waiting {
            walk.wait = None;
        }
        if !waiting.is_empty() {
            return Ok(true);
        }
        let asked_for = self.mounts.len();
        while self.mounts.len() == asked_for {
            let waits_for_name = |has: bool| move |walk: &Walk| matches!(walk.wait, Some(Wait::Name { has_fallback, .. }) if has_fallback == has);
            let first = self.walks.iter().position(waits_for_name(true));
            let first = first.or_else(|| self.walks.iter().position(waits_for_name(false)));
            let Some(first) = first else {
                return Ok(false);
            };
            self.walks[first].wait = None;
            self.walks[first].has_given_up = true;
            if !self.goes_on_alone(first, open)? {
                self.advance(open)?;
            }
        }
        Ok(true)
    }

    /// Lets one walk go on until it waits for a name again. `false` if something came of it that others can
    /// wait for. A package can have thousands of calls of macros that are not known, so a round through all
    /// files for each would take long.
    fn goes_on_alone(
        &mut self,
        number: usize,
        open: &mut [OpenFile],
    ) -> Result<bool, ModuleTreeError> {
        let walk = &mut self.walks[number];
        if !walk.is_first {
            return Ok(false);
        }
        let (file, steps) = (&mut open[walk.file], &mut self.steps[walk.file]);
        let gained =
            walk.expand_file(number, file, steps, &self.files, &self.rules, &self.names)?;
        let is_alone = gained.mounts.is_empty() && gained.names.is_empty();
        let waits = matches!(walk.wait, Some(Wait::Name { .. }));
        self.mounts.extend(gained.mounts);
        for name in gained.names {
            self.names.add(name);
        }
        Ok(is_alone && waits)
    }

    /// Starts a walk through the file of a `mod` line. Gives the line back if its file is not open.
    fn mount(&mut self, mut mount: Mount, open: &[OpenFile]) -> Option<Mount> {
        let is_open = |(path, _): &(PathBuf, Place)| self.files.contains_key(path);
        let Some(found) = mount.files.iter().position(is_open) else {
            return Some(mount);
        };
        let (path, place) = mount.files.swap_remove(found);
        let (file, says_macro_use) = self.files[&path];
        // A module that contains itself is an error in Rust.
        let mut above = mount.above.map(|(walk, _)| walk);
        let is_around = std::iter::from_fn(|| {
            let walk = &self.walks[above?];
            above = walk.above;
            Some(walk.file)
        })
        .any(|around| around == file);
        let number = self.walks.len();
        if let Some((above, line)) = mount.above {
            let keeps_macros = (mount.keeps_macros || says_macro_use) && !is_around;
            let waiting = &mut self.walks[above];
            if matches!(waiting.wait, Some(Wait::File(awaited)) if awaited == line) {
                waiting.wait = keeps_macros.then_some(Wait::Walk(number));
            }
        }
        if is_around {
            return None;
        }
        let steps = &mut self.steps[file];
        let left = steps.left.iter().rev().filter_map(|entry| match entry {
            Entry::Step(step) => Some(step),
            Entry::Call(_) => None,
        });
        let mut module = mount.module.clone();
        self.names.add(Named::module(module.clone()));
        let mut scope = mount.scope.clone();
        let mut around = Vec::new();
        let mut uses_in_text = HashSet::new();
        for step in steps.passed.iter().chain(left) {
            let names = names_of(step, &open[file], &module, mount.builds, true);
            for name in names.into_iter().filter(|(_, is_made)| !is_made) {
                self.names.add(name.0);
            }
            match step {
                // What a call makes cannot hide what is written: rustc refuses that.
                Step::Define(definition) if !definition.is_made() => {
                    scope = scope.with(definition.clone(), mount.builds, true);
                }
                Step::Enter(_) => around.push(scope.clone()),
                Step::Leave { keeps_macros } => {
                    let before = around.pop().expect("one `Enter` for each `Leave`");
                    if !keeps_macros {
                        scope = before;
                    }
                }
                Step::File {
                    keeps_macros,
                    builds,
                    ..
                } if *keeps_macros => {
                    scope = scope.with_unread(mount.builds.and(*builds));
                }
                Step::Use(line) => {
                    let names = names_in_text(line, &open[file], &scope, &module, mount.builds);
                    for (index, name) in names.into_iter().filter(|(_, name)| name.is_sure()) {
                        uses_in_text.insert(index);
                        self.names.add(name);
                    }
                }
                _ => {}
            }
            enter(&mut module, step, &open[file]);
        }
        self.walks.push(Walk {
            file,
            module: mount.module,
            uses_in_text,
            has_given_up: false,
            asked: Vec::new(),
            next: 0,
            is_first: !steps.has_walk,
            builds: mount.builds,
            scope: mount.scope,
            place,
            around: Vec::new(),
            above: mount.above.map(|(walk, _)| walk),
            wait: None,
            calls: Vec::new(),
            made: 0,
        });
        steps.has_walk = true;
        None
    }

    fn is_done(&self, walk: &Walk) -> bool {
        let steps = &self.steps[walk.file];
        steps.is_done && walk.wait.is_none() && walk.next == steps.passed.len()
    }

    /// Gives the macros at the end of each file that is done to the file that waits for them.
    fn pass_on_macros(&mut self) {
        for index in 0..self.walks.len() {
            if let Some(Wait::Walk(awaited)) = self.walks[index].wait
                && self.is_done(&self.walks[awaited])
            {
                self.walks[index].scope = self.walks[awaited].scope.clone();
                self.walks[index].wait = None;
            }
        }
    }

    /// Lets all first walks go on that can, each on its own. `false` if there are none.
    fn expand_files(&mut self, open: &mut [OpenFile]) -> Result<bool, ModuleTreeError> {
        let mut walks: Vec<_> = open.iter().map(|_| None).collect();
        for (number, walk) in self.walks.iter_mut().enumerate() {
            if walk.is_first && walk.wait.is_none() && !self.steps[walk.file].is_done {
                let file = walk.file;
                walks[file] = Some((number, walk));
            }
        }
        let work: Vec<_> = open.iter_mut().zip(&mut self.steps).zip(walks).collect();
        let (files, rules, names) = (&self.files, &self.rules, &self.names);
        let work = work.into_par_iter().filter_map(|((file, steps), walk)| {
            let (number, walk) = walk?;
            Some(walk.expand_file(number, file, steps, files, rules, names))
        });
        // In the order of the files, so that the result does not depend on the threads
        let work: Vec<Result<Gained, ModuleTreeError>> = work.collect();
        let has_work = !work.is_empty();
        for gained in work {
            let gained = gained?;
            self.mounts.extend(gained.mounts);
            for name in gained.names {
                self.names.add(name);
            }
        }
        Ok(has_work)
    }

    /// Lets all further walks go on that can. `false` if there are none.
    fn walk_again(&mut self, open: &mut [OpenFile]) -> Result<bool, ModuleTreeError> {
        let mut has_work = false;
        for (number, walk) in self.walks.iter_mut().enumerate() {
            let steps = &self.steps[walk.file];
            let is_ready = !walk.is_first && walk.wait.is_none() && steps.is_done;
            if !is_ready || walk.next == steps.passed.len() {
                continue;
            }
            has_work = true;
            let file = &mut open[walk.file];
            while walk.wait.is_none()
                && let Some(step) = steps.passed.get(walk.next)
            {
                if let Step::Called(lookup) = step {
                    let Some(meaning) = walk.meaning_here(lookup, &self.names) else {
                        break;
                    };
                    match meaning {
                        Meaning::Same { is_sure } => {
                            walk.enter_call(is_sure);
                            if !is_sure && file.outcome(lookup.call) == &CallOutcome::Expanded {
                                file.set_outcome(lookup.call, CallOutcome::ExpandedUnsure);
                            }
                        }
                        Meaning::Absent => {
                            walk.skip_call(&steps.passed);
                            continue;
                        }
                        Meaning::Other => {
                            for step in walk.skip_call(&steps.passed) {
                                if let Step::Called(lookup) = step {
                                    let outcome = CallOutcome::ExpandedForFirstMount;
                                    file.set_outcome(lookup.call, outcome);
                                }
                            }
                            continue;
                        }
                    }
                }
                let mut gained = Gained::default();
                walk.pass(
                    number,
                    step,
                    file,
                    &self.files,
                    &self.rules.folder,
                    &mut gained,
                )?;
                self.mounts.extend(gained.mounts);
                for name in gained.names {
                    self.names.add(name);
                }
            }
        }
        Ok(has_work)
    }

    /// Settles what can only be known once every file is read.
    pub(crate) fn finish(self, open: &mut [OpenFile]) {
        for walk in &self.walks {
            for (call, question, answer) in &walk.asked {
                let file = &mut open[walk.file];
                let found = self.names.find(question);
                let outcome = match (answer, &found) {
                    (None, Some(Meant::Macro { .. })) => CallOutcome::Gap(CallGap::Late),
                    (
                        Some(Meant::Macro { definition, .. }),
                        Some(Meant::Macro {
                            definition: now, ..
                        }),
                    ) if definition == now => continue,
                    (Some(Meant::Macro { .. }), _)
                        if file.outcome(*call) == &CallOutcome::Expanded =>
                    {
                        CallOutcome::ExpandedUnsure
                    }
                    _ => continue,
                };
                file.set_outcome(*call, outcome);
            }
        }
        for (file, steps) in open.iter_mut().zip(self.steps) {
            file.settle_places();
            let gap = match steps.has_walk {
                true => CallGap::Circular,
                false => CallGap::NotReached,
            };
            for entry in steps.left {
                if let Entry::Call(call) = entry {
                    file.set_outcome(call.index, CallOutcome::Gap(gap.clone()));
                }
            }
        }
    }
}

impl Walk {
    /// A name alone means the macro of the text above it first.
    fn in_text(&self, question: &Question) -> Option<Found<'_>> {
        match &question.path[..] {
            [name] => self.scope.find(name, question.builds),
            _ => None,
        }
    }

    /// What a macro path at this place means.
    fn look_up(&self, question: &Question, names: &Names) -> Option<Meant> {
        if let Some(found) = self.in_text(question) {
            return Some(Meant::Macro {
                definition: found.definition.clone(),
                is_sure: found.is_sure,
                home: self.module.target,
            });
        }
        names.find(question)
    }

    /// Whether the name has to be done without. If not, this waits for it.
    fn does_without(&mut self, question: &Question, names: &Names) -> bool {
        if std::mem::take(&mut self.has_given_up) {
            return true;
        }
        self.wait = Some(Wait::Name {
            known: names.version,
            has_fallback: names.fallback(question).is_some(),
        });
        false
    }

    /// What a call that the first walk has expanded means for this one. `None` if this has to wait.
    fn meaning_here(&mut self, lookup: &Lookup, names: &Names) -> Option<Meaning> {
        let builds = self.builds.and(lookup.builds);
        if self.builds.has_any() && !builds.has_any() {
            return Some(Meaning::Absent);
        }
        let question = Question {
            module: self.module.clone(),
            path: lookup.path.clone(),
            home: lookup.home,
            builds,
        };
        match self.look_up(&question, names) {
            Some(Meant::Macro {
                definition,
                is_sure,
                ..
            }) if definition == lookup.found => Some(Meaning::Same { is_sure }),
            Some(_) => Some(Meaning::Other),
            None => self
                .does_without(&question, names)
                .then_some(Meaning::Other),
        }
    }

    /// From here to its [`Step::Made`] is what a call makes.
    fn enter_call(&mut self, is_sure: bool) {
        self.calls
            .push(is_sure && self.calls.last() != Some(&false));
    }

    /// Passes a call and what it makes, which this walk does not have, and gives these steps.
    fn skip_call<'s>(&mut self, steps: &'s [Step]) -> &'s [Step] {
        let first = self.next;
        let mut open = 0;
        loop {
            match &steps[self.next] {
                Step::Called(_) => open += 1,
                Step::Made => open -= 1,
                _ => {}
            }
            self.next += 1;
            if open == 0 {
                return &steps[first..self.next];
            }
        }
    }

    /// Takes the steps up to the end of the file, or to one that has to wait.
    fn expand_file(
        &mut self,
        number: usize,
        file: &mut OpenFile,
        steps: &mut Steps,
        files: &Files,
        rules: &Rules,
        names: &Names,
    ) -> Result<Gained, ModuleTreeError> {
        let mut gained = Gained::default();
        while self.wait.is_none() {
            let Some(entry) = steps.left.pop() else {
                steps.is_done = true;
                file.settle_places();
                break;
            };
            let step = match entry {
                Entry::Step(step) => Some(step),
                Entry::Call(call) => {
                    let Some((question, meant)) = self.meaning_of(&call, file, names) else {
                        steps.left.push(Entry::Call(call));
                        break;
                    };
                    let step = self.call(call, question, meant, file, rules);
                    if step.is_some() {
                        steps.left.push(Entry::Step(Step::Made));
                    }
                    let first = steps.left.len();
                    steps.left.extend(file.take_entries());
                    steps.left[first..].reverse();
                    // Nothing keeps a position of `proc_macro2`, and its thread would keep the text.
                    proc_macro2::extra::invalidate_current_thread_spans();
                    step
                }
            };
            if let Some(step) = step {
                self.pass(number, &step, file, files, &rules.folder, &mut gained)?;
                steps.passed.push(step);
            }
        }
        Ok(gained)
    }

    /// Takes one step.
    fn pass(
        &mut self,
        number: usize,
        step: &Step,
        file: &OpenFile,
        files: &Files,
        folder: &Path,
        gained: &mut Gained,
    ) -> Result<(), ModuleTreeError> {
        let line = self.next;
        self.next += 1;
        let is_sure = self.calls.last() != Some(&false);
        let names = names_of(step, file, &self.module, self.builds, is_sure).into_iter();
        // Those that are written are known since the file was opened.
        let made = names.filter_map(|(name, is_made)| is_made.then_some(name));
        gained.names.extend(made);
        enter(&mut self.module, step, file);
        match step {
            Step::Define(definition) => {
                self.scope = self.scope.with(definition.clone(), self.builds, is_sure);
            }
            Step::Enter(entered) => {
                self.around.push((self.scope.clone(), self.place.clone()));
                if let Entered::Module(id) = entered {
                    self.place = self.place.of_inline(module_of(file, *id));
                }
            }
            Step::Use(line) => {
                let names = names_in_text(line, file, &self.scope, &self.module, self.builds);
                let names = names.into_iter();
                let new = names.filter(|(index, _)| !self.uses_in_text.contains(index));
                gained.names.extend(new.map(|(_, name)| name));
            }
            Step::Leave { keeps_macros } => {
                let around = self.around.pop();
                let (scope, place) = around.expect("one `Enter` for each `Leave`");
                self.place = place;
                if !keeps_macros {
                    self.scope = scope;
                }
            }
            Step::File {
                module,
                keeps_macros,
                builds,
            } => {
                if !self.is_first && self.builds.has_any() && !self.builds.and(*builds).has_any() {
                    return Ok(());
                }
                let module = module_of(file, *module);
                let mount = Mount {
                    files: self.place.files_of(module)?,
                    module: self.module.child(&module.name),
                    scope: self.scope.clone(),
                    builds: self.builds.and(*builds),
                    keeps_macros: *keeps_macros,
                    above: Some((number, line)),
                };
                let mut paths = mount.files.iter().map(|(path, _)| path);
                let is_open = paths.clone().any(|path| files.contains_key(path));
                // Another file can say `#![macro_use]` itself.
                let mut can_open = || paths.any(|path| path.starts_with(folder) && path.is_file());
                if *keeps_macros || is_open || can_open() {
                    self.wait = Some(Wait::File(line));
                }
                if *keeps_macros && !is_open {
                    // If the file does open, its macros replace this scope.
                    self.scope = self.scope.with_unread(mount.builds);
                }
                gained.mounts.push(mount);
            }
            Step::Called(_) => {}
            Step::Made => {
                self.calls.pop();
            }
        }
        Ok(())
    }

    /// What the macro of a call is, or why it is not known. `None` if this has to wait.
    fn meaning_of(
        &mut self,
        call: &Call,
        file: &OpenFile,
        names: &Names,
    ) -> Option<(Question, Result<Meant, CallGap>)> {
        let mut question = Question {
            module: self.module.clone(),
            path: file.state.code_graph.macro_calls[call.index].path.clone(),
            home: call.home,
            builds: self.builds.and(call.builds),
        };
        if let ([name], Source::Made(made)) = (&question.path[..], &call.source)
            && let Some(own) = made.own
        {
            let own = Question {
                path: vec!["crate".to_string(), name.clone()],
                home: Some(own),
                ..question.clone()
            };
            // The call can also be one from the argument.
            if names.find(&own).is_some() {
                question = own;
            }
        }
        let is_in_text = self.in_text(&question).is_some();
        let found = self.look_up(&question, names);
        if found.is_none() && !self.does_without(&question, names) {
            return None;
        }
        let meant = match found.clone().or_else(|| names.fallback(&question)) {
            Some(Meant::OtherPackage(package)) => Err(CallGap::OtherPackage(package)),
            Some(found) => Ok(found),
            None => Err(CallGap::NotFound),
        };
        if !is_in_text {
            self.asked.push((call.index, question.clone(), found));
        }
        Some((question, meant))
    }

    /// Expands a call, and gives the step that a further walk has to take for it.
    fn call(
        &mut self,
        call: Call,
        question: Question,
        meant: Result<Meant, CallGap>,
        file: &mut OpenFile,
        rules: &Rules,
    ) -> Option<Step> {
        let Call { index, builds, .. } = call;
        let expanded = meant.and_then(|meant| {
            let Meant::Macro {
                definition,
                is_sure,
                home,
            } = meant
            else {
                unreachable!("`meaning_of` gives only macros");
            };
            self.expand(call, &definition, home, file, rules)?;
            Ok((definition, is_sure))
        });
        let (found, is_sure) = match expanded {
            Ok(expanded) => expanded,
            Err(gap) => {
                file.set_outcome(index, CallOutcome::Gap(gap));
                return None;
            }
        };
        self.enter_call(is_sure);
        let outcome = match is_sure {
            true => CallOutcome::Expanded,
            false => CallOutcome::ExpandedUnsure,
        };
        file.set_outcome(index, outcome);
        Some(Step::Called(Lookup {
            call: index,
            path: question.path,
            home: question.home.filter(|home| *home != self.module.target),
            builds,
            found,
        }))
    }

    fn expand(
        &mut self,
        call: Call,
        definition: &Definition,
        home: Target,
        file: &mut OpenFile,
        rules: &Rules,
    ) -> Result<(), CallGap> {
        let recorded = &mut file.state.code_graph.macro_calls[call.index];
        let id = recorded.id;
        recorded.definition = Some(definition.id());
        let read = definition.rules(rules.edition);
        let read = read.map_err(|error| CallGap::Definition(error.clone()))?;
        let argument = call.source.tokens(call.argument);
        let argument = argument.map_err(|error| CallGap::Call(error.to_string()))?;
        let made = read.expand(&argument, PackageIndex(home as u16));
        let made = made.map_err(|error| CallGap::Call(error.to_string()))?;
        let (outer, outermost, level) = match call.source {
            Source::File(_) => {
                self.made = 0;
                (None, Arc::new(argument), 1)
            }
            Source::Made(outer) => {
                let (outermost, level) = (outer.outermost.clone(), outer.level + 1);
                (Some((outer, call.range)), outermost, level)
            }
        };
        self.made += made.len();
        if level > rules.deepest {
            return Err(CallGap::TooDeep(rules.deepest));
        }
        if self.made > LARGEST {
            return Err(CallGap::TooLarge(LARGEST));
        }
        let text = Arc::new(MadeText {
            call: id,
            tokens: made,
            own: definition.calls_own().then_some(home),
            outer,
            outermost,
            cfgs: call.site.own_cfgs,
            depth: call.site.scopes.len(),
            level,
        });
        file.state.source = Source::Made(text.clone());
        let place = MadePlace {
            owner: call.site.owner,
            in_extern_block: call.in_extern_block,
        };
        file.state.current_module_path = call.site.module_path;
        file.state.current_primary_defn_scope = call.site.scopes;
        file.state.current_scope_cfgs = call.site.scope_cfgs;
        file.state.restated.has_made = false;
        let visited = visit_made_items(file, text.tokens.text(), place, rules.package);
        file.release_text();
        visited.map_err(|error| CallGap::Items(error.to_string()))?;
        if file.state.restated.has_made {
            let made = text.tokens.text().to_string();
            file.state.code_graph.macro_calls[call.index].made_text = Some(made);
        }
        Ok(())
    }
}
