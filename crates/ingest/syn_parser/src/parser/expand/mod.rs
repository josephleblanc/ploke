//! Expands the macro calls in the place of items, so that the items they make are in the graph.
//!
//! Files are parsed alone and in parallel. Which macro a call means depends on the files that lead to its
//! file, so a file then stays open until its calls are done:
//!
//! - Inside a file, definitions, calls and `mod` lines are taken in the order of the text ([`Entry`]). So the
//!   macros in scope at a call are always known.
//! - Along a `mod` line, the scope there goes to the file of the module. With `#[macro_use]`, the file that
//!   has the line waits for the scope at the end of the other one.
//! - What a call makes is a text like that of a small file. It is visited where the call stands, so its items
//!   have the IDs that they would have if they were written there. Their number after equal ones follows
//!   those that are written, so no written item changes its ID.
//!
//! The design is `docs/active/agents/2026-12-27_project-survey/design-macros.md`.

use std::collections::HashMap;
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
use crate::discovery::CrateContext;
use crate::resolve::ModuleTreeError;
use crate::resolve::module_files::Place;
use crate::resolve::module_tree::PathNormalize as _;

mod scope;

pub(crate) use scope::{Definition, Scope};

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
#[derive(Debug)]
pub(crate) enum Entry {
    Define(Definition),
    Call(Call),
    /// Into `mod name { .. }`, or into the block of a const or static.
    Enter(Option<ModuleNodeId>),
    /// Out of it. `#[macro_use]` keeps its macros in scope.
    Leave {
        keeps_macros: bool,
    },
    /// `mod name;`
    File {
        module: ModuleNodeId,
        keeps_macros: bool,
    },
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
    pub(crate) argument: Range<usize>,
    pub(crate) in_extern_block: bool,
    pub(crate) site: Site,
    pub(crate) only_in_tests: bool,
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

/// The items that calls have word for word, by their place in the file.
#[derive(Default)]
pub(crate) struct Restated {
    /// Where each would be if the macro had made it.
    made: HashMap<FileSpan, ItemSpan>,
    /// Pieces that became more than one item. An edit would change all of them, so none of them is written.
    shared: HashMap<FileSpan, ItemSpan>,
}

impl Restated {
    pub(crate) fn span_of(&mut self, text: &MadeText, range: Range<usize>) -> ItemSpan {
        let made = ItemSpan::made_by(text.call, range.clone());
        let written = text.tokens.restated(range, &text.outermost);
        let Some(ItemSpan::Written(place)) = written.map(ItemSpan::in_file) else {
            return made;
        };
        match self.made.get(&place) {
            Some(first) => {
                self.shared.insert(place, *first);
                made
            }
            None => {
                self.made.insert(place, made);
                ItemSpan::Written(place)
            }
        }
    }
}

/// Where the work on the entries of a file stands.
struct Progress {
    /// The entries that are left, the next one last.
    entries: Vec<Entry>,
    scope: Scope,
    /// The macros in scope at the start of the file.
    outside: Scope,
    /// Where the files of the modules declared here are.
    place: Place,
    /// The scopes and places around this one.
    around: Vec<(Scope, Place)>,
    /// The files that a `#[macro_use] mod name;` can stand for. Their macros are needed to go on.
    awaited: Option<Vec<PathBuf>>,
    only_in_tests: bool,
    /// How many tokens the current call in the file has made.
    made: usize,
    /// What the calls mean that got their macro from outside of the file.
    from_outside: Vec<Lookup>,
    /// The macros in scope where other targets have a `mod` line for this file.
    other_scopes: Vec<Scope>,
}

struct Lookup {
    call: usize,
    name: String,
    only_in_tests: bool,
    found: Definition,
}

/// A `mod name;` that was passed: the files that it can stand for, and what goes with it.
struct Mount {
    files: Vec<(PathBuf, Place)>,
    scope: Scope,
    only_in_tests: bool,
}

/// The expansion of the calls in one package.
pub(crate) struct Expansion {
    edition: Edition,
    /// How many calls can be inside of each other.
    deepest: usize,
    roots: Vec<PathBuf>,
    /// The place of each file in the list of open files.
    files: HashMap<PathBuf, usize>,
    /// By file. `None` for a file that no `mod` line has led to.
    progress: Vec<Option<Progress>>,
    /// `mod` lines whose file is not known yet.
    mounts: Vec<Mount>,
}

impl Expansion {
    pub(crate) fn new(package: &CrateContext) -> Self {
        let roots = package.targets.iter();
        Self {
            edition: match package.edition {
                cargo_toml::Edition::E2015 => Edition::E2015,
                cargo_toml::Edition::E2018 => Edition::E2018,
                cargo_toml::Edition::E2021 => Edition::E2021,
                _ => Edition::E2024,
            },
            deepest: DEEPEST,
            roots: roots.map(|target| target.root.normalize()).collect(),
            files: HashMap::new(),
            progress: Vec::new(),
            mounts: Vec::new(),
        }
    }

    /// Expands what can be expanded with the files that are open. `open` only grows from call to call.
    pub(crate) fn advance(
        &mut self,
        package: &CrateContext,
        open: &mut [OpenFile],
    ) -> Result<(), ModuleTreeError> {
        for (index, file) in open.iter().enumerate().skip(self.progress.len()) {
            self.files.insert(file.path().normalize(), index);
            self.progress.push(None);
        }
        for root in std::mem::take(&mut self.roots) {
            let mount = Mount {
                files: vec![(root.clone(), Place::of_file(&root, None)?)],
                scope: Scope::default(),
                only_in_tests: false,
            };
            self.mounts.push(mount);
            // A file of two targets is expanded once. No target may lose an item, so the largest one counts.
            let limit = self
                .files
                .get(&root)
                .and_then(|index| open[*index].recursion_limit());
            self.deepest = self.deepest.max(limit.unwrap_or(0));
        }
        loop {
            let mounts = std::mem::take(&mut self.mounts);
            let left = mounts
                .into_iter()
                .filter_map(|mount| self.mount(mount, open));
            self.mounts = left.collect();
            self.pass_on_macros();
            let work: Vec<_> = open.iter_mut().zip(&mut self.progress).collect();
            let work = work.into_par_iter().filter_map(|(file, progress)| {
                let progress = progress.as_mut()?;
                let is_ready = progress.awaited.is_none() && !progress.entries.is_empty();
                is_ready.then(|| progress.go_on(file, self.edition, self.deepest, package))
            });
            // In the order of the files, so that the result does not depend on the threads
            let work: Vec<Result<Vec<Mount>, ModuleTreeError>> = work.collect();
            if work.is_empty() {
                return Ok(());
            }
            for mounts in work {
                self.mounts.extend(mounts?);
            }
        }
    }

    /// Lets one file go on without the macros of a file that does not exist or does not parse. `false` if
    /// none waits.
    pub(crate) fn give_up_waiting(&mut self) -> bool {
        let mut waiting = self.progress.iter_mut().flatten();
        let waiting = waiting.find(|progress| progress.awaited.is_some());
        waiting.is_some_and(|progress| progress.awaited.take().is_some())
    }

    /// Starts the file of a `mod` line. `None` if that is done, or the line if its file is not open.
    fn mount(&mut self, mount: Mount, open: &mut [OpenFile]) -> Option<Mount> {
        let known = |(path, _): &(PathBuf, Place)| self.files.contains_key(path);
        let Some(found) = mount.files.iter().position(known) else {
            return Some(mount);
        };
        let Mount {
            mut files,
            scope,
            only_in_tests,
        } = mount;
        let (path, place) = files.swap_remove(found);
        let index = self.files[&path];
        // A file can be mounted twice. As for the path of its module, the first one counts.
        if let Some(progress) = &mut self.progress[index] {
            progress.other_scopes.push(scope);
            return None;
        }
        let mut entries = open[index].take_entries();
        entries.reverse();
        self.progress[index] = Some(Progress {
            entries,
            outside: scope.clone(),
            scope,
            place,
            around: Vec::new(),
            awaited: None,
            only_in_tests,
            made: 0,
            from_outside: Vec::new(),
            other_scopes: Vec::new(),
        });
        None
    }

    /// Settles what can only be known once every call is done.
    pub(crate) fn finish(self, open: &mut [OpenFile]) {
        for (file, progress) in open.iter_mut().zip(self.progress) {
            match progress {
                Some(progress) => progress.compare_targets(file),
                None => {
                    for entry in file.take_entries() {
                        if let Entry::Call(call) = entry {
                            file.set_outcome(call.index, CallOutcome::Gap(CallGap::NotReached));
                        }
                    }
                }
            }
            let shared = std::mem::take(&mut file.state.restated.shared);
            if !shared.is_empty() {
                file.state.code_graph.for_each_span(|span| {
                    if let ItemSpan::Written(place) = span
                        && let Some(made) = shared.get(place)
                    {
                        *span = *made;
                    }
                });
            }
        }
    }

    /// Gives the macros of each file that is done to the file that waits for them.
    fn pass_on_macros(&mut self) {
        for index in 0..self.progress.len() {
            let awaited = |progress: &Progress| {
                let files = progress.awaited.iter().flatten();
                let mut files = files.filter_map(|path| self.files.get(path));
                let awaited = self.progress[*files.next()?].as_ref()?;
                let is_done = awaited.entries.is_empty() && awaited.awaited.is_none();
                is_done.then(|| awaited.scope.clone())
            };
            let scope = self.progress[index].as_ref().and_then(awaited);
            if let (Some(scope), Some(progress)) = (scope, &mut self.progress[index]) {
                progress.scope = scope;
                progress.awaited = None;
            }
        }
    }
}

impl Progress {
    /// Takes the entries up to the end of the file, or to a `#[macro_use] mod name;`.
    fn go_on(
        &mut self,
        file: &mut OpenFile,
        edition: Edition,
        deepest: usize,
        package: &CrateContext,
    ) -> Result<Vec<Mount>, ModuleTreeError> {
        let mut mounts = Vec::new();
        while let Some(entry) = self.entries.pop() {
            match entry {
                Entry::Define(definition) => self.scope = self.scope.with(definition),
                Entry::Enter(module) => {
                    self.around.push((self.scope.clone(), self.place.clone()));
                    if let Some(module) = module.and_then(|id| file.module(id)) {
                        self.place = self.place.of_inline(module);
                    }
                }
                Entry::Leave { keeps_macros } => {
                    let around = self.around.pop();
                    let (scope, place) = around.expect("one `Enter` for each `Leave`");
                    self.place = place;
                    if !keeps_macros {
                        self.scope = scope;
                    }
                }
                Entry::File {
                    module,
                    keeps_macros,
                } => {
                    let module = file.module(module).expect("the visitor has made it");
                    let files = self.place.files_of(module)?;
                    let paths = files.iter().map(|(path, _)| path.clone()).collect();
                    let only_in_tests = !package.cfg.includes_without_tests(&module.cfgs);
                    mounts.push(Mount {
                        files,
                        scope: self.scope.clone(),
                        only_in_tests: self.only_in_tests || only_in_tests,
                    });
                    if keeps_macros {
                        self.awaited = Some(paths);
                        break;
                    }
                }
                Entry::Call(call) => {
                    let index = call.index;
                    let outcome = match self.expand(call, file, edition, deepest, package) {
                        Ok(()) => CallOutcome::Expanded,
                        Err(gap) => CallOutcome::Gap(gap),
                    };
                    file.set_outcome(index, outcome);
                    let first = self.entries.len();
                    self.entries.extend(file.take_entries());
                    self.entries[first..].reverse();
                    // Nothing keeps a position of `proc_macro2`, and its thread would keep the text.
                    proc_macro2::extra::invalidate_current_thread_spans();
                }
            }
        }
        Ok(mounts)
    }

    fn compare_targets(&self, file: &mut OpenFile) {
        for lookup in &self.from_outside {
            let mut others = self.other_scopes.iter();
            let expanded = CallOutcome::Expanded;
            if file.state.code_graph.macro_calls[lookup.call].outcome == expanded
                && others.any(|scope| {
                    scope.find(&lookup.name, lookup.only_in_tests) != Some(&lookup.found)
                })
            {
                file.set_outcome(lookup.call, CallOutcome::ExpandedForFirstTarget);
            }
        }
    }

    fn expand(
        &mut self,
        call: Call,
        file: &mut OpenFile,
        edition: Edition,
        deepest: usize,
        package: &CrateContext,
    ) -> Result<(), CallGap> {
        let recorded = &file.state.code_graph.macro_calls[call.index];
        let id = recorded.id;
        let [name] = &recorded.path[..] else {
            return Err(CallGap::NotFound);
        };
        let only_in_tests = self.only_in_tests || call.only_in_tests;
        let definition = self.scope.find(name, only_in_tests);
        let definition = definition.ok_or(CallGap::NotFound)?;
        if self.outside.find(name, only_in_tests) == Some(definition) {
            self.from_outside.push(Lookup {
                call: call.index,
                name: name.clone(),
                only_in_tests,
                found: definition.clone(),
            });
        }
        let rules = definition.rules(edition);
        let rules = rules.map_err(|error| CallGap::Definition(error.clone()))?;
        let argument = call.source.tokens(call.argument);
        let argument = argument.map_err(|error| CallGap::Call(error.to_string()))?;
        let made = rules.expand(&argument);
        let made = made.map_err(|error| CallGap::Call(error.to_string()))?;
        let (outermost, level) = match &call.source {
            Source::File(_) => {
                self.made = 0;
                (Arc::new(argument), 1)
            }
            Source::Made(outer) => (outer.outermost.clone(), outer.level + 1),
        };
        self.made += made.len();
        if level > deepest {
            return Err(CallGap::TooDeep(deepest));
        }
        if self.made > LARGEST {
            return Err(CallGap::TooLarge(LARGEST));
        }
        let text = Arc::new(MadeText {
            call: id,
            tokens: made,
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
        visit_made_items(file, text.tokens.text(), place, package)
            .map_err(|error| CallGap::Items(error.to_string()))
    }
}
