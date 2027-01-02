//! Macro calls in code: what their expansion has to know, and how what they make becomes a part of the tree.
//!
//! Which macro a call means and what it makes is found in `parser/expand/bodies.rs`. The design is
//! `docs/active/agents/2026-12-27_project-survey/design-body-macros.md`.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use ploke_mbe::{BuiltValue, Context, Edition, PackageIndex, StandardCrate, Tokens};
use proc_macro2::{Span, TokenStream};
use syn::parse::{ParseStream, Parser as _};

use super::super::ids::Maker;
use super::*;
use crate::parser::expand::{MadeText, words};
use crate::parser::nodes::MacroNodeId;
use crate::parser::visitor::inside;

/// What the expansion has to know of some code.
#[derive(Debug, Clone, Default)]
pub(in crate::parser) struct OpenCode {
    /// In the order of the text.
    pub(in crate::parser) calls: Vec<OpenCall>,
    /// What can say which macro a name means, each with the one before it. A place in the code is a [`Link`].
    pub(in crate::parser) links: Vec<(LinkKind, Link)>,
    /// Where the rules of each `macro_rules!` stand in the text that was read.
    pub(in crate::parser) rules: Vec<(MacroRulesId, Range<usize>)>,
    /// For each item with some.
    pub(in crate::parser) makers: Vec<OpenMakers>,
    pub(in crate::parser) item: Option<MadeItem>,
}

/// The attributes on one item that can make any impl as long as nobody looks up what they are.
#[derive(Debug, Clone)]
pub(in crate::parser) struct OpenMakers {
    pub(in crate::parser) all: Vec<OpenMaker>,
    /// Whether the user can have written an impl into what a derive gets, beside the code that is read.
    pub(in crate::parser) has_impl: bool,
    pub(in crate::parser) here: Link,
}

#[derive(Debug, Clone)]
pub(in crate::parser) struct OpenMaker {
    /// Its number in [`Code::attributes`].
    pub(in crate::parser) attribute: usize,
    /// The path of each derive, and where it starts in the text that was read. `None` for another attribute.
    pub(in crate::parser) derives: Option<Vec<(Vec<String>, usize)>>,
    /// The same for the attribute itself.
    pub(in crate::parser) path: (Vec<String>, usize),
    /// Whether an impl can stand in the brackets of the attribute.
    pub(in crate::parser) has_impl: bool,
}

/// On the way through the blocks that have items with nodes, in the order of the text. For the visitor, which makes the nodes.
pub(in crate::parser) enum InnerStep {
    /// See [`Block::number`].
    Enter(u32),
    /// Or a `use` or `macro_rules!` beside one: the item can name what they bring.
    Item(Box<syn::Item>),
    Leave,
}

/// The text of an item that a macro call around it has made.
#[derive(Debug, Clone)]
pub(in crate::parser) struct MadeItem {
    text: Arc<MadeText>,
    /// Where the piece that was parsed starts in it.
    text_start: usize,
    /// The words of locals and labels in the code that more than one has written: the macro and who calls it. Only they
    /// are told apart. For all others it makes no difference, and they keep their IDs.
    shared: HashSet<String>,
}

impl MadeItem {
    pub(in crate::parser) fn new(text: Arc<MadeText>, text_start: usize) -> Self {
        Self {
            text,
            text_start,
            shared: HashSet::new(),
        }
    }

    /// `bytes`: where the code stands.
    fn find_shared(&mut self, declared: &HashSet<String>, bytes: Range<usize>) {
        let bytes = self.text_start + bytes.start..self.text_start + bytes.end;
        let mut first: HashMap<&str, Context> = HashMap::new();
        for (token, context) in self.text.tokens.in_context(bytes) {
            for word in words(token) {
                let known = first.entry(word.text).or_insert(context);
                if *known != context && declared.contains(word.text) {
                    self.shared.insert(word.text.to_string());
                }
            }
        }
    }
}

/// The names of locals and labels in some code. All words in the brackets of a macro call can be one.
#[derive(Default)]
pub(super) struct Declared(HashSet<String>);

impl Declared {
    fn add(&mut self, token: &str) {
        self.0
            .extend(words(token).map(|word| word.text.to_string()));
    }
}

impl<'ast> Visit<'ast> for Declared {
    fn visit_pat_ident(&mut self, own: &'ast syn::PatIdent) {
        self.add(&own.ident.to_string());
        syn::visit::visit_pat_ident(self, own);
    }

    fn visit_label(&mut self, own: &'ast syn::Label) {
        self.add(&own.name.ident.to_string());
    }

    fn visit_macro(&mut self, own: &'ast syn::Macro) {
        self.add(&own.tokens.to_string());
    }
}

/// A number in [`OpenCode::links`]. `None` where only what is around the code counts.
pub(in crate::parser) type Link = Option<usize>;

#[derive(Debug, Clone)]
pub(in crate::parser) enum LinkKind {
    /// `macro_rules! name { .. }`
    Rules { id: MacroRulesId, name: String },
    /// `{ .. }`, whose imports hold in all of it.
    Block {
        imports: Vec<BlockImport>,
        /// The names of modules that it declares, and those of packages that not each build has.
        modules: Vec<String>,
    },
    /// A call that is a statement, by its number. A macro that it defines holds from here on.
    Call(usize),
    /// `mod name { .. }`. No import from around it holds in it.
    Module,
    /// Something here can define any macro.
    Unknown,
}

/// The start of a path whose next name is that of a package, whatever the modules of this one have. No name can be this.
pub(in crate::parser) const EXTERN_CRATE: &str = "extern crate";

#[derive(Debug, Clone)]
pub(in crate::parser) struct BlockImport {
    /// Starts with the word of a [`Front`], and with [`EXTERN_CRATE`] for `extern crate a`. That of `$crate::a` is
    /// [`DOLLAR_CRATE`] and `a`, as in `VisitorState::macro_path`.
    pub(in crate::parser) path: Vec<String>,
    /// The crate that `$crate` means, if it starts with it and is another one.
    pub(in crate::parser) home: Option<PackageIndex>,
    /// `None` for `*`.
    pub(in crate::parser) name: Option<String>,
    /// `a::{self}`: see `Brings::OnlyType`.
    pub(in crate::parser) is_only_type: bool,
}

/// A macro call that is not expanded yet.
#[derive(Debug, Clone)]
pub(in crate::parser) struct OpenCall {
    /// Its number among the macro calls of the code.
    pub(in crate::parser) number: usize,
    pub(super) stands: Stands,
    /// Starts with the word of a [`Front`]. For `$crate` see `Lowering::macro_path`.
    pub(in crate::parser) path: Vec<String>,
    /// Where the path starts in the text that was read.
    pub(in crate::parser) path_start: usize,
    /// What stands in the brackets.
    pub(in crate::parser) argument: Range<usize>,
    pub(in crate::parser) here: Link,
}

/// What a call stands for.
#[derive(Debug, Clone, Copy)]
pub(super) enum Stands {
    Expr,
    /// With the place that the value comes from.
    Pat(Origin),
    Type,
    /// Any number of statements and items.
    Statements {
        /// Its number among the blocks.
        block: Option<usize>,
    },
}

/// A call that has made a word. The word is another one than the same word outside of the macro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::parser) struct Mark {
    pub(in crate::parser) call: MacroCallId,
    /// See [`Hidden::definition`].
    pub(in crate::parser) definition: Option<MacroRulesId>,
    /// See [`Hidden::home`].
    pub(in crate::parser) home: Option<MacroNodeId>,
    /// The context of the word in the definition.
    pub(in crate::parser) inside: Context,
    /// That of the definition.
    pub(in crate::parser) edition: Edition,
}

#[derive(Default)]
pub(super) struct Made {
    /// The text that is read. `None` for written code.
    tokens: Option<Arc<Tokens>>,
    /// By [`Context`], from 1 on.
    marks: Vec<Mark>,
    /// By the word and the context.
    hidden: HashMap<(Name, Context), Name>,
    /// By the number of the call.
    statements: HashMap<usize, Vec<Statement>>,
    /// By the number of the block, for each that has calls as statements.
    blocks: HashMap<usize, More>,
}

/// What calls have added to a block.
#[derive(Default)]
struct More {
    items: Vec<Item>,
    imports: Vec<Import>,
    made_names: Vec<Name>,
    /// Whether some call in it is not expanded.
    has_failed: bool,
}

/// What an item in code is in the graph, if it gets a node: whether its name is that of a type, and that of a value.
pub(super) fn in_graph(item: &syn::Item) -> Option<(bool, bool)> {
    Some(match item {
        syn::Item::Const(_) | syn::Item::Static(_) | syn::Item::Fn(_) => (false, true),
        syn::Item::Struct(own) => (true, !matches!(own.fields, syn::Fields::Named(_))),
        syn::Item::Enum(_) | syn::Item::Union(_) | syn::Item::Type(_) | syn::Item::Trait(_) => {
            (true, false)
        }
        syn::Item::Impl(_) => (false, false),
        _ => return None,
    })
}

impl<'a> Lowering<'a> {
    /// `start`: what stands in front of the names in `path`, and the crate of a `$crate`. `None` if each part of a `{..}` says it.
    fn imports_of(
        &self,
        tree: &syn::UseTree,
        start: Option<(Front, Option<PackageIndex>)>,
        path: &mut Vec<String>,
        found: &mut Vec<BlockImport>,
    ) {
        let known = path.len();
        let start = start.or_else(|| self.front_in_use(tree));
        let is_only_type = match tree {
            syn::UseTree::Name(own) => own.ident == "self",
            syn::UseTree::Rename(own) => own.ident == "self",
            syn::UseTree::Path(_) | syn::UseTree::Group(_) | syn::UseTree::Glob(_) => false,
        };
        let name = match tree {
            syn::UseTree::Path(own) => {
                path.push(own.ident.to_string());
                self.imports_of(&own.tree, start, path, found);
                path.truncate(known);
                return;
            }
            syn::UseTree::Group(own) => {
                for tree in &own.items {
                    self.imports_of(tree, start, path, found);
                }
                return;
            }
            syn::UseTree::Name(own) if own.ident == "self" => path.last().cloned(),
            syn::UseTree::Name(own) => {
                path.push(own.ident.to_string());
                Some(own.ident.to_string())
            }
            syn::UseTree::Rename(own) => {
                if own.ident != "self" || path.is_empty() {
                    path.push(own.ident.to_string());
                }
                Some(own.rename.to_string())
            }
            syn::UseTree::Glob(_) => None,
        };
        let (front, home) = start.unwrap_or((Front::Nothing, None));
        let other = home.filter(|home| StandardCrate::from_index(*home).is_none());
        let (start, names, home) = match front {
            Front::Nothing | Front::Colons | Front::Root | Front::Packages | Front::Scope => {
                (front.words(), &path[..], None)
            }
            // The crate says which one it is, and not the name of its library.
            Front::Crate if other.is_some() => (front.words(), &path[1..], other),
            Front::Crate => (vec![EXTERN_CRATE.to_string()], &path[..], None),
        };
        found.push(BlockImport {
            path: [&start, names].concat(),
            home,
            name,
            is_only_type,
        });
        path.truncate(known);
    }
}

impl<'a> Lowering<'a> {
    /// Tells the words of the macro that made the item from those of its caller. `end`: where the code ends in the piece
    /// that was parsed.
    pub(super) fn stand_in(
        &mut self,
        item: Option<MadeItem>,
        end: usize,
        declare: impl FnOnce(&mut Declared),
    ) {
        if let Some(mut item) = item {
            // Without one, all of its words are from the same.
            if !item.text.marks.is_empty() {
                let mut declared = Declared::default();
                declare(&mut declared);
                item.find_shared(&declared.0, self.start..end);
            }
            self.go_on_in(item);
        }
    }

    fn go_on_in(&mut self, item: MadeItem) {
        let marks = item.text.marks.iter().map(|mark| Mark {
            call: mark.call.into(),
            definition: None,
            home: None,
            inside: Context::ROOT,
            edition: mark.edition,
        });
        self.made.marks = marks.collect();
        self.open.item = Some(item);
    }

    // ---- What the expansion has to know ----

    pub(super) fn link(&mut self, kind: LinkKind) {
        self.open.links.push((kind, self.here));
        self.here = Some(self.open.links.len() - 1);
    }

    /// The names of modules and imports that a block with these statements has.
    pub(super) fn link_block(&mut self, all: &[&syn::Stmt]) {
        let (mut imports, mut modules) = (Vec::new(), Vec::new());
        for statement in all {
            match statement {
                syn::Stmt::Item(syn::Item::Use(own)) if self.is_active(&own.attrs) => {
                    let start = own.leading_colon.map(|colons| {
                        let home = self.crate_at(colons.spans[0].byte_range().start);
                        (self.front(own.leading_colon), home)
                    });
                    self.imports_of(&own.tree, start, &mut Vec::new(), &mut imports);
                }
                syn::Stmt::Item(syn::Item::Mod(own)) => modules.push(own.ident.to_string()),
                syn::Stmt::Item(syn::Item::ExternCrate(own)) => {
                    let name = own.rename.as_ref().map_or(&own.ident, |(_, name)| name);
                    let has_cfg = |one: &syn::Attribute| {
                        one.path().is_ident("cfg") || one.path().is_ident("cfg_attr")
                    };
                    match own.attrs.iter().any(has_cfg) {
                        true => modules.push(name.to_string()),
                        false => imports.push(BlockImport {
                            path: vec![EXTERN_CRATE.to_string(), own.ident.to_string()],
                            home: None,
                            name: Some(name.to_string()),
                            is_only_type: false,
                        }),
                    }
                }
                _ => {}
            }
        }
        if !imports.is_empty() || !modules.is_empty() {
            self.link(LinkKind::Block { imports, modules });
        }
    }

    pub(super) fn link_rules(&mut self, id: MacroRulesId, name: &syn::Ident, rules: &syn::Macro) {
        self.open.rules.push((id, inside(&rules.delimiter)));
        let name = name.to_string();
        self.link(LinkKind::Rules { id, name });
    }

    pub(super) fn note_call(&mut self, call: &syn::Macro, stands: Stands) {
        self.open.calls.push(OpenCall {
            number: self.code.macro_calls.len(),
            stands,
            path: self.macro_path(&call.path),
            path_start: self.path_start(&call.path),
            argument: inside(&call.delimiter),
            here: self.here,
        });
    }

    /// Notes the attributes of an item that can be macros. One that is not noted stays a call of a macro that nobody knows.
    pub(super) fn note_makers(
        &mut self,
        item: &(impl ToTokens + syn::spanned::Spanned),
        attributes: &[syn::Attribute],
    ) {
        if !self.active_cfg.includes(&extract_cfg_strings(attributes)) {
            // rustc looks at each `cfg` before it calls a macro. In this build nothing in the item is there
            let item = self.at(item.span());
            for one in &mut self.code.attributes[self.first_attribute..] {
                let is_there = one.place.start < item.start || item.end < one.place.end;
                one.can_make_impl &= is_there;
                one.can_make_trait &= is_there;
            }
            return;
        }
        let mut all = Vec::new();
        for own in attributes {
            let place = self.at_some(span_of(own));
            let known = &self.code.attributes[self.first_attribute..];
            let Some(at) = known.iter().position(|one| one.place == place) else {
                continue;
            };
            // What a `cfg_attr` adds is not looked up
            if !known[at].can_make_impl || own.path().is_ident("cfg_attr") {
                continue;
            }
            let derives = match DerivePath::has_some(std::slice::from_ref(own)) {
                true => match DerivePath::all(std::slice::from_ref(own)) {
                    Ok(all) => Some(all.into_iter().map(|one| {
                        let start = one.bytes.start;
                        (self.with_front(one.names, start), start)
                    })),
                    Err(_) => continue,
                },
                false => None,
            };
            let path = own.path();
            all.push(OpenMaker {
                attribute: self.first_attribute + at,
                derives: derives.map(Iterator::collect),
                path: (self.macro_path(path), self.path_start(path)),
                has_impl: argument_can_have_impl(own.meta.to_token_stream()),
            });
        }
        if !all.is_empty() {
            self.open.makers.push(OpenMakers {
                all,
                has_impl: derived_can_have_impl(item.to_token_stream()),
                here: self.here,
            });
        }
    }

    /// What the attribute calls is known to make no impl for another type, and no trait if it `makes_no_trait`.
    pub(in crate::parser) fn is_harmless(&mut self, attribute: usize, makes_no_trait: bool) {
        let attribute = &mut self.code.attributes[attribute];
        attribute.can_make_impl = false;
        attribute.can_make_trait &= !makes_no_trait;
    }

    fn path_start(&self, path: &syn::Path) -> usize {
        let start = match path.leading_colon {
            Some(colons) => colons.spans[0],
            None => first_name(path),
        };
        start.byte_range().start
    }

    /// A call that is a statement.
    pub(super) fn statement_call(&mut self, call: &syn::Macro) -> ExprId {
        let number = self.code.macro_calls.len();
        let id = self.macro_call(call, Stands::Statements { block: None });
        self.link(LinkKind::Call(number));
        id
    }

    /// Tells the calls from this one on in which block they stand.
    pub(super) fn stand_in_block(&mut self, first: usize, number: usize) {
        for call in &mut self.open.calls[first..] {
            if let Stands::Statements { block, .. } = &mut call.stands {
                block.get_or_insert(number);
            }
        }
    }

    // ---- Whose word a name is ----

    /// The crate that `$crate` means, if it stands there.
    fn crate_at(&self, byte: usize) -> Option<PackageIndex> {
        let (tokens, start) = self.text_at(byte)?;
        tokens.crate_at(start)
    }

    /// The path of a macro or an attribute. Its front is that of a name also for `$crate`, whose crate is asked for by the place.
    fn macro_path(&self, path: &syn::Path) -> Vec<String> {
        self.with_front(AttributePath::names_of(path), self.path_start(path))
    }

    /// The same for names of which the first one is empty for `::name`. `start`: where they start in the text that was read.
    fn with_front(&self, mut names: Vec<String>, start: usize) -> Vec<String> {
        if names[0].is_empty() {
            let front = match Front::read(Some(self.first_token(start))) {
                Front::Crate => Front::Colons,
                front => front,
            };
            names.splice(..1, front.words());
        }
        names
    }

    fn first_token(&self, byte: usize) -> FirstToken {
        let in_2015 = self.in_2015;
        if let (None, Some(item)) = (&self.made.tokens, &self.open.item) {
            return item.text.first_token(item.text_start + byte, in_2015);
        }
        let edition = self.mark(self.context_at(byte)).map(|mark| mark.edition);
        FirstToken {
            is_crate: self.crate_at(byte).is_some(),
            is_2015: edition.map_or(in_2015, |own| own == Edition::E2015),
            in_2015,
        }
    }

    /// What stands in front of the names of a path with this `::`.
    pub(super) fn front(&self, colons: Option<syn::Token![::]>) -> Front {
        Front::read(colons.map(|colons| self.first_token(colons.spans[0].byte_range().start)))
    }

    /// The same for a `use` or a part of one without `::`, and the crate of a `$crate`. `None` for `*`, and if each of its parts has
    /// its own.
    pub(super) fn front_in_use(
        &self,
        tree: &syn::UseTree,
    ) -> Option<(Front, Option<PackageIndex>)> {
        let first = match tree {
            syn::UseTree::Path(own) => &own.ident,
            syn::UseTree::Name(own) => &own.ident,
            syn::UseTree::Rename(own) => &own.ident,
            syn::UseTree::Group(_) | syn::UseTree::Glob(_) => return None,
        };
        let start = first.span().byte_range().start;
        let (home, token) = (self.crate_at(start), self.first_token(start));
        Some((Front::read_in_use(&first.to_string(), token), home))
    }

    /// The text that was parsed, and where in it this is.
    fn text_at(&self, byte: usize) -> Option<(&Tokens, usize)> {
        match (&self.made.tokens, &self.open.item) {
            (Some(tokens), _) => Some((tokens, byte)),
            (None, Some(item)) => Some((&item.text.tokens, item.text_start + byte)),
            (None, None) => None,
        }
    }

    /// A name that can be one of a local variable or label.
    pub(super) fn local_name(&mut self, name: &syn::Ident) -> Name {
        self.local_word(&name.to_string(), name.span())
    }

    pub(super) fn local_word(&mut self, word: &str, span: Span) -> Name {
        let name = self.word(word);
        let context = self.context_at(span.byte_range().start);
        self.in_context(name, word, context)
    }

    fn context_at(&self, byte: usize) -> Context {
        let text = self.text_at(byte);
        text.map_or(Context::ROOT, |(tokens, start)| tokens.context_at(start))
    }

    /// That of the macro that has written the word there, as `Span::edition` in rustc.
    pub(super) fn edition_at(&self, span: Span) -> Option<Edition> {
        let context = self.context_at(span.byte_range().start);
        self.mark(context).map(|mark| mark.edition)
    }

    fn in_context(&mut self, name: Name, word: &str, context: Context) -> Name {
        let Some(at) = (context.0 as usize).checked_sub(1) else {
            return name;
        };
        if let Some(item) = &self.open.item
            && at < item.text.marks.len()
            && !item.shared.contains(word)
        {
            return name;
        }
        if let Some(known) = self.made.hidden.get(&(name, context)) {
            return *known;
        }
        let Mark {
            call,
            definition,
            home,
            inside,
            ..
        } = self.made.marks[at];
        let inside = self.in_context(name, word, inside);
        let hidden = self.ids.hidden(inside, call);
        self.code.names.push(hidden, word.into(), ());
        let of = Hidden {
            definition,
            home,
            inside,
        };
        self.code.hidden.push(hidden, of, ());
        self.made.hidden.insert((name, context), hidden);
        hidden
    }

    // ---- What calls have made ----

    /// Goes on with code that has been read. `open` then gets what is in the text that calls have made.
    pub(in crate::parser) fn resume(
        code: Code,
        open: &OpenCode,
        package: (&'a ActiveCfg, bool),
    ) -> Self {
        let owner = code.owner;
        let mut lowering = Self::new(owner, 0, package, TokenStream::new());
        let names = code.names.iter();
        let names = names.filter(|(name, _)| code.hidden(*name).is_none());
        lowering.known = names.map(|(name, word)| (word.clone(), name)).collect();
        lowering.code = code;
        lowering.open.links = open.links.clone();
        if let Some(item) = &open.item {
            lowering.go_on_in(item.clone());
            let marks = (1..).zip(&lowering.made.marks);
            for (number, mark) in marks {
                for (name, hidden) in lowering.code.hidden.iter() {
                    if lowering.ids.hidden(hidden.inside, mark.call) == name {
                        let known = (hidden.inside, Context(number));
                        lowering.made.hidden.insert(known, name);
                    }
                }
            }
        }
        lowering
    }

    pub(in crate::parser) fn links(&self) -> &[(LinkKind, Link)] {
        &self.open.links
    }

    /// The calls and definitions in the text that was read last.
    pub(in crate::parser) fn take_open(&mut self) -> OpenCode {
        OpenCode {
            calls: std::mem::take(&mut self.open.calls),
            links: Vec::new(),
            rules: std::mem::take(&mut self.open.rules),
            makers: std::mem::take(&mut self.open.makers),
            item: None,
        }
    }

    pub(in crate::parser) fn id_of(&self, call: &OpenCall) -> MacroCallId {
        self.code.macro_calls.ids[call.number]
    }

    pub(in crate::parser) fn mark(&self, context: Context) -> Option<&Mark> {
        let at = (context.0 as usize).checked_sub(1)?;
        self.made.marks.get(at)
    }

    /// The context of a word that the call makes.
    pub(in crate::parser) fn context(&mut self, mark: Mark) -> Context {
        let marks = &mut self.made.marks;
        let mut known = marks.iter().rev().take_while(|one| one.call == mark.call);
        let number = match known.position(|one| *one == mark) {
            Some(back) => marks.len() - back,
            None => {
                marks.push(mark);
                marks.len()
            }
        };
        Context(u32::try_from(number).expect("code has fewer than 2^32 calls"))
    }

    /// Puts what a call has made into the tree. `start`: where the owner starts in the text of the outermost call. Gives the
    /// place after it, for the macros that it defines.
    pub(in crate::parser) fn put(
        &mut self,
        call: &OpenCall,
        tokens: Arc<Tokens>,
        start: usize,
    ) -> Result<Link, NotExpanded> {
        let read = Read::new(call.stands, tokens.text()).ok_or(NotExpanded::Result)?;
        let first = self.code.counts();
        let around = self.code.macro_calls.places[call.number];
        self.ids = Maker::of_call(self.code.owner, self.id_of(call), read.tokens);
        self.made.tokens = Some(tokens.clone());
        self.start = 0;
        self.here = call.here;
        self.attributes(read.attributes);
        let made = match (read.code, call.stands) {
            (Syntax::Expr(own), _) => Expanded::Expr(self.expr(&own)),
            (Syntax::Type(own), _) => Expanded::Type(self.ty(&own)),
            (Syntax::Pat(own), Stands::Pat(from)) => Expanded::Pat(self.pat_from(from, &own)),
            (Syntax::Pat(own), _) => Expanded::Pat(self.pat(&own)),
            (Syntax::Statements(all), _) => {
                self.put_statements(call, all);
                Expanded::Statements
            }
        };
        self.code.macro_calls.all[call.number].made = made;

        // A place is known if it starts and ends in what somebody wrote. Else it is that of the call
        self.code.move_places(&first, |place| {
            let written = || {
                let last = place.end.checked_sub(1)?;
                let from = tokens
                    .written_at(place.start as usize)?
                    .checked_sub(start)?;
                let to = (tokens.written_at(last as usize)? + 1).checked_sub(start)?;
                (from < to).then_some(BodyPlace {
                    start: from as u32,
                    end: to as u32,
                })
            };
            written().unwrap_or(around)
        });
        Ok(self.here)
    }

    fn put_statements(&mut self, call: &OpenCall, mut all: Vec<syn::Stmt>) {
        // As in rustc, `f!()` at the end of what a macro made is a statement, and so it can make some, too
        if let Some(syn::Stmt::Expr(syn::Expr::Macro(last), None)) = all.last() {
            let syn::ExprMacro { attrs, mac } = last.clone();
            let semi_token = None;
            *all.last_mut().expect("it was just there") = syn::Stmt::Macro(syn::StmtMacro {
                attrs,
                mac,
                semi_token,
            });
        }
        let Parts {
            items,
            imports,
            statements,
            made_names,
        } = self.statements(&all.iter().collect::<Vec<_>>(), false);
        let more = self.block_with(call).expect("it stands in a block");
        more.items.extend(items);
        more.imports.extend(imports);
        more.made_names.extend(made_names);
        self.keep_statements(call, statements);
        if let Stands::Statements { block: Some(block) } = call.stands {
            self.stand_in_block(0, block);
        }
    }

    fn keep_statements(&mut self, call: &OpenCall, statements: Vec<Statement>) {
        self.made.statements.insert(call.number, statements);
    }

    /// What is added to the block in which the call is a statement.
    fn block_with(&mut self, call: &OpenCall) -> Option<&mut More> {
        match call.stands {
            Stands::Statements { block } => {
                let block = block.expect("the block has been read");
                Some(self.made.blocks.entry(block).or_default())
            }
            Stands::Expr | Stands::Pat(_) | Stands::Type => None,
        }
    }

    /// The same for a call whose value the compiler knows.
    pub(in crate::parser) fn put_value(
        &mut self,
        call: &OpenCall,
        value: BuiltValue,
    ) -> Result<(), NotExpanded> {
        if let Stands::Pat(_) | Stands::Type = call.stands {
            return Err(NotExpanded::Result);
        }
        let place = self.code.macro_calls.places[call.number];
        self.ids = Maker::of_call(self.code.owner, self.id_of(call), TokenStream::new());
        let id = self.ids.part(BodyPlace { start: 0, end: 0 });
        let code = self.push(id, Expr::Literal(Literal::Built(value)), place, place);
        let made = match self.block_with(call) {
            None => Expanded::Expr(code),
            Some(_) => {
                let end = StatementEnd::Value;
                self.keep_statements(call, vec![Statement::Expr { code, end }]);
                Expanded::Statements
            }
        };
        self.code.macro_calls.all[call.number].made = made;
        Ok(())
    }

    /// The arms of a `cfg_select!` that another build takes, each with its conditions.
    /// `is_open`: nobody knows which arm it is.
    pub(in crate::parser) fn leave_out(
        &mut self,
        call: &OpenCall,
        arms: Vec<Vec<String>>,
        is_open: bool,
    ) {
        let place = self.code.macro_calls.places[call.number];
        self.code.in_one.extend(is_open.then_some(place));
        let arms = arms.into_iter().map(|conditions| LeftOut {
            place,
            conditions: conditions.into_iter().map(String::into).collect(),
        });
        self.code.left_out.extend(arms);
    }

    pub(in crate::parser) fn put_nothing(&mut self, call: &OpenCall, why: NotExpanded) {
        self.code.macro_calls.all[call.number].made = Expanded::Not(why);
        if let Some(block) = self.block_with(call) {
            block.has_failed = true;
        }
    }

    /// The code with all that was put into it.
    pub(in crate::parser) fn close(mut self) -> Code {
        self.sort();
        let mut blocks = std::mem::take(&mut self.code.blocks.all);
        for (number, more) in std::mem::take(&mut self.made.blocks) {
            let block = &mut blocks[number];
            let mut statements = Vec::new();
            for statement in std::mem::take(&mut block.statements) {
                self.with_made(statement, &mut statements);
            }
            only_last_is_value(&mut statements, false);
            block.statements = statements.into();
            let add = |old: &mut Box<[Item]>| {
                let mut all = std::mem::take(old).into_vec();
                all.extend(more.items);
                *old = all.into();
            };
            add(&mut block.items);
            let mut imports = std::mem::take(&mut block.imports).into_vec();
            imports.extend(more.imports);
            block.imports = imports.into();
            // If all are expanded, nothing in the block is unknown
            let mut names = std::mem::take(&mut block.made_names).into_vec();
            if more.has_failed {
                names.extend(more.made_names);
                let mut seen = HashSet::new();
                names.retain(|name| seen.insert(*name));
                block.made_names = names.into();
            }
        }
        self.code.blocks.all = blocks;
        self.code
    }

    /// The statement, and after it those that it has made.
    fn with_made(&mut self, mut statement: Statement, all: &mut Vec<Statement>) {
        let mut made = Vec::new();
        if let Statement::Expr { code, end } = &mut statement
            && let Expr::Macro(call) = self.code[*code]
            && let Some(number) = self.code.macro_calls.find(call)
            && let Some(own) = self.made.statements.remove(&number)
        {
            made = own;
            // The `;` after the call ends the last one
            if let (StatementEnd::Semicolon, Some(Statement::Expr { end, .. })) =
                (*end, made.last_mut())
            {
                *end = StatementEnd::Semicolon;
            }
            *end = StatementEnd::Semicolon;
        }
        all.push(statement);
        for statement in made {
            self.with_made(statement, all);
        }
    }
}

/// What a call has made, as `syn` reads it.
struct Read {
    tokens: TokenStream,
    code: Syntax,
    attributes: Attributes,
}

enum Syntax {
    Expr(syn::Expr),
    Pat(syn::Pat),
    Type(syn::Type),
    Statements(Vec<syn::Stmt>),
}

impl Read {
    /// `None` if it is not what can stand there.
    fn new(stands: Stands, text: &str) -> Option<Self> {
        let mut tokens: TokenStream = text.parse().ok()?;
        let mut attributes = Attributes::new(false);
        let code = match stands {
            Stands::Expr => {
                // rustc allows a `;` there
                let read = |input: ParseStream| {
                    let code: syn::Expr = input.parse()?;
                    input.parse::<Option<syn::Token![;]>>()?;
                    Ok(code)
                };
                let code = read.parse2(tokens.clone()).ok()?;
                attributes.visit_expr(&code);
                Syntax::Expr(code)
            }
            Stands::Pat(_) => {
                let code = syn::Pat::parse_multi_with_leading_vert.parse2(tokens.clone());
                let code = code.ok()?;
                attributes.visit_pat(&code);
                Syntax::Pat(code)
            }
            Stands::Type => {
                let code = syn::parse2(tokens.clone()).ok()?;
                attributes.visit_type(&code);
                Syntax::Type(code)
            }
            Stands::Statements { .. } => {
                let mut code = syn::Block::parse_within.parse2(tokens.clone());
                if code.is_err() {
                    // The last one needs no `;`, also if it is a `let`
                    tokens = format!("{text};").parse().ok()?;
                    code = syn::Block::parse_within.parse2(tokens.clone());
                }
                let code = code.ok()?;
                code.iter().for_each(|one| attributes.visit_stmt(one));
                Syntax::Statements(code)
            }
        };
        Some(Self {
            tokens,
            code,
            attributes,
        })
    }
}
