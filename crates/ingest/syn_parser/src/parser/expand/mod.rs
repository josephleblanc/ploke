//! Expands the macro calls in the place of items, so that the items they make are in the graph.
//!
//! Files are parsed alone and in parallel. Which macro a call means depends on the files that lead to its
//! file, so a file then stays open until its calls are done:
//!
//! - Inside a file, definitions, calls and `mod` lines are taken in the order of the text ([`Step`]). So the
//!   macros in scope at a call are always known.
//! - Along a `mod` line, the scope there goes to the file of the module. With `#[macro_use]`, the file that
//!   has the line waits for the scope at the end of the other one.
//! - Several `mod` lines can lead to one file, mostly from several targets. Each gives a [`Walk`] with its own
//!   macros. The first one expands the calls, since the graph has each file once.
//! - What a call makes is a text like that of a small file. It is visited where the call stands, so its items
//!   have the IDs that they would have if they were written there. Their number after equal ones follows
//!   those that are written, so no written item changes its ID.
//!
//! The design is `docs/active/agents/2026-12-27_project-survey/design-macros.md`.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::convert::Infallible;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use ploke_mbe::{Edition, Tokens};
use rayon::prelude::*;

use super::nodes::{
    CallGap, CallOutcome, FileSpan, ItemSpan, MacroCallNodeId, MacroCallOwner, ModuleNodeId,
    PrimaryNodeId,
};
use super::visitor::{MadePlace, OpenFile, visit_made_items};
use crate::discovery::{CrateContext, TargetKind};
use crate::parser::graph::CodeGraph;
use crate::resolve::ModuleTreeError;
use crate::resolve::module_files::Place;
use crate::resolve::module_tree::PathNormalize as _;

mod scope;

use scope::Found;
pub(crate) use scope::{Builds, Definition, Scope};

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
    /// Into `mod name { .. }`, or into a block.
    Enter(Option<ModuleNodeId>),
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
    name: String,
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
    scope: Scope,
    builds: Builds,
    keeps_macros: bool,
    /// The walk that has passed the line, and which of its steps that was.
    above: Option<(usize, usize)>,
}

/// The files that are open, with their number and whether they say `#![macro_use]`.
type Files = HashMap<PathBuf, (usize, bool)>;

/// What is the same for all calls of the package.
struct Rules<'a> {
    edition: Edition,
    /// How many calls can be inside of each other.
    deepest: usize,
    package: &'a CrateContext,
}

/// The expansion of the calls in one package.
pub(crate) struct Expansion<'a> {
    rules: Rules<'a>,
    roots: Vec<(PathBuf, Builds)>,
    files: Files,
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
            },
            roots: roots.collect(),
            files: HashMap::new(),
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
        for (root, builds) in std::mem::take(&mut self.roots) {
            // A file of two targets is expanded once. No target may lose an item, so the largest one counts.
            let limit = self.files.get(&root);
            let limit = limit.and_then(|(index, _)| open[*index].recursion_limit());
            self.rules.deepest = self.rules.deepest.max(limit.unwrap_or(0));
            self.mounts.push(Mount {
                files: vec![(root.clone(), Place::of_file(&root, None)?)],
                scope: Scope::default(),
                builds,
                keeps_macros: false,
                above: None,
            });
        }
        loop {
            for mount in std::mem::take(&mut self.mounts) {
                let mount = self.mount(mount);
                self.mounts.extend(mount);
            }
            self.pass_on_macros();
            let has_expanded = self.expand_files(open)?;
            let has_walked = self.walk_again(open)?;
            if !has_expanded && !has_walked {
                return Ok(());
            }
        }
    }

    /// Lets the files go on that wait for one that does not exist or does not parse. A file that waits for
    /// one of these goes on later. `false` if none waits.
    pub(crate) fn give_up_waiting(&mut self) -> bool {
        let mut waiting: Vec<_> = self.walks.iter_mut().collect();
        waiting.retain(|walk| matches!(walk.wait, Some(Wait::File(_))));
        for walk in &mut waiting {
            walk.wait = None;
        }
        !waiting.is_empty()
    }

    /// Starts a walk through the file of a `mod` line. Gives the line back if its file is not open.
    fn mount(&mut self, mut mount: Mount) -> Option<Mount> {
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
        self.walks.push(Walk {
            file,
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
        let (files, rules) = (&self.files, &self.rules);
        let work = work.into_par_iter().filter_map(|((file, steps), walk)| {
            let (number, walk) = walk?;
            Some(walk.expand_file(number, file, steps, files, rules))
        });
        // In the order of the files, so that the result does not depend on the threads
        let work: Vec<Result<Vec<Mount>, ModuleTreeError>> = work.collect();
        let has_work = !work.is_empty();
        for mounts in work {
            self.mounts.extend(mounts?);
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
                    match walk.meaning_here(lookup) {
                        Meaning::Same { is_sure: true } => {}
                        Meaning::Same { is_sure: false } => {
                            if file.outcome(lookup.call) == &CallOutcome::Expanded {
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
                let mount = walk.pass(number, step, file, &self.files, self.rules.package)?;
                self.mounts.extend(mount);
            }
        }
        Ok(has_work)
    }

    /// Settles what can only be known once every file is read.
    pub(crate) fn finish(self, open: &mut [OpenFile]) {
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
    /// What a call that the first walk has expanded means for this one.
    fn meaning_here(&self, lookup: &Lookup) -> Meaning {
        let builds = self.builds.and(lookup.builds);
        if self.builds.has_any() && !builds.has_any() {
            return Meaning::Absent;
        }
        match self.scope.find(&lookup.name, builds) {
            Some(found) if *found.definition == lookup.found => Meaning::Same {
                is_sure: found.is_sure,
            },
            _ => Meaning::Other,
        }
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
    ) -> Result<Vec<Mount>, ModuleTreeError> {
        let mut mounts = Vec::new();
        while self.wait.is_none() {
            let Some(entry) = steps.left.pop() else {
                steps.is_done = true;
                file.settle_places();
                break;
            };
            let step = match entry {
                Entry::Step(step) => Some(step),
                Entry::Call(call) => {
                    let step = self.call(call, file, rules);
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
                mounts.extend(self.pass(number, &step, file, files, rules.package)?);
                steps.passed.push(step);
            }
        }
        Ok(mounts)
    }

    /// Takes one step.
    fn pass(
        &mut self,
        number: usize,
        step: &Step,
        file: &OpenFile,
        files: &Files,
        package: &CrateContext,
    ) -> Result<Option<Mount>, ModuleTreeError> {
        let line = self.next;
        self.next += 1;
        match step {
            Step::Define(definition) => {
                let is_sure = self.calls.last() != Some(&false);
                self.scope = self.scope.with(definition.clone(), self.builds, is_sure);
            }
            Step::Enter(module) => {
                self.around.push((self.scope.clone(), self.place.clone()));
                if let Some(module) = module.and_then(|id| file.module(id)) {
                    self.place = self.place.of_inline(module);
                }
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
                    return Ok(None);
                }
                let module = file.module(*module).expect("the visitor has made it");
                let mount = Mount {
                    files: self.place.files_of(module)?,
                    scope: self.scope.clone(),
                    builds: self.builds.and(*builds),
                    keeps_macros: *keeps_macros,
                    above: Some((number, line)),
                };
                let mut paths = mount.files.iter().map(|(path, _)| path);
                let is_open = paths.clone().any(|path| files.contains_key(path));
                // Another file can say `#![macro_use]` itself.
                let root = package.root_path.normalize();
                let mut can_open = || paths.any(|path| path.starts_with(&root) && path.is_file());
                if *keeps_macros || is_open || can_open() {
                    self.wait = Some(Wait::File(line));
                }
                if *keeps_macros && !is_open {
                    // If the file does open, its macros replace this scope.
                    self.scope = self.scope.with_unread(mount.builds);
                }
                return Ok(Some(mount));
            }
            Step::Called(lookup) => {
                let found = self
                    .scope
                    .find(&lookup.name, self.builds.and(lookup.builds));
                let is_sure = found.is_some_and(|found| found.is_sure);
                self.calls
                    .push(is_sure && self.calls.last() != Some(&false));
            }
            Step::Made => {
                self.calls.pop();
            }
        }
        Ok(None)
    }

    /// Expands a call, and gives the step that a further walk has to take for it.
    fn call(&mut self, call: Call, file: &mut OpenFile, rules: &Rules) -> Option<Step> {
        let Call { index, builds, .. } = call;
        let path = &file.state.code_graph.macro_calls[index].path;
        let found = match &path[..] {
            [name] => self.scope.find(name, self.builds.and(builds)),
            _ => None,
        };
        let outcome = match found {
            // It may define a macro, but no call can mean that if the name has a definition above: rustc
            // refuses it as ambiguous (E0659).
            None => CallOutcome::Gap(CallGap::NotFound),
            Some(Found {
                definition,
                is_sure,
            }) => {
                let definition = definition.clone();
                let name = path[0].clone();
                if let Err(gap) = self.expand(call, &definition, file, rules) {
                    file.set_outcome(index, CallOutcome::Gap(gap));
                    return None;
                }
                let outcome = match is_sure {
                    true => CallOutcome::Expanded,
                    false => CallOutcome::ExpandedUnsure,
                };
                file.set_outcome(index, outcome);
                return Some(Step::Called(Lookup {
                    call: index,
                    name,
                    builds,
                    found: definition,
                }));
            }
        };
        file.set_outcome(index, outcome);
        None
    }

    fn expand(
        &mut self,
        call: Call,
        definition: &Definition,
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
        let made = read.expand(&argument);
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
