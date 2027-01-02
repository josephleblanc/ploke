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
//! - A `#[derive(..)]` on an item is a call too. It defines no macro, so nothing waits for it, and all of them are
//!   expanded at the end ([`Expansion::expand_derives`]).
//!
//! - So is an attribute that is a macro. It is never expanded, see [`attributes`].
//!
//! The design is `docs/active/agents/2026-12-27_project-survey/design-macros.md`.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::convert::Infallible;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use ploke_mbe::{
    BuiltinDerive, ComparedRustc, Context, DeriveFault, DeriveItem, Edition, ModelledDerive,
    PathsOfDerive, Piece, Tokens,
};
use rayon::prelude::*;

use super::bodies::DefnScope;
use super::nodes::{
    AnyNodeId, AttributeInputId, CallGap, CallOutcome, DerivedBy, FileSpan, ImportKind, ItemSpan,
    MacroCallNodeId, MacroCallOwner, ModuleNode, ModuleNodeId, ReadFile, UsedMacro, WrittenPiece,
};
use super::visitor::{MadePlace, OpenFile, visit_made_items, with_texts};
use crate::discovery::{CrateContext, TargetKind};
use crate::parser::code::lower::{calls_in_item, calls_without_impl};
use crate::parser::code::{DOLLAR_CRATE, FirstToken, Front};
use crate::parser::graph::CodeGraph;
use crate::parser::nodes::LocalStatic;
use crate::parser::std_source::has_same_names;
use crate::parser::types::VisibilityKind;
use crate::resolve::ModuleTreeError;
use crate::resolve::module_files::Place;
use crate::resolve::module_tree::PathNormalize as _;
use crate::resolve::readings::Readings;

mod attributes;
mod beside;
mod bodies;
mod built;
mod features;
mod fronts;
mod include;
mod leads;
mod names;
mod names_only;
mod packages;
mod recorded;
mod scope;
mod select;
mod types;
mod version;
mod words;

use attributes::Helpers;
pub(crate) use attributes::{AttributeCall, NoMacros};
use beside::Beside;
use bodies::Here;
pub(crate) use bodies::OpenBody;
pub use built::{BuiltFile, BuiltPackage, BuiltText, TokenStream, TokenTree, Unfollowed};
pub use features::BuildFeatures;
use fronts::Fronts;
pub use names::is_standard;
use names::{Answer, BuiltIn, Elsewhere, Meant, Module, Named, Question};
pub(crate) use names::{Home, NameKind, Names, Procedural};
pub(crate) use names_only::{keep_names, keep_names_syn1};
pub use packages::KnownPackages;
use packages::Needed;
pub(in crate::parser) use packages::add_files;
pub(crate) use packages::{AsDependency, BUILT_IN, Below, Number, Packages, Scan, is_unique_name};
pub use packages::{
    Dependency, DependencyKind, Lost, PackageSource, ScriptProblem, UnreadFile, Unrecorded,
};
use recorded::FromRecord;
pub(crate) use recorded::{ItemOfDerive, context_at};
use scope::Found;
pub(crate) use scope::{Builds, Definition, Marks, Scope, StdMacro};
pub(crate) use types::{FailedCall, Reserved, TypesOfCalls, Waiting};
pub(crate) use words::words;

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
    pub(crate) fn crate_at(&self, byte: usize) -> Option<Home> {
        self.tokens.crate_at(byte).map(Home::from)
    }

    /// That of who wrote the token at this byte, if it is a macro.
    pub(super) fn edition_at(&self, byte: usize) -> Option<Edition> {
        let mark = self.tokens.context_at(byte).0 as usize;
        let mark = self.marks.get(mark.checked_sub(1)?)?;
        Some(mark.edition)
    }

    /// Of a path or a `use` that starts at this byte. `in_2015`: whether the package where it stands has edition 2015.
    pub(crate) fn first_token(&self, byte: usize, in_2015: bool) -> FirstToken {
        let paths = self.derived.as_ref().and_then(|own| own.paths.as_ref());
        if let Some(paths) = paths
            && let Some(after) = self.tokens.text()[byte..].strip_prefix("::")
        {
            if self.tokens.is_unspaced(byte) {
                return FirstToken {
                    is_crate: paths.own == PathsOfDerive::Crate,
                    is_2015: false,
                    in_2015,
                };
            }
            if let Some(of_item) = paths.of_item.of_text(after) {
                return of_item;
            }
        }
        let edition = self.edition_at(byte);
        let of_token = edition.map_or(in_2015, |edition| edition == Edition::E2015);
        FirstToken {
            is_crate: self.crate_at(byte).is_some(),
            is_2015: of_token,
            in_2015,
        }
    }
}

impl Source {
    /// Whether this is the impl of a derive. Nobody wrote the text of the bodies in it.
    pub(crate) fn is_derived(&self) -> bool {
        self.derived().is_some()
    }

    pub(crate) fn derived(&self) -> Option<&Derived> {
        match self {
            Self::Made(made) => made.derived.as_ref(),
            Self::File(_) => None,
        }
    }

    pub(crate) fn marks(&self) -> &[ItemMark] {
        match self {
            Self::File(_) => &[],
            Self::Made(made) => &made.marks,
        }
    }

    fn text(&self, bytes: Range<usize>) -> &str {
        match self {
            Self::File(text) => &text[bytes],
            Self::Made(made) => &made.tokens.text()[bytes],
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::File(text) => text.len(),
            Self::Made(made) => made.tokens.text().len(),
        }
    }

    /// What stands between the brackets of a call or a definition, as another macro takes it.
    fn tokens(&self, bytes: Range<usize>) -> Result<Tokens, proc_macro2::LexError> {
        match self {
            Self::File(text) => Tokens::lex(text, bytes),
            Self::Made(made) => Ok(made.tokens.part(bytes).with_crate_names(|_| None)),
        }
    }
}

/// What a macro call made.
#[derive(Debug)]
pub(crate) struct MadeText {
    pub(crate) call: MacroCallNodeId,
    /// Its place in `CodeGraph::macro_calls`.
    index: usize,
    pub(crate) tokens: Tokens,
    /// What the contexts of the tokens stand for, from 1 on.
    pub(crate) marks: Vec<ItemMark>,
    /// The text that has the call, and where in it, if another call made that.
    outer: Option<(Arc<MadeText>, Range<usize>)>,
    /// What stands in the brackets of the call in the file, if this call stands in one that another made.
    outermost: Arc<Tokens>,
    /// The conditions on the call. They hold for each item.
    pub(crate) cfgs: Vec<String>,
    /// How many scopes are around the call.
    pub(crate) depth: usize,
    /// How many calls this one is inside of.
    pub(crate) level: usize,
    derived: Option<Derived>,
    /// The file that this is, or is in, if `include!` has brought it.
    included: Option<Arc<ReadFile>>,
}

/// Where the types in the impl of a derive belong. An item has many such impls with the same few types in them.
#[derive(Debug)]
pub(crate) struct Derived {
    pub(crate) by: DerivedBy,
    /// The struct, enum or union, which `Self` means in all of its impls.
    pub(crate) item: AnyNodeId,
    /// Where the item stands. A type without `Self` and without a parameter means the same for all items there.
    pub(crate) place: AnyNodeId,
    /// The names of the parameters. They belong to one impl.
    pub(crate) params: Arc<[String]>,
    /// The calls in the types of the item that were not expanded. The impl can repeat them.
    failed: Arc<[FailedCall]>,
    /// For a derive whose text has no marks.
    paths: Option<PathsInDerive>,
}

/// What the `::` in front of a path means in the text of a derive.
#[derive(Debug)]
struct PathsInDerive {
    /// For those that the derive has written.
    own: PathsOfDerive,
    of_item: Arc<Fronts>,
}

/// A call of a macro that has made items.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ItemMark {
    pub(crate) call: MacroCallNodeId,
    /// That of the definition.
    pub(crate) edition: Edition,
}

/// What a call gives before it is visited.
struct Made {
    tokens: Tokens,
    /// See [`MadeText::marks`].
    marks: Vec<ItemMark>,
    /// What stands in the brackets of the call.
    argument: Tokens,
    /// The file, if it is an `include!`.
    included: Option<Arc<ReadFile>>,
}

/// A step in the text of a file.
#[derive(Debug, Clone)]
pub(crate) enum Step {
    Define(Definition),
    Enter(Entered),
    Use(Use),
    Type(NamedType),
    /// Out of it. `#[macro_use]` keeps its macros in scope.
    Leave {
        keeps_macros: bool,
    },
    /// `mod name;`
    File {
        /// Its place in `CodeGraph::modules`.
        module: usize,
        keeps_macros: bool,
        builds: Builds,
        /// As [`Use::is_open`].
        is_open: bool,
    },
    /// Something is left out that only the build script could bring, and nobody knows what it says.
    Hide {
        hides: Hides,
        is_made: bool,
    },
    /// A derive, an attribute or a call whose output nobody has read. It can put a `use` into the module.
    Unread(UnreadMacro),
    /// A call that is expanded. What it makes follows, up to its [`Self::Made`].
    Called(Lookup),
    /// The end of what the last call makes that has not ended.
    Made,
    /// Code with macro calls. They are expanded at the end, see [`bodies`].
    Body(Arc<OpenBody>),
}

/// Whose output is not read, as it is written.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum UnreadMacro {
    /// By the path of the derive. That of a built-in one is read, if the name means it there.
    Derive(Vec<String>),
    /// The same for an attribute.
    Attribute(Vec<String>),
    Call,
}

/// What can have another meaning because of something that is not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Hides {
    /// The macro of this name, or any, in the text below.
    Below(Option<String>),
    /// This name in the module.
    Name(String),
    /// The same for a type or trait, which is no macro.
    Type(String),
    /// Every name that a glob brings into the module. For a name of the prelude, rustc refuses that:
    /// `AmbiguityKind::GlobVsOuter` and `MoreExpandedVsOuter` in rustc_resolve/src/ident.rs.
    Any,
    /// The names of the prelude: `#[macro_use] extern crate`.
    Prelude,
}

/// `mod name { .. }` by its place in `CodeGraph::modules`, or a block with a number of its own in the file.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Entered {
    Module {
        module: usize,
        builds: Builds,
        /// As [`Use::is_open`].
        is_open: bool,
    },
    Block(usize),
}

/// A struct, enum, union, type alias or trait.
#[derive(Debug, Clone)]
pub(crate) struct NamedType {
    pub(crate) name: String,
    pub(crate) visibility: VisibilityKind,
    pub(crate) builds: Builds,
    /// As [`Use::is_open`].
    pub(crate) is_open: bool,
    /// Whether a macro makes it.
    pub(crate) is_made: bool,
}

/// A `use`, or an `extern crate`. A `use {a, b}` is one for each part.
#[derive(Debug, Clone)]
pub(crate) struct Use {
    /// Where they are in `CodeGraph::use_statements`.
    pub(crate) imports: Range<usize>,
    /// The crate that `$crate` means, if the path starts with it.
    pub(crate) home: Option<Home>,
    pub(crate) builds: Builds,
    /// Whether only the build script could say that it is there.
    pub(crate) is_open: bool,
}

/// What the visitor finds in a text, in the order of the text.
#[derive(Debug)]
pub(crate) enum Entry {
    Step(Step),
    Call(Call),
    /// Something with calls in its types. It comes after them.
    Visit(Waiting),
    Derives(Derives),
    Attribute(AttributeCall),
}

/// How a macro is called.
pub(crate) enum CallKind {
    /// `name! { argument }`
    Rules {
        path_start: usize,
        argument: Range<usize>,
        in_extern_block: bool,
        /// Whether `impl` or another call stands in the brackets. What the calls mean is only known later.
        has_impl: bool,
        /// See [`MacroCall::statics`](crate::parser::nodes::MacroCall::statics).
        statics: Option<Vec<LocalStatic>>,
    },
    /// `#[name]` on an item.
    Attribute {
        path_start: usize,
        on: Option<AttributeInputId>,
        /// See [`CallPlace::Attribute`].
        index: usize,
    },
    /// `#[derive(..)]` on an item that is not a type.
    WrongDerive(Option<AttributeInputId>),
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
    pub(crate) home: Option<Home>,
    pub(crate) in_extern_block: bool,
    /// Whether it stands for a type.
    pub(crate) is_type: bool,
    pub(crate) site: Site,
    pub(crate) builds: Builds,
}

/// The derives on one item.
#[derive(Debug)]
pub(crate) struct Derives {
    /// What they need of the item, or why it cannot be read.
    pub(crate) item: Result<DeriveItem, String>,
    /// The item by [`ModelledDerive::text_of`], if some derive on it can be modelled.
    pub(crate) text: Option<String>,
    /// The item as a procedural macro gets it, if some derive on it is none of `std`.
    pub(crate) recorded: Option<ItemOfDerive>,
    /// For each call, whose word the name of the derive is.
    pub(crate) contexts: Vec<Context>,
    /// For each call, the crate that `$crate` means, if its path starts with it.
    pub(crate) homes: Vec<Option<Home>>,
    /// What these contexts and those in the item stand for.
    pub(crate) marks: Vec<ItemMark>,
    /// See [`Derived::params`].
    pub(crate) params: Arc<[String]>,
    /// Or why a path in the item can have two meanings.
    pub(crate) fronts: Result<Arc<Fronts>, String>,
    pub(crate) failed: Arc<[FailedCall]>,
    /// Their places in `CodeGraph::macro_calls`, in the order of the text.
    pub(crate) calls: Range<usize>,
    /// For each of them, which attribute of the item has it.
    pub(crate) attributes: Vec<usize>,
    /// How many calls the item is inside of.
    pub(crate) level: usize,
    pub(crate) site: Site,
    pub(crate) builds: Builds,
}

/// What a visitor has to know to go on at a call.
#[derive(Debug, Clone)]
pub(crate) struct Site {
    pub(crate) owner: MacroCallOwner,
    pub(crate) module_path: Vec<String>,
    pub(crate) scopes: Vec<DefnScope>,
    pub(crate) scope_cfgs: Vec<String>,
    pub(crate) own_cfgs: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct Lookup {
    path: Vec<String>,
    /// The crate that `$crate` means, if the path starts with it.
    home: Option<Home>,
    builds: Builds,
    found: Expanded,
    /// Whether what the call makes is certain, as far as the first walk could tell.
    is_sure: bool,
}

/// The macro that a call was expanded with.
#[derive(Debug, Clone, PartialEq)]
enum Expanded {
    Rules(Definition),
    BuiltIn(BuiltIn),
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
    /// whole, and no second item may have the same bytes. The code of these items still has to be moved.
    pub(crate) fn settle(mut self, graph: &mut CodeGraph) -> Vec<MovedCode> {
        if self.items.is_empty() {
            return Vec::new();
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
                    (FileSpan::new(item.place.clone()), item),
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
        let mut moved = HashMap::new();
        let Ok(()) = graph.try_for_each_span(|id, span| {
            if let ItemSpan::Made { call, .. } = *span
                && let Some((place, item)) = places.get(span)
            {
                moved.extend(id.map(|id| (id, *item)));
                *span = ItemSpan::Written {
                    place: *place,
                    call: Some(call),
                };
            }
            Ok::<_, Infallible>(())
        });
        let codes = graph.codes.iter().enumerate();
        let codes = codes.filter_map(|(index, code)| {
            let item = moved.get(&code.owner.into())?;
            Some(MovedCode {
                index,
                text: item.text.clone(),
                range: item.range.clone(),
                file: item.place.start,
            })
        });
        codes.collect()
    }
}

/// The code of an item whose place is one in the file. It was read from what a call made, which has other spaces and
/// no comments. Macro calls in it are expanded with that text, so it is moved after that.
pub(crate) struct MovedCode {
    /// Its place in `CodeGraph::codes`.
    index: usize,
    text: Arc<MadeText>,
    range: Range<usize>,
    /// Where the item starts in the file.
    file: usize,
}

impl MovedCode {
    pub(crate) fn apply(&self, graph: &mut CodeGraph) {
        let tokens = &self.text.tokens;
        let words = tokens.restated_words(self.range.clone(), &self.text.outermost);
        let code = Arc::make_mut(&mut graph.codes[self.index]);
        code.move_to_file(self.range.start, self.file, &words);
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
    /// The first reading of the file, see [`crate::resolve::readings`].
    first: usize,
}

/// What a walk needs to go on.
enum Wait {
    /// The file of the `mod` line that is this step.
    File(usize),
    /// The macros at the end of that file.
    Walk(usize),
    /// A name that is not known, and how many were when it was looked up. `has_fallback`: it means something
    /// if it stays unknown.
    Name {
        name: String,
        known: usize,
        has_fallback: bool,
    },
    /// What is in packages that are not read yet.
    Packages(Vec<Needed>),
}

/// The way through a file from one `mod` line that leads to it, or from the root of a target. The first walk
/// expands the calls. In a dependency, each file is read once, so each further walk passes the same steps with its own
/// macros in scope. In the package itself, each line has its own reading, see [`crate::resolve::readings`].
struct Walk {
    file: usize,
    /// How many of the steps are done.
    next: usize,
    is_first: bool,
    /// The builds that have the file.
    builds: Builds,
    /// See [`Mount::is_open`].
    is_open: bool,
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
    /// The calls of macros of `std` with other calls in their brackets, and what these are.
    inner: Vec<(usize, Vec<Question>)>,
    /// The scopes and places around this one.
    around: Vec<(Scope, Place)>,
    /// The walk through the file that has the `mod` line.
    above: Option<usize>,
    wait: Option<Wait>,
    /// Whether each call around this place is sure to be expanded with the right macro.
    calls: Vec<bool>,
    /// How many tokens the current call in the file has made.
    made: usize,
    /// The calls of a dependency that are not expanded, with their arguments.
    outside: Vec<(Question, String)>,
    /// With the place that each stands in.
    derives: Vec<(Here, Derives)>,
    attributes: Vec<(Module, AttributeCall)>,
    bodies: Vec<(Arc<OpenBody>, Here)>,
}

/// What a call means for a further walk.
enum Meaning {
    Same {
        is_sure: bool,
    },
    /// Another macro or none, or the builds that have the file do not have the call.
    Other,
}

/// A `mod name;` that a walk has passed: the files that it can stand for, and what goes with it.
struct Mount {
    /// `None` for the root of a target.
    line: Option<ModuleNodeId>,
    files: Vec<(PathBuf, Place)>,
    module: Module,
    scope: Scope,
    builds: Builds,
    /// Whether nobody knows if the line is there, or one around it.
    is_open: bool,
    keeps_macros: bool,
    /// The walk that has passed the line, and which of its steps that was.
    above: Option<(usize, usize)>,
}

/// What a walk finds for others.
#[derive(Default)]
struct Gained {
    mounts: Vec<Mount>,
    names: Vec<Named>,
    definitions: Vec<Definition>,
}

fn module_of(file: &OpenFile, index: usize) -> &ModuleNode {
    &file.state.code_graph.modules[index]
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
        Step::Define(definition) => {
            let name = match definition.item() {
                Some(visibility) => {
                    Named::macro_item(module, definition, visibility, around, is_sure)
                }
                None if definition.is_exported() => {
                    Named::exported(module.target, definition, around, is_sure)
                }
                None => return Vec::new(),
            };
            vec![(name, definition.is_made())]
        }
        Step::Enter(Entered::Module {
            module: index,
            builds,
            is_open,
        })
        | Step::File {
            module: index,
            builds,
            is_open,
            keeps_macros: _,
        } => {
            let node = module_of(file, *index);
            let is_made = node.span.call().is_some();
            let name = Named::module(node, module, around.and(*builds), *is_open || !is_sure);
            let mut names = vec![(name, is_made)];
            if let Step::Enter(_) = step {
                names.push((Named::root(module.child(&node.name)), is_made));
            }
            names
        }
        Step::Use(line) => {
            let builds = around.and(line.builds);
            let nodes = file.state.code_graph.use_statements[line.imports.clone()].iter();
            let names = nodes.map(|node| {
                let is_open = line.is_open || !is_sure;
                let name = Named::import(node, line.home, module, builds, is_open);
                (name, node.span.call().is_some())
            });
            names.collect()
        }
        Step::Type(named) => vec![(
            Named::type_item(named, module, around, is_sure),
            named.is_made,
        )],
        Step::Hide { hides, is_made } => {
            let name = match hides {
                // It can have `#[macro_export]`.
                Hides::Below(Some(name)) => {
                    Named::hidden(Module::root(module.target), Hides::Name(name.clone()))
                }
                Hides::Below(None) => return Vec::new(),
                hides => Named::hidden(module.clone(), hides.clone()),
            };
            vec![(name, *is_made)]
        }
        // Nobody knows it before the walk.
        Step::Unread(by) => vec![(Named::unread(module.clone(), by.clone()), true)],
        _ => Vec::new(),
    }
}

/// The lines `use m;` that mean a macro of the text above, by their place in `CodeGraph::use_statements`. A name
/// can mean one in the tests and another one without them.
fn names_in_text(
    line: &Use,
    file: &OpenFile,
    scope: &Scope,
    module: &Module,
    around: Builds,
) -> Vec<(usize, Vec<Named>)> {
    // There the path of a `use` starts at the root, and no macro of the text is there.
    if file.edition == cargo_toml::Edition::E2015 {
        return Vec::new();
    }
    let builds = around.and(line.builds);
    let nodes = &file.state.code_graph.use_statements;
    let names = line.imports.clone().filter_map(|index| {
        let node = &nodes[index];
        let ([name], ImportKind::UseStatement(_)) = (&node.source_path[..], &node.kind) else {
            return None;
        };
        let found = builds.each().filter_map(|builds| {
            let found = scope.find(name, builds)?;
            Some(Named::import_from_text(
                node,
                found,
                module,
                builds,
                line.is_open,
            ))
        });
        Some((index, found.collect()))
    });
    names.collect()
}

/// The module after this step.
fn enter(module: &mut Module, step: &Step, file: &OpenFile) {
    match step {
        Step::Enter(Entered::Module { module: index, .. }) => {
            *module = module.child(&module_of(file, *index).name)
        }
        Step::Enter(Entered::Block(number)) => module.enter_block(*number),
        Step::Leave { .. } => {
            module.path.pop();
        }
        _ => {}
    }
}

/// The files that are open, with their number and whether they say `#![macro_use]`.
type Files = HashMap<PathBuf, (usize, bool)>;

pub(crate) fn edition_of(edition: cargo_toml::Edition) -> Edition {
    match edition {
        cargo_toml::Edition::E2015 => Edition::E2015,
        cargo_toml::Edition::E2018 => Edition::E2018,
        cargo_toml::Edition::E2021 => Edition::E2021,
        _ => Edition::E2024,
    }
}

/// What is the same for all calls of the package.
struct Rules<'a> {
    packages: &'a Packages,
    as_dependency: Option<AsDependency>,
    /// How many calls can be inside of each other.
    deepest: usize,
    package: &'a CrateContext,
    /// Of the package.
    folder: PathBuf,
}

impl Rules<'_> {
    /// See [`packages::Reading::Root`].
    fn only_root(&self) -> bool {
        let dependency = self.as_dependency.as_ref();
        dependency.is_some_and(|dependency| dependency.only_root)
    }

    /// Whether the build can have another version of the package, and with it other macros.
    fn is_guess(&self, home: Home) -> bool {
        match home {
            Home::Own(_) => false,
            Home::Package(number) => self.packages.is_guess(number),
        }
    }
}

/// Whether a module file can say `#![macro_use]`, which changes the macros of the text after its `mod` line.
fn say_macro_use(files: &[(PathBuf, Place)]) -> bool {
    let mut texts = files.iter().map(|(path, _)| std::fs::read_to_string(path));
    texts.any(|text| text.is_ok_and(|text| text.contains("macro_use")))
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
    /// For [`Self::to_give_up`]: the files that waited for a name at some time, and which of them have a
    /// word in their calls.
    has_waited: HashSet<usize>,
    words: HashMap<String, Vec<usize>>,
}

impl<'a> Expansion<'a> {
    /// `as_dependency`: only for the macros that others can call.
    pub(crate) fn new(
        package: &'a CrateContext,
        packages: &'a Packages,
        as_dependency: Option<AsDependency>,
    ) -> Self {
        let has_tests = as_dependency.is_none();
        let roots = package.targets.iter().map(|target| {
            // `cfg(test)` holds in the files of `tests/` too.
            let normal = target.kind != TargetKind::Test;
            let test = has_tests;
            (target.root.normalize(), Builds { normal, test })
        });
        Self {
            rules: Rules {
                packages,
                deepest: DEEPEST,
                package,
                folder: package.root_path.normalize(),
                as_dependency: as_dependency.clone(),
            },
            roots: roots.collect(),
            files: HashMap::new(),
            names: Names::new(package, as_dependency),
            steps: Vec::new(),
            walks: Vec::new(),
            mounts: Vec::new(),
            has_waited: HashSet::new(),
            words: HashMap::new(),
        }
    }

    pub(crate) fn is_of_dependency(&self) -> bool {
        self.rules.as_dependency.is_some()
    }

    /// The files of modules that are wanted, if not all are.
    pub(crate) fn wanted_files(&self) -> Option<BTreeSet<PathBuf>> {
        let files = self.mounts.iter().flat_map(|mount| &mount.files);
        let files = files.map(|(path, _)| path.clone());
        self.rules.only_root().then(|| files.collect())
    }

    /// Expands what can be expanded with the files that are open. `open` only grows from call to call.
    ///
    /// `readings`: which file is for which `mod` line. Without them, each file is there once, and lines share it.
    pub(crate) fn advance(
        &mut self,
        open: &mut [OpenFile],
        readings: Option<&Readings>,
    ) -> Result<(), ModuleTreeError> {
        for (index, file) in open.iter_mut().enumerate().skip(self.steps.len()) {
            let path = file.path().normalize();
            let keeps_macros = file.has_attribute("macro_use");
            if !readings.is_some_and(|readings| readings.is_copy(index)) {
                self.files.insert(path.clone(), (index, keeps_macros));
                for procedural in file.procedural_macros() {
                    self.names.add_procedural(procedural);
                }
            }
            let mut left = file.take_entries();
            left.reverse();
            self.steps.push(Steps {
                left,
                first: self.files[&path].0,
                ..Steps::default()
            });
        }
        for (target, (root, builds)) in std::mem::take(&mut self.roots).into_iter().enumerate() {
            // A file of two targets is expanded once. No target may lose an item, so the largest one counts.
            let limit = self.files.get(&root);
            let limit = limit.and_then(|(index, _)| open[*index].recursion_limit());
            self.rules.deepest = self.rules.deepest.max(limit.unwrap_or(0));
            self.mounts.push(Mount {
                line: None,
                files: vec![(root.clone(), Place::of_file(&root, None)?)],
                module: Module::root(target),
                scope: Scope::default(),
                builds,
                is_open: false,
                keeps_macros: false,
                above: None,
            });
        }
        loop {
            for mount in std::mem::take(&mut self.mounts) {
                let mount = self.mount(mount, open, readings);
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
            let has_read = self.read_packages();
            if !has_expanded && !has_walked && !has_read {
                return Ok(());
            }
        }
    }

    /// Reads the packages that files wait for, each once. `false` if there are none.
    fn read_packages(&mut self) -> bool {
        let mut needed = Vec::new();
        for walk in &mut self.walks {
            if let Some(Wait::Packages(packages)) = &walk.wait {
                needed.extend_from_slice(packages);
                walk.wait = None;
            }
        }
        self.read(needed)
    }

    fn read(&self, mut needed: Vec<Needed>) -> bool {
        needed.sort_unstable();
        needed.dedup();
        let above = self.rules.as_dependency.as_ref();
        let above = above.map_or(&[][..], |this| &this.above);
        let packages = self.rules.packages;
        needed
            .par_iter()
            .for_each(|needed| packages.read(*needed, above));
        !needed.is_empty()
    }

    /// Lets the files go on that wait for one that does not exist or does not parse. A file that waits for
    /// one of these goes on later. If there are none, files that wait for a name go on without it, see
    /// [`Self::to_give_up`]. `false` if no file is asked for.
    pub(crate) fn give_up_waiting(
        &mut self,
        open: &mut [OpenFile],
        readings: Option<&Readings>,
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
            let given_up = self.to_give_up();
            if given_up.is_empty() {
                return Ok(false);
            }
            for number in given_up {
                self.walks[number].wait = None;
                self.walks[number].has_given_up = true;
            }
            self.advance(open, readings)?;
        }
        Ok(true)
    }

    /// Each file that waits for a name can make the one that another waits for. So the first to go on are those
    /// whose name means something without a definition here. Then those whose name is in no call of another file
    /// that waits. This way the names of the files do not matter, unless files wait for each other.
    fn to_give_up(&mut self) -> Vec<usize> {
        let waiting = self.walks.iter().enumerate();
        let waiting = waiting.filter_map(|(number, walk)| match &walk.wait {
            Some(Wait::Name {
                name, has_fallback, ..
            }) => Some((number, walk.file, name.clone(), *has_fallback)),
            _ => None,
        });
        let waiting: Vec<_> = waiting.collect();
        let numbers = |is_ready: &dyn Fn(usize, &str, bool) -> bool| -> Vec<usize> {
            let ready = waiting.iter();
            let ready = ready.filter(|(_, file, name, fallback)| is_ready(*file, name, *fallback));
            ready.map(|(number, ..)| *number).collect()
        };
        let with_fallback = numbers(&|_, _, has_fallback| has_fallback);
        if !with_fallback.is_empty() {
            return with_fallback;
        }
        let files: HashSet<usize> = waiting.iter().map(|(_, file, ..)| *file).collect();
        if files.len() > 1 {
            self.read_words(&files);
        }
        let only_here = numbers(&|file, name, _| {
            // Another reading of the same file has the same words, and makes the name for itself.
            let first = |file: usize| self.steps[file].first;
            let mut others = self.words.get(name).into_iter().flatten();
            !others.any(|other| first(*other) != first(file) && files.contains(other))
        });
        match only_here.is_empty() {
            true => waiting
                .first()
                .map(|(number, ..)| *number)
                .into_iter()
                .collect(),
            false => only_here,
        }
    }

    /// Reads the words in the calls of these files, each file once.
    fn read_words(&mut self, files: &HashSet<usize>) {
        for file in files {
            if !self.has_waited.insert(*file) {
                continue;
            }
            for entry in &self.steps[*file].left {
                let text = match entry {
                    Entry::Call(call) if !call.is_type => call.source.text(call.argument.clone()),
                    // The block of a const can have calls.
                    Entry::Visit(waiting) => waiting.text(),
                    _ => continue,
                };
                let words = words::words(text);
                for word in words.filter(|word| !word.is_called()) {
                    let files = self.words.entry(word.text.to_string()).or_default();
                    if files.last() != Some(file) {
                        files.push(*file);
                    }
                }
            }
        }
    }

    /// Starts a walk through the file of a `mod` line. Gives the line back if its file is not open.
    fn mount(
        &mut self,
        mut mount: Mount,
        open: &[OpenFile],
        readings: Option<&Readings>,
    ) -> Option<Mount> {
        let is_open = |(path, _): &(PathBuf, Place)| self.files.contains_key(path);
        let Some(found) = mount.files.iter().position(is_open) else {
            return Some(mount);
        };
        let (first, says_macro_use) = self.files[&mount.files[found].0];
        // A module that contains itself is an error in Rust.
        let mut above = mount.above.map(|(walk, _)| walk);
        let is_around = std::iter::from_fn(|| {
            let walk = &self.walks[above?];
            above = walk.above;
            Some(self.steps[walk.file].first)
        })
        .any(|around| around == first);
        let file = match (readings, mount.line) {
            (Some(readings), Some(line)) if !is_around => match readings.of_line(line) {
                Some(file) => file,
                None => return Some(mount),
            },
            _ => first,
        };
        let (_, place) = mount.files.swap_remove(found);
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
        debug_assert!(
            readings.is_none() || !steps.has_walk,
            "each `mod` line has its own reading"
        );
        let left = steps.left.iter().rev().filter_map(|entry| match entry {
            Entry::Step(step) => Some(step),
            Entry::Call(_) | Entry::Derives(_) | Entry::Attribute(_) | Entry::Visit(_) => None,
        });
        let mut module = mount.module.clone();
        self.names.add(Named::root(module.clone()));
        let mut scope = mount.scope.clone();
        let mut around = Vec::new();
        let mut uses_in_text = HashSet::new();
        for step in steps.passed.iter().chain(left) {
            if let Step::Define(definition) = step {
                self.names.add_definition(definition);
            }
            let names = names_of(step, &open[file], &module, mount.builds, !mount.is_open);
            for name in names.into_iter().filter(|(_, is_made)| !is_made) {
                self.names.add(name.0);
            }
            match step {
                // What a call makes cannot hide what is written: rustc refuses that.
                Step::Define(definition)
                    if !definition.is_made() && definition.item().is_none() =>
                {
                    scope = scope.with(definition.clone(), mount.builds, !mount.is_open);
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
                    scope = scope.with_unread(None, mount.builds.and(*builds));
                }
                Step::Hide {
                    hides: Hides::Below(name),
                    is_made: false,
                } => {
                    scope = scope.with_unread(name.as_deref().map(Arc::from), mount.builds);
                }
                Step::Use(line) => {
                    let file = &open[file];
                    let lines = names_in_text(line, file, &scope, &module, mount.builds);
                    for (index, names) in lines {
                        if !names.is_empty() && names.iter().all(Named::is_sure) {
                            uses_in_text.insert(index);
                            names.into_iter().for_each(|name| self.names.add(name));
                        }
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
            inner: Vec::new(),
            next: 0,
            is_first: !steps.has_walk,
            builds: mount.builds,
            is_open: mount.is_open,
            scope: mount.scope,
            place,
            around: Vec::new(),
            above: mount.above.map(|(walk, _)| walk),
            wait: None,
            calls: Vec::new(),
            made: 0,
            outside: Vec::new(),
            derives: Vec::new(),
            attributes: Vec::new(),
            bodies: Vec::new(),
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
            self.names.add_all(gained.names, &gained.definitions);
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
                    let meaning = walk.meaning_here(lookup, &self.names, &self.rules);
                    let Some(meaning) = meaning else {
                        break;
                    };
                    match meaning {
                        Meaning::Same { is_sure } => walk.enter_call(is_sure),
                        Meaning::Other => {
                            walk.skip_call(&steps.passed);
                            continue;
                        }
                    }
                }
                let mut gained = Gained::default();
                walk.pass(number, step, file, &self.files, &self.rules, &mut gained)?;
                self.mounts.extend(gained.mounts);
                self.names.add_all(gained.names, &gained.definitions);
            }
        }
        Ok(has_work)
    }

    /// What a path means now that all is known.
    fn meaning_at_end(&self, question: &Question) -> Option<Meant> {
        loop {
            match self.names.find(self.rules.packages, question) {
                Answer::Found(found) => return Some(found),
                Answer::Unknown => return None,
                Answer::Needs(needed) => self.read(needed),
            };
        }
    }

    /// Whether the call is known to be of a macro of `std` that makes nothing out of a file or by a condition.
    fn is_of_std(&self, question: &Question) -> bool {
        let found = self.meaning_at_end(question);
        let found = found.or_else(|| self.names.fallback(self.rules.packages, question));
        matches!(
            found,
            Some(Meant::Elsewhere(
                Elsewhere::Standard(_) | Elsewhere::StandardMacro { .. }
            ))
        )
    }

    /// Reads the packages that these names lead to, all together, so that it is done in parallel.
    fn read_for(&self, questions: &[Question]) {
        loop {
            let find = |question| self.names.find(self.rules.packages, question);
            let answers = questions.par_iter().map(find);
            let needed = answers.filter_map(|answer| match answer {
                Answer::Needs(needed) => Some(needed),
                _ => None,
            });
            if !self.read(needed.flatten().collect()) {
                break;
            }
        }
    }

    /// Expands the derives of all files, and those in what they made, as far as that is read from a record. Gives the attributes
    /// that they read, by file.
    fn expand_derives(&mut self, open: &mut [OpenFile]) -> Vec<Helpers> {
        let mut all: Vec<Helpers> = open.iter().map(|_| Helpers::default()).collect();
        let mut by_file: Vec<Vec<(Here, Derives)>> = open.iter().map(|_| Vec::new()).collect();
        for walk in &mut self.walks {
            by_file[walk.file].append(&mut walk.derives);
        }
        while by_file.iter().any(|derives| !derives.is_empty()) {
            let made = self.derive_all(open, std::mem::take(&mut by_file));
            by_file = Vec::new();
            for (number, (helpers, recorded)) in made.into_iter().enumerate() {
                all[number].extend(helpers);
                by_file.push(self.walk_recorded(number, recorded, &mut open[number]));
            }
        }
        all
    }

    /// Goes through what derives of a file made, from a record: expands the calls in the place of an item, keeps the code with
    /// calls for [`Self::expand_bodies`], and gives the derives.
    fn walk_recorded(
        &mut self,
        number: usize,
        recorded: Vec<(Here, Vec<Entry>)>,
        file: &mut OpenFile,
    ) -> Vec<(Here, Derives)> {
        let mut walks = self.walks.iter().enumerate();
        let mut walks = walks.by_ref().filter(|(_, walk)| walk.file == number);
        let (Some((walk, _)), None) = (walks.next(), walks.next()) else {
            // A call in it can mean something else in each target. It stays as it is.
            let left = recorded.into_iter().flat_map(|(_, left)| left);
            file.state.entries.extend(left);
            return Vec::new();
        };
        let mut derives = Vec::new();
        for (here, entries) in recorded {
            self.walks[walk].made = 0;
            let mut is_sure = !self.walks[walk].is_open;
            let mut made = vec![(here, entries)];
            while let Some((mut here, entries)) = made.pop() {
                // A name holds in all of its block, also above it. So the calls come after all names.
                let mut calls = Vec::new();
                for entry in entries {
                    let step = match entry {
                        Entry::Step(step) => step,
                        Entry::Derives(mut inner) => {
                            inner.builds = here.builds.and(inner.builds);
                            let calls = &file.state.code_graph.macro_calls[inner.calls.clone()];
                            for call in calls {
                                let by = UnreadMacro::Derive(call.path.clone());
                                self.names.add(Named::unread(here.module.clone(), by));
                            }
                            derives.push((here.clone(), inner));
                            continue;
                        }
                        Entry::Call(call) if !call.is_type => {
                            calls.push((here.clone(), call));
                            continue;
                        }
                        left @ (Entry::Call(_) | Entry::Visit(_) | Entry::Attribute(_)) => {
                            if !matches!(&left, Entry::Call(call) if call.is_type) {
                                let by = Named::unread(here.module.clone(), UnreadMacro::Call);
                                self.names.add(by);
                            }
                            file.state.entries.push(left);
                            continue;
                        }
                    };
                    let names = names_of(&step, file, &here.module, here.builds, is_sure);
                    for (name, _) in names {
                        self.names.add(name);
                    }
                    enter(&mut here.module, &step, file);
                    if let Step::Enter(_) = step {
                        self.names.add(Named::root(here.module.clone()));
                    }
                    if let Step::Body(body) = step {
                        self.walks[walk].bodies.push((body, here.clone()));
                    }
                }
                for (here, call) in calls {
                    let first = file.state.entries.len();
                    is_sure &= self.call_recorded(walk, &here, call, file);
                    made.push((here, file.state.entries.split_off(first)));
                }
            }
        }
        derives
    }

    /// Expands a call in what a recorded derive made. Whether the macro is sure to be the one that is called. One that is not known
    /// is left with the other entries of the file.
    fn call_recorded(&mut self, walk: usize, here: &Here, call: Call, file: &mut OpenFile) -> bool {
        let found = loop {
            let walk = &mut self.walks[walk];
            let found = walk.stand_in(here, |walk| {
                walk.meaning_of(&call, file, &self.names, &self.rules)
            });
            match (found, walk.wait.take()) {
                (None, Some(Wait::Packages(needed))) if self.read(needed.clone()) => {}
                (found, _) => break found,
            }
        };
        let Some((_, meant)) = found else {
            let by = Named::unread(here.module.clone(), UnreadMacro::Call);
            self.names.add(by);
            file.state.entries.push(Entry::Call(call));
            return true;
        };
        let index = call.index;
        let (names, rules) = (&self.names, &self.rules);
        let made = self.walks[walk].stand_in(here, |walk| {
            with_texts(|| match meant? {
                Meant::Macro {
                    definition,
                    is_sure,
                    home,
                } => {
                    let made = walk.expand(&call, &definition, home, file, rules, names)?;
                    if let Some(what) = recorded::comes_late_in_block(&made.tokens) {
                        let why = format!("it makes {what}, which is known too late");
                        return Err(CallGap::Items(why));
                    }
                    walk.visit(call, made, file, rules)?;
                    Ok(outcome_of(is_sure, rules.is_guess(home)))
                }
                Meant::BuiltIn(_) | Meant::Elsewhere(_) => Err(CallGap::Late),
            })
        });
        let outcome = made.unwrap_or_else(CallOutcome::Gap);
        if let CallOutcome::Gap(_) = &outcome {
            let by = Named::unread(here.module.clone(), UnreadMacro::Call);
            self.names.add(by);
        }
        let is_sure = !matches!(
            outcome,
            CallOutcome::ExpandedUnsure | CallOutcome::ExpandedVersionGuess
        );
        file.set_outcome(index, outcome);
        is_sure
    }

    /// Expands these derives. What each name means is looked up once all names are known. Gives for each file the attributes that
    /// they read, and what stands in the texts that come from a record.
    fn derive_all(
        &mut self,
        open: &mut [OpenFile],
        by_file: Vec<Vec<(Here, Derives)>>,
    ) -> Vec<(Helpers, Vec<(Here, Vec<Entry>)>)> {
        let mut questions: HashSet<Question> = HashSet::new();
        let question = |module: &Module,
                        (path, home): (&[String], Option<Home>),
                        derives: &Derives| Question {
            module: module.clone(),
            path: path.to_vec(),
            home,
            builds: derives.builds,
            kind: NameKind::Derive,
        };
        for (file, all) in open.iter().zip(&by_file) {
            for (Here { module, .. }, derives) in all {
                let calls = &file.state.code_graph.macro_calls[derives.calls.clone()];
                for (call, home) in calls.iter().zip(&derives.homes) {
                    // Under another name such a derive can stay open.
                    let writes = call.path.last().map(|name| ModelledDerive::writes_by(name));
                    let writes = writes.into_iter().flatten();
                    let writes = writes.map(|name| vec![name.to_string()]);
                    // See `Names::hides_derive`.
                    let list = question(module, (&["derive".to_string()], None), derives);
                    questions.insert(Question {
                        kind: NameKind::Attribute,
                        ..list
                    });
                    questions.extend(writes.map(|path| question(module, (&path, None), derives)));
                    questions.insert(question(module, (&call.path, *home), derives));
                }
            }
        }
        let questions: Vec<_> = questions.into_iter().collect();
        self.read_for(&questions);
        let (names, rules) = (&self.names, &self.rules);
        let compiler = rules.packages.known_rustc();
        let caller = format!("{} {}", rules.package.name, rules.package.version);
        let records = rules.packages.macro_records();
        let records = records.map(|records| records.of_caller(&caller));
        let records = &records.unwrap_or_default();
        let work: Vec<_> = open.iter_mut().zip(by_file).collect();
        let helpers = work.into_par_iter().map(|(file, all)| {
            let (mut helpers, mut recorded) = (Helpers::default(), Vec::new());
            let edition = edition_of(file.edition);
            for (here, derives) in all {
                let module = &here.module;
                with_texts(|| {
                    let mut before = HashSet::new();
                    let calls = &file.state.code_graph.macro_calls[derives.calls.clone()];
                    let meant = calls.iter().zip(&derives.homes).map(|(call, home)| {
                        let question = question(module, (&call.path, *home), &derives);
                        names.derive(rules.packages, &question)
                    });
                    let meant: Vec<_> = meant.collect();
                    let all = Beside::of_each(&meant, &derives.attributes);
                    let is_built_in = |name: &str| {
                        let question = question(module, (&[name.to_string()], None), &derives);
                        let found = names.derive(rules.packages, &question).ok();
                        found.is_some() && found == BuiltinDerive::from_name(name)
                    };
                    let calls = derives.calls.clone().zip(meant).zip(all);
                    for (number, ((index, derive), beside)) in calls.enumerate() {
                        let on = file.state.code_graph.macro_calls[index].place.derives_on();
                        let on = on.expect("it is a derive");
                        match &derive {
                            Err(Elsewhere::Procedural { helpers: names, .. }) => {
                                helpers.add(on, names);
                            }
                            Ok(BuiltinDerive::Default) => helpers.add(on, &["default".to_string()]),
                            _ => {}
                        }
                        if derive.as_ref().is_err_and(Elsewhere::is_compared) {
                            file.set_compared(index);
                        }
                        let call = file.state.code_graph.macro_calls[index].id;
                        let found =
                            FromRecord::find(records, &derive, &derives, number, call, edition);
                        if let Some(Ok(made)) = found {
                            let first = file.state.entries.len();
                            let made = made.into_derive();
                            let made = match derives.level < rules.deepest {
                                true => visit_derived(index, made, &derives, file),
                                false => Err(CallGap::TooDeep(rules.deepest)),
                            };
                            recorded.push((here.clone(), file.state.entries.split_off(first)));
                            file.set_outcome(index, made.unwrap_or_else(CallOutcome::Gap));
                            continue;
                        }
                        let why = found.and_then(Result::err);
                        let made = KnownDerive::new(derive, &derives, is_built_in, why).and_then(
                            |derive| match before.insert(derive.implements()) {
                                true => {
                                    let made = derive.expand(&derives, &beside, compiler);
                                    visit_derived(index, made?, &derives, file)
                                }
                                false => Err(CallGap::Derive(DeriveFault::Repeated.to_string())),
                            },
                        );
                        file.set_outcome(index, made.unwrap_or_else(CallOutcome::Gap));
                    }
                });
            }
            (helpers, recorded)
        });
        helpers.collect()
    }

    /// Settles what can only be known once every file is read. Gives what others can call.
    pub(crate) fn finish(mut self, open: &mut [OpenFile]) -> Names {
        let mut no_macros = vec![HashMap::new(); open.len()];
        if self
            .steps
            .iter()
            .any(|steps| steps.has_walk && !steps.is_done)
        {
            self.names.note_unread_rest();
        }
        if self.rules.as_dependency.is_none() {
            let helpers = self.expand_derives(open);
            no_macros = self.resolve_attributes(open, &helpers);
            self.expand_bodies(open);
        }
        for walk in &self.walks {
            for (call, question, answer) in &walk.asked {
                let file = &mut open[walk.file];
                let found = self.meaning_at_end(question);
                let outcome = match (answer, &found) {
                    (None, None) => match self.names.is_behind_use(self.rules.packages, question) {
                        Some(why) => CallOutcome::Gap(why.into()),
                        None => continue,
                    },
                    (
                        None | Some(Meant::BuiltIn(_) | Meant::Elsewhere(_)),
                        Some(Meant::Macro { .. }),
                    ) => CallOutcome::Gap(CallGap::Late),
                    (
                        Some(Meant::Macro { definition, .. }),
                        Some(Meant::Macro {
                            definition: now, ..
                        }),
                    ) if definition == now => continue,
                    (Some(Meant::Macro { .. }), _) if is_for_all(file.outcome(*call)) => {
                        CallOutcome::ExpandedUnsure
                    }
                    _ => continue,
                };
                file.set_outcome(*call, outcome);
            }
            for (call, questions) in &walk.inner {
                if questions.iter().all(|question| self.is_of_std(question)) {
                    open[walk.file].set_without_impl(*call);
                }
            }
        }
        for ((file, steps), mut no_macros) in open.iter_mut().zip(self.steps).zip(no_macros) {
            let gap = match steps.has_walk {
                true => CallGap::Circular,
                false => CallGap::NotReached,
            };
            let mut left = file.take_entries();
            left.extend(steps.left);
            no_macros.extend(file.visit_rest(left, &gap));
            file.settle_places();
            file.move_code();
            // From here on nobody needs the place of a call in the list.
            file.settle_attributes(&no_macros);
        }
        let mut names = self.names;
        for walk in self.walks {
            names.add_outside(walk.outside);
        }
        names.open();
        for file in open {
            for procedural in file.procedural_macros() {
                names.add_procedural(procedural);
            }
        }
        names
    }
}

/// Whether nothing is known yet that makes the name mean something else.
fn is_for_all(outcome: &CallOutcome) -> bool {
    matches!(
        outcome,
        CallOutcome::Expanded | CallOutcome::ExpandedVersionGuess
    )
}

/// Of a call whose macro is known, with or without doubt.
fn outcome_of(is_sure: bool, is_guess: bool) -> CallOutcome {
    match (is_sure, is_guess) {
        (false, _) => CallOutcome::ExpandedUnsure,
        (true, true) => CallOutcome::ExpandedVersionGuess,
        (true, false) => CallOutcome::Expanded,
    }
}

impl Walk {
    /// Does something as if this walk were at that place.
    fn stand_in<T>(&mut self, here: &Here, act: impl FnOnce(&mut Self) -> T) -> T {
        let Here {
            module,
            scope,
            builds,
        } = here.clone();
        let module = std::mem::replace(&mut self.module, module);
        let scope = std::mem::replace(&mut self.scope, scope);
        let builds = std::mem::replace(&mut self.builds, builds);
        let done = act(self);
        (self.module, self.scope, self.builds) = (module, scope, builds);
        done
    }

    /// A name alone means the macro of the text above it first.
    fn in_text(&self, question: &Question) -> Option<Found<'_>> {
        match &question.path[..] {
            [name] => self.scope.find(name, question.builds),
            _ => None,
        }
    }

    /// Whether a text above that is not read can have the name.
    fn can_be_in_text(&self, question: &Question) -> bool {
        question.path.len() == 1
            && question.home.is_none()
            && self.scope.is_open(&question.path[0], question.builds)
    }

    /// What a macro path at this place means.
    fn look_up(&self, question: &Question, names: &Names, rules: &Rules) -> Answer<Meant> {
        if let Some(found) = self.in_text(question) {
            return Answer::Found(Meant::defined(
                found.definition,
                found.is_sure,
                names.home(self.module.target),
                question.kind,
            ));
        }
        names.find(rules.packages, question)
    }

    /// Whether the name has to be done without. If not, this waits for it.
    fn does_without(&mut self, question: &Question, names: &Names, rules: &Rules) -> bool {
        if std::mem::take(&mut self.has_given_up) {
            return true;
        }
        self.wait = Some(Wait::Name {
            name: question.path.last().cloned().unwrap_or_default(),
            known: names.version,
            has_fallback: names.fallback(rules.packages, question).is_some(),
        });
        false
    }

    /// What a call that the first walk has expanded means for this one. `None` if this has to wait.
    fn meaning_here(&mut self, lookup: &Lookup, names: &Names, rules: &Rules) -> Option<Meaning> {
        let builds = self.builds.and(lookup.builds);
        if self.builds.has_any() && !builds.has_any() {
            return Some(Meaning::Other);
        }
        let question = Question {
            module: self.module.clone(),
            path: lookup.path.clone(),
            home: lookup.home,
            builds,
            kind: NameKind::Bang,
        };
        match self.look_up(&question, names, rules) {
            Answer::Found(Meant::Macro {
                definition,
                is_sure,
                home,
            }) if Expanded::Rules(definition.clone()) == lookup.found => Some(Meaning::Same {
                is_sure: is_sure && !rules.is_guess(home),
            }),
            Answer::Found(Meant::BuiltIn(built_in))
                if Expanded::BuiltIn(built_in) == lookup.found =>
            {
                Some(Meaning::Same {
                    is_sure: lookup.is_sure,
                })
            }
            Answer::Found(_) => Some(Meaning::Other),
            Answer::Unknown => {
                self.does_without(&question, names, rules)
                    .then(|| match lookup.found {
                        Expanded::BuiltIn(_) => Meaning::Same {
                            is_sure: lookup.is_sure,
                        },
                        Expanded::Rules(_) => Meaning::Other,
                    })
            }
            Answer::Needs(needed) => {
                self.wait = Some(Wait::Packages(needed));
                None
            }
        }
    }

    /// From here to its [`Step::Made`] is what a call makes.
    fn enter_call(&mut self, is_sure: bool) {
        self.calls
            .push(is_sure && self.calls.last() != Some(&false));
    }

    /// Passes a call and what it makes, which this walk does not have.
    fn skip_call(&mut self, steps: &[Step]) {
        let mut open = 0;
        loop {
            match &steps[self.next] {
                Step::Called(_) => open += 1,
                Step::Made => open -= 1,
                _ => {}
            }
            self.next += 1;
            if open == 0 {
                return;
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
                // The macros of a dependency do not depend on its types.
                Entry::Call(call) if call.is_type && rules.as_dependency.is_some() => None,
                Entry::Visit(waiting) => {
                    with_texts(|| file.visit_waiting(waiting));
                    steps.left.extend(file.take_entries().into_iter().rev());
                    None
                }
                Entry::Derives(mut derives) => {
                    derives.builds = self.builds.and(derives.builds);
                    if let Some(questions) = self.calls_beside(&derives) {
                        let calls = derives.calls.clone();
                        self.inner
                            .extend(calls.map(|call| (call, questions.clone())));
                    }
                    let here = Here {
                        module: self.module.clone(),
                        scope: self.scope.clone(),
                        builds: self.builds,
                    };
                    let calls = &file.state.code_graph.macro_calls[derives.calls.clone()];
                    let unread = calls
                        .iter()
                        .map(|call| UnreadMacro::Derive(call.path.clone()));
                    let unread = unread.map(|by| Entry::Step(Step::Unread(by)));
                    steps.left.extend(unread);
                    self.derives.push((here, derives));
                    None
                }
                Entry::Attribute(mut call) => {
                    call.builds = self.builds.and(call.builds);
                    let path = file.state.code_graph.macro_calls[call.index].path.clone();
                    self.attributes.push((self.module.clone(), call));
                    Some(Step::Unread(UnreadMacro::Attribute(path)))
                }
                Entry::Call(call) => {
                    let Some((question, meant)) = self.meaning_of(&call, file, names, rules) else {
                        steps.left.push(Entry::Call(call));
                        break;
                    };
                    let index = call.index;
                    let step = with_texts(|| self.call(call, question, meant, file, rules, names));
                    match (&step, file.outcome(index)) {
                        (Some(_), _) => steps.left.push(Entry::Step(Step::Made)),
                        // These of the standard library make no `use`.
                        (None, CallOutcome::Gap(CallGap::OtherPackage(_))) => {}
                        (None, _) => {
                            let step = Step::Unread(UnreadMacro::Call);
                            steps.left.push(Entry::Step(step));
                        }
                    }
                    let first = steps.left.len();
                    steps.left.extend(file.take_entries());
                    steps.left[first..].reverse();
                    step
                }
            };
            if let Some(step) = step {
                self.pass(number, &step, file, files, rules, &mut gained)?;
                steps.passed.push(step);
            }
        }
        Ok(gained)
    }

    fn place_for(&self, module: &ModuleNode, file: &OpenFile) -> Result<Place, ModuleTreeError> {
        let calls = &file.state.code_graph.macro_calls;
        self.place
            .for_module(module, |id| calls.iter().find(|call| call.id == id))
    }

    /// Takes one step.
    fn pass(
        &mut self,
        number: usize,
        step: &Step,
        file: &OpenFile,
        files: &Files,
        rules: &Rules,
        gained: &mut Gained,
    ) -> Result<(), ModuleTreeError> {
        let line = self.next;
        self.next += 1;
        let is_sure = self.calls.last() != Some(&false) && !self.is_open;
        let names = names_of(step, file, &self.module, self.builds, is_sure).into_iter();
        // Those that are written are known since the file was opened.
        let made = names.filter_map(|(name, is_made)| is_made.then_some(name));
        gained.names.extend(made);
        enter(&mut self.module, step, file);
        match step {
            Step::Define(definition) => {
                gained.definitions.push(definition.clone());
                if definition.item().is_none() {
                    self.scope = self.scope.with(definition.clone(), self.builds, is_sure);
                }
            }
            Step::Enter(entered) => {
                self.around.push((self.scope.clone(), self.place.clone()));
                if let Entered::Module { module, .. } = entered {
                    let module = module_of(file, *module);
                    self.place = self.place_for(module, file)?.of_inline(module);
                }
            }
            Step::Use(line) => {
                let (scope, module) = (&self.scope, &self.module);
                let lines = names_in_text(line, file, scope, module, self.builds);
                let lines = lines.into_iter();
                let new = lines.filter(|(index, _)| !self.uses_in_text.contains(index));
                gained.names.extend(new.flat_map(|(_, names)| names));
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
                is_open,
            } => {
                if !self.is_first && self.builds.has_any() && !self.builds.and(*builds).has_any() {
                    return Ok(());
                }
                let module = module_of(file, *module);
                let paths = self.place_for(module, file)?.files_of(module)?;
                if rules.only_root() && !keeps_macros && !say_macro_use(&paths) {
                    return Ok(());
                }
                let mount = Mount {
                    line: Some(module.id),
                    files: paths,
                    module: self.module.child(&module.name),
                    scope: self.scope.clone(),
                    builds: self.builds.and(*builds),
                    is_open: *is_open || !is_sure,
                    keeps_macros: *keeps_macros,
                    above: Some((number, line)),
                };
                let mut paths = mount.files.iter().map(|(path, _)| path);
                let open = paths.clone().find_map(|path| files.get(path));
                // The other file can say `#![macro_use]` itself. That is only known once it is open.
                let can_keep = match open {
                    Some((_, says_macro_use)) => *says_macro_use,
                    None => paths.any(|path| path.starts_with(&rules.folder) && path.is_file()),
                };
                if *keeps_macros || can_keep {
                    self.wait = Some(Wait::File(line));
                }
                if *keeps_macros && open.is_none() {
                    // If the file does open, its macros replace this scope.
                    self.scope = self.scope.with_unread(None, mount.builds);
                }
                gained.mounts.push(mount);
            }
            Step::Hide { hides, is_made: _ } => {
                if let Hides::Below(name) = hides {
                    let name = name.as_deref().map(Arc::from);
                    self.scope = self.scope.with_unread(name, self.builds);
                }
            }
            Step::Body(body) => {
                if rules.as_dependency.is_none() {
                    let here = Here {
                        module: self.module.clone(),
                        scope: self.scope.clone(),
                        builds: self.builds,
                    };
                    self.bodies.push((body.clone(), here));
                }
            }
            Step::Called(_) | Step::Type(_) | Step::Unread(_) => {}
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
        rules: &Rules,
    ) -> Option<(Question, Result<Meant, CallGap>)> {
        let mut question = Question {
            module: self.module.clone(),
            path: file.state.code_graph.macro_calls[call.index].path.clone(),
            home: call.home,
            builds: self.builds.and(call.builds),
            kind: NameKind::Bang,
        };
        // `name!` that `#[macro_export(local_inner_macros)]` makes a call of its own crate.
        if question.home.is_some() && question.path.len() == 1 {
            question.path.insert(0, DOLLAR_CRATE.to_string());
        }
        let is_in_text = self.in_text(&question).is_some();
        let found = match self.look_up(&question, names, rules) {
            Answer::Found(found) => Some(found),
            Answer::Unknown if self.does_without(&question, names, rules) => None,
            Answer::Unknown => return None,
            Answer::Needs(needed) => {
                self.wait = Some(Wait::Packages(needed));
                return None;
            }
        };
        let meant = found.clone();
        let meant = match meant.or_else(|| names.fallback(rules.packages, &question)) {
            Some(_) if !is_in_text && self.can_be_in_text(&question) => Err(CallGap::Unreadable {
                package: names.package_of_text().to_string(),
                error: "something above the call can define it, and is not read: a file with `#[macro_use]`, or what only the \
                    build script could bring"
                    .to_string(),
            }),
            Some(Meant::Elsewhere(elsewhere)) => Err(CallGap::from(elsewhere)),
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
        names: &Names,
    ) -> Option<Step> {
        let Call { index, builds, .. } = call;
        if rules.as_dependency.is_some() {
            let argument = call.source.text(call.argument.clone());
            match &meant {
                Err(_) => self.outside.push((question.clone(), argument.to_string())),
                Ok(Meant::Macro {
                    definition, home, ..
                }) => {
                    let can_declare = match home {
                        Home::Own(_) => names.can_declare(definition),
                        Home::Package(number) => rules.packages.can_declare(*number, definition),
                    };
                    if !can_declare && !names.has_declaration(argument) {
                        return None;
                    }
                }
                Ok(Meant::BuiltIn(_) | Meant::Elsewhere(_)) => {}
            }
        }
        let inner = match &meant {
            Err(CallGap::OtherPackage(_)) => self.calls_inside(&call, &question, names),
            _ => None,
        };
        let made = match meant {
            Ok(Meant::BuiltIn(built_in)) => {
                let made = match built_in {
                    BuiltIn::Include => self.include(&call, file, rules, names),
                    BuiltIn::CfgSelect => self.select(&call, file, rules, names),
                };
                match made {
                    Ok(Some((made, is_sure))) => {
                        let found = Expanded::BuiltIn(built_in);
                        let outcome = match is_sure {
                            true => CallOutcome::Expanded,
                            false => CallOutcome::ExpandedUnsure,
                        };
                        Ok((made, found, is_sure, outcome))
                    }
                    // Nothing in it is of use to others.
                    Ok(None) => return None,
                    Err(gap) => Err(gap),
                }
            }
            Ok(Meant::Macro {
                definition,
                is_sure,
                home,
            }) => {
                let made = self.expand(&call, &definition, home, file, rules, names);
                let is_guess = rules.is_guess(home);
                let outcome = outcome_of(is_sure, is_guess);
                // A macro that it defines is another one in another version.
                let is_sure = is_sure && !is_guess;
                made.map(|made| (made, Expanded::Rules(definition), is_sure, outcome))
            }
            Ok(Meant::Elsewhere(_)) => unreachable!("`meaning_of` gives it as a gap"),
            Err(gap) => Err(gap),
        };
        let expanded = made.and_then(|(made, found, is_sure, outcome)| {
            self.visit(call, made, file, rules)?;
            Ok((found, is_sure, outcome))
        });
        let (found, is_sure, outcome) = match expanded {
            Ok(expanded) => expanded,
            Err(gap) => {
                file.set_outcome(index, CallOutcome::Gap(gap));
                self.inner.extend(inner);
                return None;
            }
        };
        self.enter_call(is_sure);
        file.set_outcome(index, outcome);
        Some(Step::Called(Lookup {
            path: question.path,
            home: question.home,
            builds,
            found,
            is_sure,
        }))
    }

    /// The calls in the brackets of this one. `None` if there are none, if `impl` stands there too, or if one is of a macro in
    /// the text above.
    fn calls_inside(
        &self,
        call: &Call,
        question: &Question,
        names: &Names,
    ) -> Option<(usize, Vec<Question>)> {
        let text = call.source.text(call.argument.clone());
        let calls = calls_without_impl(text.parse().ok()?)?;
        let questions = calls.into_iter().map(|(mut path, start)| {
            let home = match &call.source {
                Source::File(_) => None,
                Source::Made(made) => made.crate_at(call.argument.start + start),
            };
            if home.is_some() {
                path.retain(|name| !name.is_empty());
                match path.len() {
                    1 => path.insert(0, DOLLAR_CRATE.to_string()),
                    _ => path[0] = DOLLAR_CRATE.to_string(),
                }
            } else if let Source::Made(made) = &call.source
                && path[0].is_empty()
            {
                let in_2015 = names.is_2015(question.module.target);
                let token = made.first_token(call.argument.start + start, in_2015);
                path.splice(..1, Front::read(Some(token)).words());
            }
            let inner = Question {
                path,
                home,
                ..question.clone()
            };
            let is_other = self.in_text(&inner).is_none() && !self.can_be_in_text(&inner);
            is_other.then_some(inner)
        });
        let questions: Vec<_> = questions.collect::<Option<_>>()?;
        (!questions.is_empty()).then_some((call.index, questions))
    }

    /// The same for the item that a derive gets, with its attributes. `None` also if a macro has made the item: its text does not
    /// say what `$crate` is.
    fn calls_beside(&self, derives: &Derives) -> Option<Vec<Question>> {
        let text = derives.text.as_ref().filter(|_| derives.level == 0)?;
        let calls = calls_in_item(text.parse().ok()?)?;
        let questions = calls.into_iter().map(|(path, _)| {
            let question = Question {
                module: self.module.clone(),
                path,
                home: None,
                builds: derives.builds,
                kind: NameKind::Bang,
            };
            let is_other = self.in_text(&question).is_none() && !self.can_be_in_text(&question);
            is_other.then_some(question)
        });
        let questions: Vec<_> = questions.collect::<Option<_>>()?;
        (!questions.is_empty()).then_some(questions)
    }

    /// The file that a call includes, and whether it is sure to be that one. `None` if a package that is only read for its macros has none in there.
    fn include(
        &self,
        call: &Call,
        file: &mut OpenFile,
        rules: &Rules,
        names: &Names,
    ) -> Result<Option<(Made, bool)>, CallGap> {
        let from = match &call.source {
            Source::Made(made) => made.included.as_ref().map(|found| found.path.as_path()),
            Source::File(_) => None,
        };
        let from = from.unwrap_or(file.path());
        let argument = call.source.text(call.argument.clone());
        let (path, is_sure) = include::file(argument, from, rules.package)?;
        let (included, text) = include::read(path.clone());
        let hash = included.hash;
        file.state.code_graph.macro_calls[call.index].included = Some(included);
        let text = text?;
        if rules.as_dependency.is_some() && !names.has_declaration(&text) {
            return Ok(None);
        }
        let tokens = Tokens::lex(&text, 0..text.len());
        let tokens = tokens.map_err(|error| CallGap::Items(error.to_string()))?;
        if let Some(included) = &mut file.state.code_graph.macro_calls[call.index].included {
            included.lines = lines_of(&tokens, &text);
        }
        let included = ReadFile {
            hash: hash.expect("a file that is read has a hash"),
            path,
        };
        let made = Made {
            tokens: tokens.without_origins(),
            marks: Vec::new(),
            argument: argument_of(call)?,
            included: Some(Arc::new(included)),
        };
        Ok(Some((made, is_sure)))
    }

    /// The arm of a `cfg_select!`. `None` as for [`Self::include`].
    fn select(
        &self,
        call: &Call,
        file: &mut OpenFile,
        rules: &Rules,
        names: &Names,
    ) -> Result<Option<(Made, bool)>, CallGap> {
        let argument = argument_of(call)?;
        let path = file.state.code_graph.macro_calls[call.index]
            .path
            .join("::");
        let active_cfg = file.state.active_cfg.clone();
        let selected = select::select(&argument, call.builds, &active_cfg, &path)?;
        file.add_undecided(selected.undecided);
        if rules.as_dependency.is_some() && !names.has_declaration(selected.tokens.text()) {
            return Ok(None);
        }
        let made = Made {
            tokens: selected.tokens,
            marks: call.source.marks().to_vec(),
            argument,
            included: None,
        };
        Ok(Some((made, !selected.is_open)))
    }

    fn expand(
        &self,
        call: &Call,
        definition: &Definition,
        home: Home,
        file: &mut OpenFile,
        rules: &Rules,
        names: &Names,
    ) -> Result<Made, CallGap> {
        let root = match home {
            Home::Own(_) => rules.package.root_path.normalize(),
            Home::Package(number) => rules.packages.folder(number),
        };
        let path = root.join(&definition.file().path);
        let is_elsewhere = path.normalize() != file.path().normalize();
        let recorded = &mut file.state.code_graph.macro_calls[call.index];
        recorded.definition = Some(UsedMacro {
            id: definition.id(),
            hash: definition.hash(),
            file: ReadFile {
                path,
                hash: definition.file().hash,
            },
            root,
        });
        if definition.has_own_names() && is_elsewhere && !has_same_names(definition.name()) {
            let error = "its names are those of another file".to_string();
            return Err(CallGap::Definition(error));
        }
        let edition = match home {
            Home::Own(target) => {
                let edition = edition_of(rules.package.targets[target].edition);
                match home == names.home(self.module.target) {
                    true => definition.edition(edition),
                    false => edition,
                }
            }
            Home::Package(number) => {
                recorded.package = Some(rules.packages.label(number));
                edition_of(rules.packages.edition(number))
            }
        };
        let read = definition.rules(edition);
        let read = read.map_err(|error| CallGap::Definition(error.clone()))?;
        let argument = argument_of(call)?;
        let mut marks = call.source.marks().to_vec();
        marks.push(ItemMark {
            call: recorded.id,
            edition,
        });
        let own = u32::try_from(marks.len()).expect("the depth of calls is limited");
        let made = read.expand_in(&argument, home.into(), &mut |_| Context(own));
        let made = made.map_err(|error| CallGap::Call(error.to_string()))?;
        // An item says which crate `$crate` is. Else it would mean one of the crate that has the call.
        let here = names.home(self.module.target);
        let made = made.with_crate_names(|package| {
            let home = Home::from(package);
            (home != here).then(|| names.crate_name(home, rules.packages))
        });
        Ok(Made {
            tokens: made,
            marks,
            argument,
            included: None,
        })
    }

    /// Visits what a call makes.
    fn visit(
        &mut self,
        call: Call,
        made: Made,
        file: &mut OpenFile,
        rules: &Rules,
    ) -> Result<(), CallGap> {
        let id = file.state.code_graph.macro_calls[call.index].id;
        let mut included = made.included;
        let (outer, outermost, level) = match call.source {
            Source::File(_) => {
                self.made = 0;
                (None, Arc::new(made.argument), 1)
            }
            Source::Made(outer) => {
                included = included.or_else(|| outer.included.clone());
                let (outermost, level) = (outer.outermost.clone(), outer.level + 1);
                (Some((outer, call.range)), outermost, level)
            }
        };
        self.made += made.tokens.len();
        if level > rules.deepest {
            return Err(CallGap::TooDeep(rules.deepest));
        }
        if self.made > LARGEST {
            return Err(CallGap::TooLarge(LARGEST));
        }
        let text = MadeText {
            call: id,
            index: call.index,
            tokens: made.tokens,
            marks: made.marks,
            outer,
            outermost,
            cfgs: call.site.own_cfgs.clone(),
            depth: call.site.scopes.len(),
            level,
            included,
            derived: None,
        };
        if call.is_type {
            let made = file
                .state
                .add_made_type(call.index, Arc::new(text), call.site);
            file.release_text();
            return made;
        }
        let place = MadePlace {
            owner: call.site.owner,
            in_extern_block: call.in_extern_block,
        };
        visit_made(text, &call.site, place, file)
    }
}

/// See [`IncludedFile::lines`].
fn lines_of(tokens: &Tokens, file: &str) -> Vec<(usize, usize)> {
    let mut lines = Vec::new();
    let (mut line, mut seen) = (1, 0);
    for (made, origin) in tokens.starts() {
        let at = origin.written().expect("the tokens are read from the file");
        line += file[seen..at].matches('\n').count();
        seen = at;
        if lines.last().is_none_or(|(_, last)| *last != line) {
            lines.push((made, line));
        }
    }
    lines
}

fn argument_of(call: &Call) -> Result<Tokens, CallGap> {
    let argument = call.source.tokens(call.argument.clone());
    argument.map_err(|error| CallGap::Call(error.to_string()))
}

/// Visits what a call made, where the call stands.
fn visit_made(
    text: MadeText,
    site: &Site,
    place: MadePlace,
    file: &mut OpenFile,
) -> Result<(), CallGap> {
    let text = Arc::new(text);
    file.state.source = Source::Made(text.clone());
    file.stand_at(site.clone());
    let around = text
        .included
        .as_ref()
        .map(|included| std::mem::replace(&mut file.state.file, included.clone()));
    let visited = visit_made_items(file, text.tokens.text(), place);
    if let Some(around) = around {
        file.state.file = around;
    }
    if visited.is_ok() {
        file.keep_made_text();
    }
    file.release_text();
    visited.map_err(|error| CallGap::Items(error.to_string()))
}

impl OpenFile {
    /// Lets the visitor go on at this place.
    fn stand_at(&mut self, site: Site) {
        self.state.current_module_path = site.module_path;
        self.state.current_primary_defn_scope = site.scopes;
        self.state.current_scope_cfgs = site.scope_cfgs;
        self.state.restated.has_made = false;
    }

    /// Keeps the text that a call made if an item that was just visited is not in the file. That of a file that is
    /// brought is kept in any case, since what is in it is found by its bytes there.
    fn keep_made_text(&mut self) {
        let Source::Made(made) = &self.state.source else {
            return;
        };
        let recorded = &mut self.state.code_graph.macro_calls[made.index];
        if self.state.restated.has_made || recorded.included.is_some() {
            recorded.made_text = Some(made.tokens.text().to_string());
            recorded.written = pieces_of(made);
        }
    }
}

/// A derive whose impl can be made.
enum KnownDerive<'a> {
    Builtin(BuiltinDerive),
    Modelled {
        derive: ModelledDerive,
        /// See [`Derives::text`].
        item: &'a str,
        package: String,
        /// See [`CallOutcome::ExpandedVersionGuess`].
        is_guess: bool,
    },
}

impl<'a> KnownDerive<'a> {
    /// `is_built_in`: whether a name in a `#[derive(..)]` beside the item means the derive of the standard library. `why`: if there
    /// is a record of it that cannot be read.
    fn new(
        derive: Result<BuiltinDerive, Elsewhere>,
        derives: &'a Derives,
        is_built_in: impl Fn(&str) -> bool,
        why: Option<CallGap>,
    ) -> Result<Self, CallGap> {
        let elsewhere = match derive {
            Ok(derive) => return Ok(Self::Builtin(derive)),
            Err(elsewhere) => elsewhere,
        };
        if let Elsewhere::Procedural {
            package,
            name,
            is_guess,
            is_compared: true,
            helpers: _,
        } = &elsewhere
            && let Some(derive) = ModelledDerive::find(package, name)
            && derive.writes().iter().all(|name| is_built_in(name))
            && let Some(item) = &derives.text
        {
            return Ok(Self::Modelled {
                derive,
                item,
                package: package.clone(),
                is_guess: *is_guess,
            });
        }
        Err(why.unwrap_or_else(|| elsewhere.into()))
    }

    /// The trait of the impl. A type can have one impl of it.
    fn implements(&self) -> &'static str {
        match self {
            Self::Builtin(derive) => derive.implements(),
            Self::Modelled { derive, .. } => derive.implements(),
        }
    }

    fn expand(
        self,
        derives: &Derives,
        beside: &Beside,
        compiler: Option<ComparedRustc>,
    ) -> Result<MadeByDerive, CallGap> {
        let refused = |fault: DeriveFault| CallGap::Derive(fault.to_string());
        let of_item = derives.fronts.clone().map_err(CallGap::Derive)?;
        let paths = |own| Some(PathsInDerive { own, of_item });
        Ok(match self {
            Self::Builtin(derive) => {
                let item = derives.item.as_ref();
                let item = item.map_err(|error| CallGap::Derive(error.clone()))?;
                let made = beside.expand(item, derive, compiler);
                let (text, code) = made.map_err(|error| refused(error.fault))?;
                MadeByDerive {
                    tokens: Tokens::unread(text),
                    marks: Vec::new(),
                    by: DerivedBy::Compiler(code),
                    // `std_path` in `rustc_expand/src/build.rs`
                    paths: paths(PathsOfDerive::Crate),
                    package: None,
                }
            }
            Self::Modelled {
                derive,
                item,
                package,
                is_guess,
            } => MadeByDerive {
                tokens: Tokens::unread(derive.expand(item).map_err(refused)?),
                marks: Vec::new(),
                by: DerivedBy::Package,
                paths: paths(derive.paths()),
                package: Some((package, is_guess)),
            },
        })
    }
}

/// The impls that one derive makes for an item.
struct MadeByDerive {
    tokens: Tokens,
    /// See [`MadeText::marks`].
    marks: Vec<ItemMark>,
    by: DerivedBy,
    /// See [`Derived::paths`].
    paths: Option<PathsInDerive>,
    /// The package that has the macro, if it is none of `std`, and whether the build can have another version of it.
    package: Option<(String, bool)>,
}

/// Visits what one derive has made for an item.
fn visit_derived(
    index: usize,
    made: MadeByDerive,
    derives: &Derives,
    file: &mut OpenFile,
) -> Result<CallOutcome, CallGap> {
    let call = &file.state.code_graph.macro_calls[index];
    let on = call.place.derives_on().expect("the call is a derive");
    let text = MadeText {
        call: call.id,
        index,
        tokens: made.tokens,
        marks: made.marks,
        outer: None,
        outermost: Arc::default(),
        cfgs: derives.site.own_cfgs.clone(),
        depth: derives.site.scopes.len(),
        level: derives.level + 1,
        derived: Some(Derived {
            by: made.by,
            item: on.into(),
            place: derives.site.owner.into(),
            params: derives.params.clone(),
            failed: derives.failed.clone(),
            paths: made.paths,
        }),
        included: None,
    };
    let place = MadePlace {
        owner: derives.site.owner,
        in_extern_block: false,
    };
    visit_made(text, &derives.site, place, file)?;
    let Some((package, is_guess)) = made.package else {
        return Ok(CallOutcome::Expanded);
    };
    let recorded = &mut file.state.code_graph.macro_calls[index];
    recorded.package = Some(package);
    Ok(match is_guess {
        true => CallOutcome::ExpandedVersionGuess,
        false => CallOutcome::Expanded,
    })
}

impl From<Elsewhere> for CallGap {
    fn from(elsewhere: Elsewhere) -> Self {
        match elsewhere {
            Elsewhere::Standard(package) | Elsewhere::StandardMacro { package, .. } => {
                Self::OtherPackage(package)
            }
            Elsewhere::NotOnDisk(package) => Self::NotOnDisk(package),
            Elsewhere::Procedural { package, name, .. } => Self::Procedural { package, name },
            Elsewhere::Missing(package) => Self::NotInPackage(package),
            Elsewhere::Unreadable { package, error } | Elsewhere::BehindUse { package, error } => {
                Self::Unreadable { package, error }
            }
            // Under another name nobody reads what stands in it.
            Elsewhere::NotAsked | Elsewhere::DeriveList => Self::NotFound,
            Elsewhere::Derive(_) => unreachable!("`Names::derive` returns it as a derive"),
        }
    }
}

fn pieces_of(made: &MadeText) -> Vec<WrittenPiece> {
    let pieces = made.tokens.pieces_of(&made.outermost).into_iter();
    let piece = |piece: Piece| WrittenPiece {
        made: piece.made,
        file: piece.file,
    };
    pieces.map(piece).collect()
}
