//! Expands the macro calls in the code of functions, consts and statics.
//!
//! They define nothing for code outside, so nothing waits for them, and they are expanded once all names of the
//! package are known. What a call makes goes into the tree of the code: see [`Lowering::put`].
//!
//! A name is looked up as in rustc: the `macro_rules!` above it, first in the code and then around it, the imports of
//! the blocks around it, the module, and the standard library. If a file belongs to several targets, all of them have
//! to give the same macro. Everything else is told as [`NotExpanded`].
//!
//! The design is `docs/active/agents/2026-12-27_project-survey/design-body-macros.md`.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::sync::Arc;

use ploke_mbe::{
    Built, Builtin, Context, Edition, ExpandError, PackageIndex, Rules, StandardCrate,
    StandardMacro, StandardRules, Tokens, Toolchain,
};
use rayon::prelude::*;

use super::names::{
    Answer, BuiltIn, Elsewhere, Home, Meant, Module, NameKind, Names, Question, is_standard, plain,
};
use super::packages::{Needed, Packages};
use super::scope::{Builds, Definition, Scope, before};
use super::words::words;
use super::{Expansion, LARGEST, OpenFile, Source, edition_of, select};
use crate::discovery::CrateContext;
use crate::parser::bodies::BodyOwnerId;
use crate::parser::code::lower::{
    BlockImport, EXTERN_CRATE, Link, LinkKind, Lowering, Mark, OpenCall, OpenCode, OpenMakers,
};
use crate::parser::code::{
    Brings, Code, DOLLAR_CRATE, FirstToken, Front, ItemKind, MacroRulesId, NotExpanded,
};
use crate::parser::graph::CodeGraph;
use crate::parser::nodes::{Attribute, ImportNode, PrimaryNodeId};
use crate::parser::visitor::cfg_evaluator::ActiveCfg;
use crate::parser::visitor::with_texts;

mod makers;
use makers::InText;

/// Code with macro calls in it.
#[derive(Debug)]
pub(crate) struct OpenBody {
    /// Its place in `CodeGraph::codes`.
    pub(crate) index: usize,
    pub(crate) source: Source,
    /// Where the piece that was parsed starts in it. All places in `open` count from there.
    pub(crate) text_start: usize,
    /// Where the owner starts in that piece.
    pub(crate) start: usize,
    pub(in crate::parser) open: OpenCode,
    /// The conditions around the owner.
    pub(crate) cfgs: Vec<String>,
}

/// Where a walk has found some code.
#[derive(Clone)]
pub(super) struct Here {
    pub(super) module: Module,
    pub(super) scope: Scope,
    /// Those that have the file.
    pub(super) builds: Builds,
}

/// Why a call is not expanded now.
enum Stop {
    Not(NotExpanded),
    /// These have to be read first.
    Needs(Vec<Needed>),
}

impl From<NotExpanded> for Stop {
    fn from(why: NotExpanded) -> Self {
        Self::Not(why)
    }
}

/// What a name means in all targets.
#[derive(PartialEq)]
enum Meaning {
    Macro {
        definition: Definition,
        is_sure: bool,
        home: PackageIndex,
    },
    Standard(StandardCrate, String),
    Select,
    Not(NotExpanded),
}

/// A macro that can be expanded.
enum Found {
    Own(MacroRulesId),
    Rules {
        definition: Definition,
        home: PackageIndex,
        edition: Edition,
    },
    Standard(&'static StandardRules),
    Builtin(ploke_mbe::Builtin),
    Select,
}

/// A text with calls.
enum Text<'a> {
    /// That of the code.
    Read(&'a OpenBody),
    Made(Arc<Tokens>),
}

impl Text<'_> {
    /// What stands in brackets, as a macro takes it.
    fn tokens(&self, bytes: Range<usize>) -> Option<Tokens> {
        match self {
            Self::Made(tokens) => Some(tokens.part(bytes).with_crate_names(|_| None)),
            Self::Read(body) => {
                let bytes = bytes.start + body.text_start..bytes.end + body.text_start;
                match &body.source {
                    Source::File(text) => Tokens::lex(text, bytes).ok(),
                    Source::Made(made) => {
                        let part = made.tokens.part_from_here(bytes);
                        Some(part.with_crate_names(|_| None))
                    }
                }
            }
        }
    }

    fn has_word(&self, bytes: &Range<usize>, name: &str) -> bool {
        let text = match self {
            Self::Made(tokens) => &tokens.text()[bytes.clone()],
            Self::Read(body) => body
                .source
                .text(bytes.start + body.text_start..bytes.end + body.text_start),
        };
        words(text).any(|word| word.text == name)
    }

    /// The crate that `$crate` means, if it starts here.
    fn crate_at(&self, byte: usize) -> Option<PackageIndex> {
        match self {
            Self::Made(tokens) => tokens.crate_at(byte),
            Self::Read(body) => match &body.source {
                Source::File(_) => None,
                Source::Made(made) => made.tokens.crate_at(byte + body.text_start),
            },
        }
    }

    fn context_at(&self, byte: usize) -> Context {
        match self {
            Self::Made(tokens) => tokens.context_at(byte),
            Self::Read(body) => match &body.source {
                Source::File(_) => Context::ROOT,
                Source::Made(made) => made.tokens.context_at(byte + body.text_start),
            },
        }
    }
}

/// A `macro_rules!` in the code.
struct OwnRules {
    /// Its place in [`State::texts`], and the bytes in it.
    text: usize,
    rules: Range<usize>,
    edition: Edition,
}

/// What is known so far of the code.
struct State<'a> {
    texts: Vec<Text<'a>>,
    rules: HashMap<MacroRulesId, OwnRules>,
    read: HashMap<MacroRulesId, Option<Arc<Rules>>>,
    /// The place after what each call has made, by its number.
    ends: HashMap<usize, Link>,
    /// The arguments of the calls that are not expanded.
    failed: HashMap<usize, (usize, Range<usize>)>,
    /// Each with the number of its text.
    makers: Vec<(usize, OpenMakers)>,
    undecided: Vec<String>,
    /// What has to be read before this code can be expanded.
    needed: Vec<Needed>,
}

struct Next {
    call: OpenCall,
    /// Its place in [`State::texts`].
    text: usize,
    /// How many calls this one is inside of, and itself.
    level: usize,
}

/// The expansion of the calls in one piece of code.
struct Body<'a> {
    names: &'a Names,
    packages: &'a Packages,
    package: &'a CrateContext,
    body: &'a OpenBody,
    /// At least one.
    here: Vec<(&'a Here, Builds)>,
    edition: Edition,
    active_cfg: &'a ActiveCfg,
    deepest: usize,
}

type Expanded = (Code, Vec<String>);

impl Expansion<'_> {
    /// Expands the calls in the code of all files.
    pub(super) fn expand_bodies(&mut self, open: &mut [OpenFile]) {
        let mut work: BTreeMap<(usize, usize), (Arc<OpenBody>, Vec<Here>)> = BTreeMap::new();
        for walk in &mut self.walks {
            for (body, here) in std::mem::take(&mut walk.bodies) {
                let key = (walk.file, body.index);
                let (_, all) = work.entry(key).or_insert_with(|| (body, Vec::new()));
                all.push(here);
            }
        }
        let cfgs: Vec<_> = open
            .par_iter()
            .map(|file| conditions(&file.state.code_graph))
            .collect();
        while !work.is_empty() {
            let expanded = work.par_iter().filter_map(|(key, (body, here))| {
                let file = &open[key.0];
                let code = &file.state.code_graph.codes[body.index];
                // Code of edition 2015 is dropped if a word in it is one of a later edition
                if code.macro_calls.iter().next().is_none() && body.open.makers.is_empty() {
                    return None;
                }
                let known = cfgs[key.0].get(&code.owner);
                let (own, is_test) = known.map_or((&[][..], false), |(own, is)| (own, *is));
                let conditions = [&body.cfgs[..], own].concat();
                let mut builds = file.state.active_cfg.builds(&conditions);
                builds.normal &= !is_test;
                let expansion = Body {
                    names: &self.names,
                    packages: self.rules.packages,
                    package: self.rules.package,
                    body,
                    here: here_in(here, builds),
                    edition: edition_of(file.edition),
                    active_cfg: &file.state.active_cfg,
                    deepest: self.rules.deepest,
                };
                Some((*key, with_texts(|| expansion.expand(code))))
            });
            let expanded: Vec<_> = expanded.collect();
            let mut needed = Vec::new();
            let mut left = Vec::new();
            for (key, result) in expanded {
                match result {
                    Ok((code, undecided)) => {
                        let file = &mut open[key.0];
                        file.state.code_graph.codes[key.1] = code.into();
                        file.add_undecided(undecided);
                    }
                    Err(more) => {
                        needed.extend(more);
                        left.push(key);
                    }
                }
            }
            work.retain(|key, _| left.contains(key));
            self.read(needed);
        }
        for file in open {
            name_others(&mut file.state.code_graph);
        }
    }
}

/// Notes in each block with nodes what it has without one: see [`CodeBlock::others`].
fn name_others(graph: &mut CodeGraph) {
    if graph.code_blocks.is_empty() {
        return;
    }
    let imports = graph.use_statements.iter().map(|one| (one.id, one));
    let imports: HashMap<_, _> = imports.collect();
    let codes = graph.codes.iter().map(|code| (code.owner, &**code));
    let codes: HashMap<_, _> = codes.collect();
    for own in &mut graph.code_blocks {
        let Some(code) = codes.get(&own.key.owner) else {
            continue;
        };
        own.in_one = !code.in_one.is_empty();
        let mut blocks = code.blocks.iter().map(|(_, block)| block);
        let Some(block) = blocks.find(|block| block.number == Some(own.key.number)) else {
            continue;
        };
        let written = own.items.iter().filter_map(|item| match item {
            PrimaryNodeId::Import(id) => imports.get(id),
            _ => None,
        });
        let (globs, written): (Vec<_>, Vec<_>) = written.partition(|one| one.is_glob);
        let mut names = block.made_names.to_vec();
        let mut all_globs = 0;
        for item in &block.items {
            match &item.kind {
                ItemKind::InGraph { .. } => {}
                ItemKind::Foreign(all) => names.extend(all.iter().flatten()),
                // `macro name { .. }`: nobody outside of it sees the names that it writes (`Transparency::Opaque` of rustc).
                ItemKind::Unread if item.name.is_some() => names.extend(item.name),
                ItemKind::Unread => own.has_unread = true,
                _ => names.extend(item.name),
            }
        }
        for import in &block.imports {
            match import.brings {
                Brings::Name(name) | Brings::OnlyType(name) => {
                    let is_same = |one: &&&ImportNode| one.visible_name == code.text(name);
                    if written.iter().find(is_same).is_none() {
                        names.push(name);
                    }
                }
                Brings::Nameless => {}
                Brings::All => all_globs += 1,
            }
        }
        own.has_unread |= all_globs > globs.len();
        own.others = names
            .iter()
            .map(|name| code.text(*name).to_string())
            .collect();
    }
}

/// The places whose targets have the code. If none has it, it sees everything.
fn here_in(all: &[Here], own: Builds) -> Vec<(&Here, Builds)> {
    let all = all.iter().map(|here| (here, own.and(here.builds)));
    let all: Vec<_> = all.collect();
    let some: Vec<_> = all
        .iter()
        .filter(|(_, own)| own.has_any())
        .copied()
        .collect();
    match some.is_empty() {
        true => all,
        false => some,
    }
}

/// The conditions on each item that can have code, and whether only tests have it. Those without any are left out.
fn conditions(graph: &CodeGraph) -> HashMap<BodyOwnerId, (Vec<String>, bool)> {
    let is_test = |attributes: &[Attribute]| attributes.iter().any(|one| one.name == "test");
    let methods = graph.impls.iter().flat_map(|one| &one.methods);
    let methods = methods.chain(graph.traits.iter().flat_map(|one| &one.methods));
    let consts = graph.impls.iter().flat_map(|one| &one.assoc_consts);
    let consts = consts.chain(graph.traits.iter().flat_map(|one| &one.assoc_consts));

    let functions = graph.functions.iter();
    let all = functions.map(|one| (one.id.into(), &one.cfgs, is_test(&one.attributes)));
    let all = all
        .chain(methods.map(|one| (one.id.into(), &one.cfgs, false)))
        .chain(consts.map(|one| (one.id.into(), &one.cfgs, false)))
        .chain(
            graph
                .consts
                .iter()
                .map(|one| (one.id.into(), &one.cfgs, false)),
        )
        .chain(
            graph
                .statics
                .iter()
                .map(|one| (one.id.into(), &one.cfgs, false)),
        )
        .chain(
            graph
                .macros
                .iter()
                .map(|one| (one.macro_id().into(), &one.cfgs, false)),
        );
    let all = all.filter(|(_, cfgs, is_test)| *is_test || !cfgs.is_empty());
    all.map(|(id, cfgs, is_test)| (id, (cfgs.clone(), is_test)))
        .collect()
}

impl<'a> Body<'a> {
    fn expand(&self, code: &Code) -> Result<Expanded, Vec<Needed>> {
        let mut lowering = Lowering::resume(
            code.clone(),
            &self.body.open,
            (self.active_cfg, self.edition == Edition::E2015),
        );
        let mut state = State {
            texts: Vec::new(),
            rules: HashMap::new(),
            read: HashMap::new(),
            ends: HashMap::new(),
            failed: HashMap::new(),
            makers: Vec::new(),
            undecided: Vec::new(),
            needed: Vec::new(),
        };
        let mut left = Vec::new();
        let open = self.body.open.clone();
        self.add(
            Text::Read(self.body),
            open,
            0,
            &lowering,
            (&mut state, &mut left),
        );

        let mut made = 0;
        while let Some(next) = left.pop() {
            if next.level == 1 {
                made = 0;
            }
            match self.call(&next, &mut lowering, &mut state, &mut made) {
                Ok(None) => {}
                Ok(Some(tokens)) => {
                    let open = lowering.take_open();
                    let text = Text::Made(tokens);
                    self.add(text, open, next.level, &lowering, (&mut state, &mut left));
                }
                Err(stop) => {
                    let why = match stop {
                        Stop::Not(why) => why,
                        // All is done again then
                        Stop::Needs(more) => {
                            state.needed.extend(more);
                            NotExpanded::Package
                        }
                    };
                    lowering.put_nothing(&next.call, why);
                    let argument = (next.text, next.call.argument.clone());
                    state.failed.insert(next.call.number, argument);
                }
            }
        }
        // Each call that is expanded can have brought names, and it can be one of them
        for (text, makers) in std::mem::take(&mut state.makers) {
            let place = InText {
                text: &state.texts[text],
                lowering: &lowering,
                state: &state,
            };
            match self.harmless(&makers, &place) {
                Ok(all) => all
                    .into_iter()
                    .for_each(|(one, is_known)| lowering.is_harmless(one, is_known)),
                Err(more) => state.needed.extend(more),
            }
        }
        match state.needed.is_empty() {
            true => Ok((lowering.close(), state.undecided)),
            false => Err(state.needed),
        }
    }

    /// Adds a text whose calls come next.
    fn add(
        &self,
        text: Text<'a>,
        open: OpenCode,
        level: usize,
        lowering: &Lowering,
        (state, left): (&mut State<'a>, &mut Vec<Next>),
    ) {
        let number = state.texts.len();
        for (id, rules) in open.rules {
            let edition = self.edition_at(&text, before(&rules), lowering);
            let own = OwnRules {
                text: number,
                rules,
                edition,
            };
            state.rules.insert(id, own);
        }
        let makers = open.makers.into_iter().map(|makers| (number, makers));
        state.makers.extend(makers);
        let calls = open.calls.into_iter().rev();
        left.extend(calls.map(|call| Next {
            call,
            text: number,
            level: level + 1,
        }));
        state.texts.push(text);
    }

    /// That of who has written the word.
    fn edition_at(&self, text: &Text, byte: usize, lowering: &Lowering) -> Edition {
        let mark = lowering.mark(text.context_at(byte));
        mark.map_or(self.edition, |mark| mark.edition)
    }

    /// The crate of the code, for all targets.
    fn home(&self) -> PackageIndex {
        self.names.home(self.here[0].0.module.target).into()
    }

    /// Expands one call. Gives what it makes, if that is more than a value.
    fn call(
        &self,
        next: &Next,
        lowering: &mut Lowering,
        state: &mut State<'a>,
        made: &mut usize,
    ) -> Result<Option<Arc<Tokens>>, Stop> {
        if next.level > self.deepest {
            return Err(NotExpanded::TooLarge.into());
        }
        let (call, text) = (&next.call, &state.texts[next.text]);
        let edition = self.edition_at(text, call.path_start, lowering);
        let name = Name {
            path: &call.path,
            home: text.crate_at(call.path_start),
            edition,
            here: call.here,
        };
        let found = self.look_up(&name, lowering.links(), state)?;
        if !state.needed.is_empty() {
            // All is done again: from here on only what else has to be read counts
            return Err(NotExpanded::Package.into());
        }
        let argument = text
            .tokens(call.argument.clone())
            .ok_or(NotExpanded::Call)?;
        let id = lowering.id_of(call);
        let mark = |definition, edition| {
            move |inside| Mark {
                call: id,
                definition,
                home: None,
                inside,
                edition,
            }
        };
        let tokens = match found {
            Found::Own(definition) => {
                let edition = state.rules[&definition].edition;
                let rules = self
                    .own_rules(definition, state)
                    .ok_or(NotExpanded::Definition)?;
                let mark = mark(Some(definition), edition);
                let mut fresh = |inside| lowering.context(mark(inside));
                rules.expand_in(&argument, self.home(), &mut fresh)
            }
            Found::Rules {
                definition,
                home,
                edition,
            } => {
                let mark = mark(None, edition);
                let own = Some(definition.id());
                let rules = definition.rules(edition);
                let rules = rules.map_err(|_| NotExpanded::Definition)?;
                rules.expand_in(&argument, home, &mut |inside| {
                    let mark = mark(inside);
                    lowering.context(Mark { home: own, ..mark })
                })
            }
            Found::Standard(standard) => {
                let edition = match standard.keeps_edition {
                    true => edition,
                    false => Edition::E2024,
                };
                let mark = mark(None, edition);
                let mut fresh = |inside| lowering.context(mark(inside));
                let home = standard.package.index();
                standard.rules.expand_in(&argument, home, &mut fresh)
            }
            Found::Builtin(builtin) => {
                let mark = mark(None, Edition::E2024);
                let lowering_now = RefCell::new(&mut *lowering);
                let mut fresh = |inside| lowering_now.borrow_mut().context(mark(inside));
                let text = |tokens: &Tokens| {
                    let lowering = lowering_now.borrow();
                    self.text_of(tokens, call.here, &**lowering, state, next.level)
                };
                let is_format = |tokens: &Tokens| {
                    let lowering = lowering_now.borrow();
                    self.is_format(tokens, call.here, &**lowering, state)
                };
                match builtin.expand(&argument, &mut (text, is_format), &mut fresh) {
                    Ok(Built::Tokens(tokens)) => Ok(tokens),
                    Ok(Built::Value(value)) => {
                        lowering.put_value(call, value)?;
                        state.ends.insert(call.number, call.here);
                        return Ok(None);
                    }
                    Err(error) => Err(error),
                }
            }
            Found::Select => {
                let builds = self.here[0].1.shown();
                if self.here.iter().any(|(_, own)| own.shown() != builds) {
                    return Err(NotExpanded::Unsure.into());
                }
                let path = call.path.join("::");
                let selected = select::select(&argument, builds, self.active_cfg, &path);
                let selected = selected.map_err(|_| NotExpanded::Call)?;
                state.undecided.extend(selected.undecided);
                lowering.leave_out(call, selected.left_out, selected.is_open);
                Ok(selected.tokens)
            }
        };
        let tokens = tokens.map_err(|_: ExpandError| NotExpanded::Call)?;
        *made += tokens.len();
        if *made > LARGEST {
            return Err(NotExpanded::TooLarge.into());
        }
        let here = self.home();
        let tokens = tokens.with_crate_names(|package| {
            let other = (package != here).then_some(package)?;
            Some(match StandardCrate::from_index(other) {
                Some(standard) => standard.name().to_string(),
                None => self.names.crate_name(Home::from(other), self.packages),
            })
        });
        let tokens = Arc::new(tokens);
        let start = self.body.text_start + self.body.start;
        let end = lowering.put(call, tokens.clone(), start)?;
        state.ends.insert(call.number, end);
        Ok(Some(tokens))
    }

    /// The text that a call makes, for a macro that needs it. `None` if it is not known.
    fn text_of(
        &self,
        tokens: &Tokens,
        here: Link,
        lowering: &Lowering,
        state: &State<'a>,
        level: usize,
    ) -> Option<String> {
        if level > self.deepest {
            return None;
        }
        if let Ok(text) = syn::parse_str::<syn::LitStr>(tokens.text()) {
            return Some(text.value());
        }
        let (found, argument) = self.called(tokens, here, lowering, state)?;
        let made = match found {
            Found::Standard(standard) => standard
                .rules
                .expand(&argument, standard.package.index())
                .ok()?,
            Found::Rules {
                definition,
                home,
                edition,
            } => {
                let rules = definition.rules(edition).ok()?;
                rules.expand(&argument, home).ok()?
            }
            Found::Builtin(builtin) => {
                let text = |tokens: &Tokens| self.text_of(tokens, here, lowering, state, level + 1);
                let is_format = |tokens: &Tokens| self.is_format(tokens, here, lowering, state);
                match builtin
                    .expand(&argument, &mut (text, is_format), &mut |context| context)
                    .ok()?
                {
                    Built::Tokens(tokens) => tokens,
                    Built::Value(_) => return None,
                }
            }
            Found::Own(_) | Found::Select => return None,
        };
        self.text_of(&made, here, lowering, state, level + 1)
    }

    /// Whether `tokens`, a macro call, is one of `format_args!`.
    fn is_format(
        &self,
        tokens: &Tokens,
        here: Link,
        lowering: &Lowering,
        state: &State<'a>,
    ) -> bool {
        let called = self.called(tokens, here, lowering, state);
        matches!(
            called,
            Some((
                Found::Builtin(Builtin::FormatArgs | Builtin::FormatArgsLine),
                _
            ))
        )
    }

    /// The macro that `tokens` call, and the argument.
    fn called(
        &self,
        tokens: &Tokens,
        here: Link,
        lowering: &Lowering,
        state: &State<'a>,
    ) -> Option<(Found, Tokens)> {
        let own: syn::Macro = syn::parse_str(tokens.text()).ok()?;
        let context = tokens.context_at(0);
        let edition = lowering
            .mark(context)
            .map_or(self.edition, |mark| mark.edition);
        let front = Front::read(own.path.leading_colon.map(|_| FirstToken {
            // See `Lowering::macro_path`
            is_crate: false,
            is_2015: edition == Edition::E2015,
            in_2015: self.edition == Edition::E2015,
        }));
        let names = own.path.segments.iter().map(|one| one.ident.to_string());
        let path: Vec<String> = front.words().into_iter().chain(names).collect();
        let name = Name {
            path: &path,
            home: tokens.crate_at(0),
            edition,
            here,
        };
        let argument = tokens.part(crate::parser::visitor::inside(&own.delimiter));
        let found = self.look_up(&name, lowering.links(), state).ok()?;
        Some((found, argument))
    }

    fn own_rules(&self, id: MacroRulesId, state: &mut State<'a>) -> Option<Arc<Rules>> {
        if let Some(known) = state.read.get(&id) {
            return known.clone();
        }
        let own = &state.rules[&id];
        let tokens = state.texts[own.text].tokens(own.rules.clone());
        let rules = tokens.and_then(|tokens| {
            let rules = Rules::for_toolchain(tokens, own.edition, Toolchain::Stable);
            Some(Arc::new(rules.ok()?))
        });
        state.read.insert(id, rules.clone());
        rules
    }

    // ---- What a name means ----

    fn look_up(
        &self,
        name: &Name,
        links: &[(LinkKind, Link)],
        state: &State<'a>,
    ) -> Result<Found, Stop> {
        let last = plain(name.path.last().expect("a path has a name"));
        if let Some(standard) = name.home.and_then(StandardCrate::from_index) {
            return self.standard(standard, last, name.edition);
        }
        let is_alone = name.path.len() == 1 && name.home.is_none();
        if is_alone {
            if let Some(id) = above(last, name.here, links, state)? {
                return Ok(Found::Own(id));
            }
            let around = self.agreed(|here, builds| {
                let found = here.scope.find(last, builds);
                Ok(found.map(|found| match found.definition.is_built_in() {
                    // Its rules in the source of the standard library are not what it makes.
                    true => Meaning::Standard(StandardCrate::Core, last.to_string()),
                    false => Meaning::Macro {
                        definition: found.definition.clone(),
                        is_sure: found.is_sure,
                        home: self.home(),
                    },
                }))
            })?;
            if let Some(found) = around {
                return self.found(found, name.edition);
            }
            if (self.here.iter()).any(|(here, builds)| here.scope.is_open(last, *builds)) {
                return Err(NotExpanded::Unsure.into());
            }
        }
        let found = match name.home {
            Some(_) => self.at_path(name.path, name.home)?,
            None => {
                let at_path = |path: &[String], home| self.at_path(path, home);
                match self.in_blocks(
                    (name.path, NameKind::Bang),
                    name.here,
                    links,
                    &mut Vec::new(),
                    &at_path,
                )? {
                    Some(found) => Some(found),
                    None => at_path(name.path, None)?,
                }
            }
        };
        match found {
            Some(found) => self.found(found, name.edition),
            None if is_alone && StandardMacro::is_in_prelude(last) => {
                self.standard(StandardCrate::Std, last, name.edition)
            }
            None => Err(NotExpanded::NotFound.into()),
        }
    }

    fn found(&self, meaning: Meaning, edition: Edition) -> Result<Found, Stop> {
        match meaning {
            Meaning::Not(why) => Err(why.into()),
            Meaning::Select => Ok(Found::Select),
            Meaning::Standard(package, name) => self.standard(package, &name, edition),
            Meaning::Macro { is_sure: false, .. } => Err(NotExpanded::Unsure.into()),
            Meaning::Macro {
                definition, home, ..
            } => {
                let edition = match Home::from(home) {
                    Home::Own(target) => {
                        let edition = edition_of(self.package.targets[target].edition);
                        match home == self.home() {
                            true => definition.edition(edition),
                            false => edition,
                        }
                    }
                    Home::Package(number) if self.packages.is_guess(number) => {
                        return Err(NotExpanded::VersionGuess.into());
                    }
                    Home::Package(number) => edition_of(self.packages.edition(number)),
                };
                Ok(Found::Rules {
                    definition,
                    home,
                    edition,
                })
            }
        }
    }

    fn standard(
        &self,
        package: StandardCrate,
        name: &str,
        edition: Edition,
    ) -> Result<Found, Stop> {
        match StandardMacro::find(package, name, edition) {
            _ if BuiltIn::from_name(name) == Some(BuiltIn::CfgSelect) => Ok(Found::Select),
            _ if BuiltIn::from_name(name) == Some(BuiltIn::Include) => {
                Err(NotExpanded::Include.into())
            }
            None if is_standard(name) => Err(NotExpanded::Standard.into()),
            None => Err(NotExpanded::NotFound.into()),
            Some(_) if self.packages.known_rustc().is_none() => Err(NotExpanded::Standard.into()),
            Some(StandardMacro::Rules(rules)) => Ok(Found::Standard(rules)),
            Some(StandardMacro::Builtin(builtin)) => Ok(Found::Builtin(builtin)),
        }
    }

    /// What the name means, if it is the same in all targets.
    fn agreed<T: PartialEq>(
        &self,
        find: impl Fn(&Here, Builds) -> Result<Option<T>, Stop>,
    ) -> Result<Option<T>, Stop> {
        let mut all = self.here.iter().map(|(here, builds)| find(here, *builds));
        let first = all.next().expect("some target has the code")?;
        for other in all {
            if other? != first {
                return Err(NotExpanded::Unsure.into());
            }
        }
        Ok(first)
    }

    /// The macro of a path in the module around the code.
    fn at_path(
        &self,
        path: &[String],
        home: Option<PackageIndex>,
    ) -> Result<Option<Meaning>, Stop> {
        self.asked(path, home, NameKind::Bang, |found, own| {
            Some(match found {
                Meant::Macro {
                    definition,
                    is_sure,
                    home,
                } => Meaning::Macro {
                    definition,
                    is_sure,
                    home: match home == own {
                        true => self.home(),
                        false => home.into(),
                    },
                },
                Meant::BuiltIn(BuiltIn::CfgSelect) => Meaning::Select,
                Meant::BuiltIn(BuiltIn::Include) => Meaning::Not(NotExpanded::Include),
                Meant::Elsewhere(elsewhere) => match elsewhere {
                    Elsewhere::StandardMacro { package, name } => {
                        match StandardCrate::named(&package) {
                            Some(package) => Meaning::Standard(package, name),
                            None => Meaning::Not(NotExpanded::Standard),
                        }
                    }
                    Elsewhere::Standard(_) => Meaning::Not(NotExpanded::Standard),
                    Elsewhere::NotOnDisk(_) | Elsewhere::Unreadable { .. } => {
                        Meaning::Not(NotExpanded::Package)
                    }
                    Elsewhere::BehindUse { .. } => Meaning::Not(NotExpanded::BehindUse),
                    Elsewhere::Procedural { .. } => Meaning::Not(NotExpanded::Procedural),
                    Elsewhere::Missing(_) => return None,
                    Elsewhere::NotAsked | Elsewhere::Derive(_) | Elsewhere::DeriveList => {
                        Meaning::Not(NotExpanded::NotFound)
                    }
                },
            })
        })
    }

    /// What is found at a path in the module around the code. `read` also gets the home of the code in that target.
    fn asked<T: PartialEq>(
        &self,
        path: &[String],
        home: Option<PackageIndex>,
        kind: NameKind,
        read: impl Fn(Meant, Home) -> Option<T>,
    ) -> Result<Option<T>, Stop> {
        let mut path = path.to_vec();
        if home.is_some() {
            // The text has `crate` or the name of the crate. A name alone comes from `local_inner_macros`
            path.retain(|name| !name.is_empty());
            match path.len() {
                1 => path.insert(0, DOLLAR_CRATE.to_string()),
                _ => path[0] = DOLLAR_CRATE.to_string(),
            }
        }
        self.agreed(|here, builds| {
            let own = self.names.home(here.module.target);
            let question = Question {
                module: here.module.clone(),
                path: path.clone(),
                home: home.map(|home| match home == self.home() {
                    true => own,
                    false => Home::from(home),
                }),
                builds,
                kind,
            };
            let found = match self.names.find(self.packages, &question) {
                Answer::Found(found) => Some(found),
                Answer::Needs(needed) => return Err(Stop::Needs(needed)),
                Answer::Unknown => self.names.fallback(self.packages, &question),
            };
            Ok(found.and_then(|found| read(found, own)))
        })
    }

    /// The macro that an import in a block around the call gives. `used`: the imports that lead here, by their link and
    /// their number in it. `at_path`: what a path means in the module, with the crate of its `$crate`.
    fn in_blocks<T>(
        &self,
        (path, kind): (&[String], NameKind),
        here: Link,
        links: &[(LinkKind, Link)],
        used: &mut Vec<(usize, usize)>,
        at_path: &dyn Fn(&[String], Option<PackageIndex>) -> Result<Option<T>, Stop>,
    ) -> Result<Option<T>, Stop> {
        let first = plain(&path[0]);
        if Front::of_word(first) != Front::Nothing || matches!(first, "crate" | EXTERN_CRATE) {
            return Ok(None);
        }
        let is_name = !matches!(first, "self" | "super");
        let mut at = here;
        while let Some(number) = at {
            let (link, above) = &links[number];
            at = *above;
            let (imports, modules) = match link {
                LinkKind::Block { imports, modules } => (imports, modules),
                LinkKind::Module | LinkKind::Unknown => return Err(NotExpanded::Unsure.into()),
                LinkKind::Rules { .. } | LinkKind::Call(_) => continue,
            };
            if !is_name {
                continue;
            }
            if path.len() > 1 && modules.iter().any(|name| plain(name) == first) {
                return Err(NotExpanded::Unsure.into());
            }
            let named = |import: &BlockImport| match &import.name {
                // `a::{self}` brings no macro.
                Some(name) => plain(name) == first && !(import.is_only_type && path.len() == 1),
                None => false,
            };
            let is_glob = |import: &BlockImport| import.name.is_none();
            let all = || imports.iter().enumerate();
            let (named, globs) = (
                all().filter(|(_, import)| named(import)),
                all().filter(|(_, import)| is_glob(import)),
            );
            // A `use` that says the name goes before a glob and before all that is further out
            let mut is_behind = false;
            for (index, import) in named.chain(globs) {
                if import.name.is_none() && is_behind {
                    break;
                }
                if used.contains(&(number, index)) {
                    continue;
                }
                let rest = match &import.name {
                    Some(_) => &path[1..],
                    None => path,
                };
                let full = [&self.path_of(import)[..], rest].concat();
                used.push((number, index));
                let found =
                    match self.in_blocks((&full, kind), Some(number), links, used, at_path)? {
                        Some(found) => Some(found),
                        None => at_path(&full, import.home)?,
                    };
                used.pop();
                match found {
                    Some(found) => return Ok(Some(found)),
                    // `use name as other;` of a macro above it
                    None if full.len() == 1 => return Err(NotExpanded::Unsure.into()),
                    None => {
                        let says_it = import.name.is_some() && path.len() == 1;
                        is_behind |= says_it && self.is_behind_path((&full, import.home), kind);
                    }
                }
            }
            if is_behind {
                return Err(NotExpanded::BehindUse.into());
            }
        }
        Ok(None)
    }

    /// Whether a `use` of this path may bring a macro that nobody has read, in some target.
    fn is_behind_path(
        &self,
        (path, home): (&[String], Option<PackageIndex>),
        kind: NameKind,
    ) -> bool {
        self.here.iter().any(|(here, builds)| {
            let question = Question {
                module: here.module.clone(),
                path: path.to_vec(),
                home: home.map(Home::from),
                builds: *builds,
                kind,
            };
            self.names.behind_path(self.packages, &question).is_some()
        })
    }

    /// In edition 2015 the path of a `use` starts at the root.
    fn path_of(&self, import: &BlockImport) -> Vec<String> {
        let (front, names) = Front::of(&import.path);
        let first = names.first().map(String::as_str);
        if first == Some(EXTERN_CRATE) {
            return import.path.clone();
        }
        let front = front.outside_of_use(first, self.edition == Edition::E2015);
        [&front.words(), names].concat()
    }
}

/// The path of a call.
struct Name<'n> {
    path: &'n [String],
    /// The crate that `$crate` means, if it starts with it.
    home: Option<PackageIndex>,
    /// That of who has written it.
    edition: Edition,
    here: Link,
}

/// The `macro_rules!` of this name in the code above the call.
fn above(
    name: &str,
    here: Link,
    links: &[(LinkKind, Link)],
    state: &State,
) -> Result<Option<MacroRulesId>, Stop> {
    let mut at = here;
    while let Some(number) = at {
        let (kind, above) = &links[number];
        at = *above;
        match kind {
            LinkKind::Rules { id, name: own } if plain(own) == name => return Ok(Some(*id)),
            LinkKind::Unknown => return Err(NotExpanded::Unsure.into()),
            LinkKind::Call(call) => match state.ends.get(call) {
                Some(end) => at = *end,
                // It can define a macro that it has the name of
                None => {
                    let (text, argument) = &state.failed[call];
                    if state.texts[*text].has_word(argument, name) {
                        return Err(NotExpanded::Unsure.into());
                    }
                }
            },
            LinkKind::Rules { .. } | LinkKind::Block { .. } | LinkKind::Module => {}
        }
    }
    Ok(None)
}
