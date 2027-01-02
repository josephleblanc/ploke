//! What a path in the code means.
//!
//! The scopes of the code come first, from the inside out, as the ribs of `rustc_resolve::late`. Then those of the module,
//! with the same lookup as for types. `Lamp::name` is a question about the type `Lamp`, for [`Impls::item`].

use std::borrow::Cow;
use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use ploke_core::Answer;

use super::super::super::impls::{
    self, AssocId, Called, Candidates, CodeOwner, CodePlace, CodeSite, ConstText, Declared, Doubt,
    FieldTypes, Impls, Literal as Value, Method, Missing, OpenId, OutsideMethod, Runs, Scheme,
    TraitRef, Ty, WrittenArg,
};

use super::types::{CodeStart, ItemAt, Named, OfItem, TypeGap};
use super::*;
use crate::parser::bodies::BlockKey;
use crate::parser::code::{
    self, Args, Block, BlockKind, Brings, Code, DOLLAR_CRATE, Expanded, ExprId, Front, Item,
    ItemKind, Literal, Name, Operator, OperatorKind, Path, Statement, StatementEnd,
};
use crate::parser::code::{
    BlockId, Expr, Import, LocalId, MacroRulesId, PathId, PathStart, TypeRef, TypeRefId,
};
use crate::parser::nodes::{OrdinaryTypeDefId, TraitNodeId};
use crate::resolve::unresolved::{
    outside::{Hidden, OutsideGlob},
    traits_here::{InFront, TraitsHere},
};

/// What is written and not read.
pub(super) const UNREAD: Ty = Ty::UNREAD;

/// Imports in code that lead to each other.
const MAX_IMPORTS: usize = 32;

/// A scope in the code.
#[derive(Clone, Copy)]
pub(super) enum Rib<'g> {
    Local(LocalId),
    /// Its items and imports hold in all of it.
    Block(BlockId),
    /// From here outwards, what this macro has made means what holds here.
    Macro(MacroRulesId),
    /// Generic parameters of an item in the code.
    Params(&'g [Name]),
    /// The impl or trait in the code that says what `Self` is.
    Header(&'g Item),
    /// The local names, parameters and `Self` around an item do not hold in it.
    Wall,
    /// Of what is around a module, nothing holds in it.
    Module,
}

/// What a path means for the code that has it.
pub(super) enum Meaning {
    Leads(Leads),
    Local(LocalId),
    /// A generic parameter, or a type of the language.
    NoItem,
}

/// Where a path ends.
#[derive(Clone)]
pub(super) enum End<'g> {
    Local(LocalId),
    Own(Importable),
    /// `Self` in an impl or trait of the graph.
    OwnSelf,
    /// A generic parameter of the owner, or of the impl or trait around it.
    Param(impls::Arg),
    Builtin(String),
    /// An item in the code.
    Code(&'g Item),
    /// A function in an `extern` block in the code.
    Foreign(String),
    CodeParam,
    Header(&'g Item),
    /// All that it can mean in other packages.
    Outside(Vec<OutsidePath>),
    /// `of::name`, where `of` is no module.
    Member(Box<End<'g>>, String),
    /// One of these.
    Either(Vec<End<'g>>),
    Gap(BodyCause),
}

impl End<'_> {
    /// Whether it is a built-in type or something in one.
    fn is_built_in(&self) -> bool {
        match self {
            End::Member(of, _) => of.is_built_in(),
            end => matches!(end, End::Builtin(_)),
        }
    }

    /// Whether it is certain that the name has no meaning there, so that a scope further out can give it one.
    fn is_nothing(&self) -> bool {
        let End::Gap(BodyCause::Name(cause)) = self else {
            return false;
        };
        is_nothing(cause)
    }

    /// Whether no other glob import can have the name in the same build.
    fn is_sure(&self) -> bool {
        match self {
            End::Outside(_) | End::Gap(_) | End::Either(_) => false,
            End::Member(of, _) => of.is_sure(),
            _ => true,
        }
    }

    fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (End::Own(own), End::Own(other)) => own == other,
            (End::Code(own), End::Code(other)) => std::ptr::eq(*own, *other),
            (End::Outside(own), End::Outside(other)) => own == other,
            _ => false,
        }
    }
}

fn is_nothing(cause: &Cause) -> bool {
    matches!(cause, Cause::NotFound { .. } | Cause::OtherKind(_))
}

/// What a use leads to, and what may be missing.
#[derive(Default)]
pub(super) struct Leads {
    pub(super) found: Vec<Lead>,
    pub(super) gaps: Vec<BodyCause>,
    /// What the lookup of the item of a type says about it, if just one can be meant.
    pub(super) one: Option<Box<Method>>,
}

impl From<Option<Leads>> for Meaning {
    fn from(leads: Option<Leads>) -> Self {
        leads.map_or(Self::NoItem, Self::Leads)
    }
}

impl Leads {
    pub(super) fn one(to: LeadTo) -> Self {
        Self {
            found: vec![Lead { how: How::One, to }],
            ..Self::default()
        }
    }

    pub(super) fn gap(cause: BodyCause) -> Self {
        Self {
            gaps: vec![cause],
            ..Self::default()
        }
    }

    fn one_of(all: Vec<LeadTo>) -> Self {
        let how = match all.len() {
            1 => How::One,
            _ => How::OneOf,
        };
        let found = all.into_iter().map(|to| Lead { how, to });
        Self {
            found: found.collect(),
            ..Self::default()
        }
    }

    /// Whether nothing but an item of the standard library can be meant. `Debug` is no name of the prelude, only its derive is.
    pub(super) fn is_of_std(&self) -> bool {
        let is_std = |lead: &Lead| match &lead.to {
            LeadTo::Outside(path) => ["std", "core", "alloc"].contains(&&path[0][..]),
            LeadTo::Item(_) | LeadTo::Elsewhere(_) | LeadTo::InCode | LeadTo::Foreign(_) => false,
        };
        let is_missing = |gap: &BodyCause| matches!(gap, BodyCause::Name(Cause::NotFound { .. }));
        self.found.iter().all(is_std) && self.gaps.iter().all(is_missing)
    }

    /// One of these or of `other`.
    pub(super) fn or(mut self, other: Self) -> Self {
        let is_any = |lead: &Lead| lead.how == How::AnyImpl;
        for lead in other.found {
            let is_same = |own: &&mut Lead| own.to == lead.to && is_any(own) == is_any(&lead);
            match self.found.iter_mut().find(is_same) {
                // Two impls of one trait have the same path, and only one of them runs nothing.
                Some(own) if own.how == How::Quiet => own.how = lead.how,
                Some(_) => {}
                None => self.found.push(lead),
            }
        }
        if self.found.len() > 1 {
            let all = self.found.iter_mut();
            all.filter(|lead| matches!(lead.how, How::One | How::Quiet))
                .for_each(|lead| lead.how = How::OneOf);
        }
        self.gaps.extend(other.gaps);
        self.one = None;
        self
    }
}

/// The names of one target.
pub(super) struct Names<'r, 'a> {
    pub(super) names: &'r TypeRelationResolver<'a>,
    pub(super) impls: &'r Impls<'a>,
    pub(super) enums: &'r HashMap<EnumNodeId, &'a EnumNode>,
    /// Constants and the like whose name does not start with a capital.
    pub(super) small: &'r HashSet<&'a str>,
    pub(super) values: &'r Values,
    pub(super) elsewhere: &'r Elsewhere<'r>,
}

/// What the graph says about constants and variants.
#[derive(Default)]
pub(super) struct Values {
    /// The types of consts and statics.
    pub(super) types: HashMap<PrimaryNodeId, OrdinaryTypeUseId>,
    pub(super) enums: HashMap<VariantNodeId, EnumNodeId>,
}

/// A struct, or a variant of an enum by its own name, whatever the code calls it.
#[derive(Debug, Clone)]
pub(super) struct Constructor {
    pub(super) of: Ty,
    pub(super) variant: Option<String>,
    /// Whether the code names the struct or enum, and not `Self` or an alias, and no lifetime. Then each lifetime in its fields
    /// is a new one.
    pub(super) is_itself: bool,
}

/// Where the code of an owner stands.
pub(super) struct Site<'r> {
    pub(super) owner: CodeOwner,
    /// `None` for a procedural macro, which has no parameters and no `Self`.
    pub(super) context: Option<ResolutionContext>,
    pub(super) user: Place<'r>,
}

/// `<..>` after the last name of a path, and after the one before it.
#[derive(Clone, Copy, Default)]
struct PathArgs<'g> {
    own: Option<&'g Args>,
    of: Option<&'g Args>,
}

/// The names in the code of one owner.
pub(super) struct Scope<'w, 'r, 'a, 'g> {
    names: &'w Names<'r, 'a>,
    site: Site<'r>,
    pub(super) code: &'g Code,
    pub(super) ribs: Vec<Rib<'g>>,
    /// The traits and bounds that hold for the owner, and for the blocks in it that import something.
    around: OnceCell<Rc<CodeSite<'a>>>,
    inside: RefCell<HashMap<BlockId, Rc<CodeSite<'a>>>>,
    /// The same for the impls in it that have no node.
    headers: RefCell<HashMap<*const Item, Rc<CodeSite<'a>>>>,
}

/// What changes the traits in scope for the code in it.
#[derive(Clone, Copy)]
enum InnerSite<'g> {
    Block(BlockId),
    /// An impl without a node, with its trait.
    Impl(&'g Item, Option<PathId>),
}

/// The traits that something brings into scope.
#[derive(Default)]
struct Brought {
    own: Vec<TraitNodeId>,
    /// Paths to other packages. Each may be a trait.
    outside: Vec<OutsidePath>,
    globs: Vec<OutsideGlob>,
    in_one: Vec<TraitsHere>,
}

type Known<T> = Result<T, SynParserError>;

fn is_in(item: &Item, namespace: Namespace) -> bool {
    let (is_type, is_value) = match &item.kind {
        ItemKind::Function(_) | ItemKind::Value { .. } => (false, true),
        ItemKind::Struct { is_value, .. } => (true, *is_value),
        ItemKind::Enum(_)
        | ItemKind::Union(_)
        | ItemKind::Type { .. }
        | ItemKind::Trait { .. }
        | ItemKind::Module(_) => (true, false),
        ItemKind::InGraph { is_type, is_value } => (*is_type, *is_value),
        // An `extern crate` is looked up as an import, and the names of the others are no items.
        ItemKind::ExternCrate { .. }
        | ItemKind::Impl { .. }
        | ItemKind::Foreign(_)
        | ItemKind::Unread => (false, false),
    };
    match namespace {
        Namespace::Type => is_type,
        Namespace::Value => is_value,
        Namespace::Macro => false,
    }
}

/// `end`, or the item `rest` of it.
fn after<'g>(end: End<'g>, rest: &[String]) -> End<'g> {
    let rest = rest.iter();
    rest.fold(end, |of, name| End::Member(of.into(), name.clone()))
}

fn built_in<'g>(path: &[String]) -> End<'g> {
    after(End::Builtin(path[0].clone()), &path[1..])
}

/// `std::mem`. In the standard library, only the built-in types in `primitive` have a name in small letters besides modules.
fn is_std_module(path: &[String]) -> bool {
    let is_std = ["std", "core", "alloc"].contains(&&path[0][..]);
    let is_small = |name: &String| name.starts_with(char::is_lowercase);
    is_std
        && path.last().is_some_and(is_small)
        && path[1..].first().is_none_or(|own| own != "primitive")
}

fn target_of(id: AssocId) -> LeadTo {
    LeadTo::Item(match id {
        AssocId::Method(id) => BodyTargetId::Method(id),
        AssocId::Const(id) => BodyTargetId::AssocConst(id),
    })
}

/// Where a path starts that has `self` or `super` in front.
enum Start<'p, 'g> {
    /// In the module of the owner, or anywhere if it has neither.
    Owner(Cow<'p, [String]>),
    /// In a module in the code, whose block is the last scope. The rest of the path follows.
    Code(&'p [Rib<'g>], &'p [String]),
}

/// `super` in a module that stands in a function is the module of the function, as blocks do not count.
fn start_in<'p, 'g>(ribs: &'p [Rib<'g>], path: &'p [String]) -> Start<'p, 'g> {
    let mut rest = path;
    let mut end = ribs.len();
    loop {
        let module = ribs[..end]
            .iter()
            .rposition(|rib| matches!(rib, Rib::Module));
        let Some(module) = module else {
            break;
        };
        match rest.split_first() {
            Some((word, more)) if word == "super" => (rest, end) = (more, module),
            // Its block comes right after it
            Some((word, more)) if word == "self" => return Start::Code(&ribs[..module + 2], more),
            _ if rest.len() < path.len() => return Start::Code(&ribs[..module + 2], rest),
            _ => return Start::Owner(path.into()),
        }
    }
    if rest.len() == path.len() {
        return Start::Owner(path.into());
    }
    let own = std::iter::once("self".to_string());
    Start::Owner(own.chain(rest.iter().cloned()).collect::<Vec<_>>().into())
}

impl<'w, 'r, 'a, 'g> Scope<'w, 'r, 'a, 'g> {
    pub(super) fn new(names: &'w Names<'r, 'a>, site: Site<'r>, code: &'g Code) -> Self {
        Self {
            names,
            site,
            code,
            ribs: Vec::new(),
            around: OnceCell::new(),
            inside: RefCell::default(),
            headers: RefCell::default(),
        }
    }

    fn text(&self, name: Name) -> &'g str {
        self.code.text(name)
    }

    /// The names of `path`, with the word of its [`Front`].
    pub(super) fn written(&self, path: &'g Path) -> Vec<&'g str> {
        let front = match path.start {
            PathStart::Names(front) | PathStart::Trait { front, .. } => front,
            PathStart::Type(_) => Front::Nothing,
        };
        let names = path.names.iter().map(|name| self.text(*name));
        front.word().into_iter().chain(names).collect()
    }

    fn names_of(&self, path: &'g Path) -> Vec<String> {
        let names = self.written(path).into_iter();
        names.map(str::to_string).collect()
    }

    // ---- Where a path ends ----

    /// `first`: the first name as it stands in the code. Without it no local name, parameter or `Self` of the code can be
    /// meant.
    fn find(
        &self,
        ribs: &[Rib<'g>],
        (path, namespace): (&[String], Namespace),
        first: Option<Name>,
        open: &mut Vec<(BlockId, usize)>,
    ) -> Known<End<'g>> {
        let is_name = match &path[0][..] {
            "" | "crate" | "super" | DOLLAR_CRATE => false,
            "self" => path.len() == 1 && namespace == Namespace::Value,
            _ => true,
        };
        if !is_name {
            return match start_in(ribs, path) {
                Start::Owner(path) => self.in_modules(&path, namespace),
                Start::Code(_, []) => Ok(End::Gap(BodyCause::InBody)),
                Start::Code(ribs, path) => self.find(ribs, (path, namespace), None, open),
            };
        }
        if let Some(end) = self.in_code(ribs, (path, namespace), first, open)? {
            return Ok(end);
        }
        let hidden = first.and_then(|name| self.code.hidden(name));
        let home = hidden.and_then(|hidden| self.names.names.names.around_macro(hidden.home?));
        if let Some(user) = home {
            let site = Site {
                owner: self.site.owner,
                context: None,
                user,
            };
            return Scope::new(self.names, site, self.code).in_modules(path, namespace);
        }
        self.in_modules(path, namespace)
    }

    /// `None` if no scope of the code has the name.
    fn in_code(
        &self,
        ribs: &[Rib<'g>],
        asked: (&[String], Namespace),
        first: Option<Name>,
        open: &mut Vec<(BlockId, usize)>,
    ) -> Known<Option<End<'g>>> {
        let mut maybe = Vec::new();
        let found = self.in_ribs(ribs, asked, first, open, &mut maybe)?;
        if maybe.is_empty() {
            return Ok(found);
        }
        let around = match found {
            Some(end) => end,
            None => self.in_modules(asked.0, asked.1)?,
        };
        if !around.is_nothing() {
            maybe.push(around);
        }
        Ok(self.one_of(maybe))
    }

    /// `ends` are all that a name can mean, each in another build or as far as is known.
    fn one_of(&self, ends: Vec<End<'g>>) -> Option<End<'g>> {
        let mut all: Vec<End<'g>> = Vec::new();
        for end in ends {
            if !all.iter().any(|known| known.is_same(&end)) {
                all.push(end);
            }
        }
        match all.len() {
            0 | 1 => all.pop(),
            _ => Some(End::Either(all)),
        }
    }

    /// `end` without what other packages do not have. An import of a macro looks like one of an item.
    fn there(&self, end: End<'g>) -> Option<End<'g>> {
        let End::Outside(mut paths) = end else {
            return Some(end);
        };
        paths.retain(|path| !self.names.elsewhere.is_absent(path));
        (!paths.is_empty()).then_some(End::Outside(paths))
    }

    /// The first scope that surely has the name. `maybe` gets what those before it can have.
    fn in_ribs(
        &self,
        ribs: &[Rib<'g>],
        asked: (&[String], Namespace),
        first: Option<Name>,
        open: &mut Vec<(BlockId, usize)>,
        maybe: &mut Vec<End<'g>>,
    ) -> Known<Option<End<'g>>> {
        let (path, namespace) = asked;
        let (word, rest) = path.split_first().expect("a path has a name");
        let namespace_here = match rest {
            [] => namespace,
            _ => Namespace::Type,
        };
        let is_first = |name: &Name| self.text(*name) == word;
        let mut is_behind = first.is_none();
        let mut local = first;
        for (at, rib) in ribs.iter().enumerate().rev() {
            let block = match rib {
                Rib::Wall => {
                    is_behind = true;
                    continue;
                }
                Rib::Module => return Ok(Some(End::Gap(BodyCause::InBody))),
                Rib::Macro(definition) => {
                    if let Some(hidden) = local.and_then(|name| self.code.hidden(name))
                        && hidden.definition == Some(*definition)
                    {
                        local = Some(hidden.inside);
                    }
                    continue;
                }
                Rib::Local(id) => {
                    let is_value = rest.is_empty() && namespace == Namespace::Value;
                    if !is_behind && is_value && local == Some(self.code[*id].name) {
                        return Ok(Some(End::Local(*id)));
                    }
                    continue;
                }
                Rib::Params(params) => {
                    if !is_behind && params.iter().any(is_first) {
                        return Ok(Some(after(End::CodeParam, rest)));
                    }
                    continue;
                }
                Rib::Header(item) => {
                    if !is_behind && word == "Self" {
                        return Ok(Some(after(End::Header(item), rest)));
                    }
                    continue;
                }
                Rib::Block(id) => *id,
            };
            if matches!(word.as_str(), "Self" | "self") {
                continue;
            }
            let own = &self.code[block];
            // Only for different builds can there be several.
            let mut named = Vec::new();
            for item in &own.items {
                if item.name.as_ref().is_some_and(is_first) {
                    if let ItemKind::ExternCrate { path } = &item.kind {
                        let colons = [String::new(), self.text(*path).to_string()];
                        let path = [&colons, rest].concat();
                        named.push(self.in_modules(&path, namespace)?);
                        continue;
                    }
                    if is_in(item, namespace_here) && matches!(item.kind, ItemKind::InGraph { .. })
                    {
                        named.extend(self.in_graph(block, (word, namespace_here), asked)?);
                    } else if is_in(item, namespace_here) {
                        let ribs = &ribs[..=at];
                        named.push(self.after_item(item, ribs, (rest, namespace), open)?);
                    }
                }
                if let ItemKind::Foreign(names) = &item.kind
                    && namespace_here == Namespace::Value
                    && names.iter().flatten().any(is_first)
                {
                    named.push(End::Foreign(word.clone()));
                }
            }
            let ribs = &ribs[..=at];
            let follow = |number: usize, open: &mut Vec<_>, asked: (&[String], Namespace)| {
                if open.contains(&(block, number)) || open.len() > MAX_IMPORTS {
                    return Ok(None);
                }
                open.push((block, number));
                let end = self.find(ribs, asked, None, open);
                open.pop();
                end.map(|end| Some(end).filter(|end| !end.is_nothing()))
            };
            for (number, import) in own.imports.iter().enumerate() {
                let name = match import.brings {
                    // As a function or macro it means what is further out.
                    Brings::OnlyType(_) if namespace_here != Namespace::Type => None,
                    brings => brings.name(),
                };
                if name.as_ref().is_some_and(is_first) {
                    let path = [&self.path_of(import)[..], rest].concat();
                    named.extend(follow(number, open, (&path, namespace))?);
                }
            }
            if named.len() > 1 {
                named = named
                    .into_iter()
                    .filter_map(|end| self.there(end))
                    .collect();
            }
            if let Some(end) = self.one_of(named) {
                return Ok(Some(end));
            }
            if own.made_names.iter().any(is_first) {
                maybe.push(End::Gap(BodyCause::MaybeMade));
            }
            if let Some(key) = self.key_of(block) {
                let names = &self.names.names.names;
                let cause = names.doubt_in_block(key, (word, namespace_here), self.site.user)?;
                maybe.extend(cause.map(|cause| End::Gap(BodyCause::Name(cause))));
            }
            // Names that are written out come before those of `*`.
            let mut sure = Vec::new();
            for (number, import) in own.imports.iter().enumerate() {
                if import.brings != Brings::All {
                    continue;
                }
                let of = self.path_of(import);
                let variants = match follow(number, open, (&of, Namespace::Type))? {
                    Some(End::Own(Importable::Item(PrimaryNodeId::Enum(id)))) => {
                        let names = &self.names.names.names;
                        let variants = self.variants_of(id, word, namespace);
                        if variants.is_empty()
                            && let Some(cause) = names.can_have_more(id)
                        {
                            maybe.push(End::Gap(BodyCause::Name(cause)));
                        }
                        Some(variants)
                    }
                    Some(End::Code(item)) if matches!(item.kind, ItemKind::Enum(_)) => {
                        let member = End::Member(End::Code(item).into(), word.clone());
                        let has_it = self.has_variant(item, word, namespace);
                        Some(has_it.then_some(member).into_iter().collect())
                    }
                    _ => None,
                };
                if let Some(variants) = variants {
                    if rest.is_empty() {
                        sure.extend(variants);
                    }
                    continue;
                }
                let path = [&of[..], path].concat();
                match follow(number, open, (&path, namespace))? {
                    None => {}
                    Some(end) if end.is_sure() => sure.push(end),
                    Some(end) => maybe.extend(self.there(end)),
                }
            }
            if let Some(end) = self.one_of(sure) {
                return Ok(Some(end));
            }
        }
        Ok(None)
    }

    fn key_of(&self, block: BlockId) -> Option<BlockKey> {
        let owner = self.code.owner;
        let number = self.code[block].number;
        number.map(|number| BlockKey { owner, number })
    }

    /// Where a path ends whose first name is that of an item with a node in `block`.
    fn in_graph(
        &self,
        block: BlockId,
        first: (&str, Namespace),
        (path, namespace): (&[String], Namespace),
    ) -> Known<Vec<End<'g>>> {
        let key = self.key_of(block).expect("it has an item with a node");
        let names = &self.names.names.names;
        let items = names.items_in_block(key, first, self.site.user)?;
        if items.is_empty() {
            // No build has it, or an attribute macro has taken it.
            return Ok(vec![End::Gap(BodyCause::InBody)]);
        }
        let ends = items.into_iter().map(|id| match (&path[1..], id) {
            ([variant, rest @ ..], Importable::Item(PrimaryNodeId::Enum(id))) => {
                let namespace = match rest {
                    [] => namespace,
                    _ => Namespace::Type,
                };
                match self.one_of(self.variants_of(id, variant, namespace)) {
                    Some(end) => after(end, rest),
                    None => after(End::Own(PrimaryNodeId::from(id).into()), &path[1..]),
                }
            }
            (rest, id) => after(End::Own(id), rest),
        });
        Ok(ends.collect())
    }

    fn after_item(
        &self,
        item: &'g Item,
        ribs: &[Rib<'g>],
        (rest, namespace): (&[String], Namespace),
        open: &mut Vec<(BlockId, usize)>,
    ) -> Known<End<'g>> {
        match &item.kind {
            ItemKind::Module(block) if !rest.is_empty() => {
                let ribs = [ribs, &[Rib::Module, Rib::Block(*block)]].concat();
                self.find(&ribs, (rest, namespace), None, open)
            }
            _ => Ok(after(End::Code(item), rest)),
        }
    }

    fn path_of(&self, import: &Import) -> Vec<String> {
        let names = import.path.iter().map(|name| self.text(*name).to_string());
        let mut path: Vec<_> = names.collect();
        let is_keyword =
            matches!(&path[..], [first, ..] if matches!(&first[..], "crate" | "self" | "super"));
        // In edition 2015 it starts at the root of the package.
        let front = match import.front {
            Front::Nothing if self.names.names.tree.paths_from_root() && !is_keyword => {
                Front::Colons
            }
            front => front,
        };
        path.splice(0..0, front.words());
        path
    }

    /// The place in which `modules` ends, if that is certain. An empty path is the place of the code.
    fn module_named(&self, modules: &[String]) -> Known<Option<Place<'r>>> {
        let names = self.names.names;
        let user = self.site.user;
        let start = match names.start_of_path(modules, user, None)? {
            Some(start) => Some(start),
            None => self.library_at_start(modules)?.map(|root| (1, root)),
        };
        let Some((start, mut place)) = start else {
            return Ok(None);
        };
        for name in &modules[start..] {
            match names.resolve_module(place, name, user, None)? {
                Inner::One(inner) => place = inner,
                Inner::None | Inner::Several => return Ok(None),
            }
        }
        Ok(Some(place))
    }

    /// The root of the crate of this package with which `path` starts, if no glob import of another package brings that name.
    fn library_at_start(&self, path: &[String]) -> Known<Option<Place<'r>>> {
        let names = &self.names.names.names;
        let user = self.site.user;
        let Some(name) = path.first() else {
            return Ok(None);
        };
        let Some(root) = names.crate_root(name) else {
            return Ok(None);
        };
        let globs = names.brought_from_outside(user, user)?;
        let is_absent = |mut path: OutsidePath| {
            path.push(name.clone());
            self.names.elsewhere.is_absent(&path)
        };
        let is_sure = globs.is_some_and(|globs| globs.into_iter().all(is_absent));
        Ok(is_sure.then_some(root))
    }

    /// What `path` means outside the scopes of the code.
    fn in_modules(&self, path: &[String], namespace: Namespace) -> Known<End<'g>> {
        let (name, of) = path.split_last().expect("a path has a name");
        let user = self.site.user;
        if path[0] == "Self" {
            return Ok(after(End::OwnSelf, &path[1..]));
        }
        if let Some(param) = self.param_named(&path[0], of.is_empty(), namespace) {
            return Ok(after(End::Param(param), &path[1..]));
        }
        let can_be_built_in = !of.is_empty() || namespace == Namespace::Type;
        if can_be_built_in
            && BUILTIN_TYPES.contains(&&path[0][..])
            && user
                .lookup(&path[0], Namespace::Type, user, None)?
                .is_empty()
        {
            // What `use other::*` brings in comes before the built-in type.
            let names = &self.names.names.names;
            let paths = names.all_outside(user, path, &[namespace])?;
            return Ok(self.before_built_in(paths, path));
        }
        if let Some(place) = self.module_named(of)? {
            let found = place.lookup(name, namespace, user, None)?;
            let items = found.iter().flat_map(|binding| &binding.items);
            let mut ends: Vec<_> = items.map(|(_, id)| End::Own(*id)).collect();
            if ends.is_empty() {
                // Something nearer than what the name would mean without it
                if let Some(cause) = found.iter().find_map(Binding::doubt) {
                    return Ok(End::Gap(BodyCause::Name(cause)));
                }
                let cause = match self.explain(path, namespace)? {
                    // A glob import brought in the module.
                    Cause::MaybeFromGlob { .. } if !of.is_empty() => place.not_named(name)?,
                    // A macro or a glob import can still give it what is asked for.
                    Cause::OtherKind(id) => match place.not_named(name)? {
                        Cause::NotFound { .. } => Cause::OtherKind(id),
                        Cause::MaybeFromGlob { module }
                            if self.names.names.names.knows_globs(module) =>
                        {
                            Cause::OtherKind(id)
                        }
                        cause => cause,
                    },
                    cause => cause,
                };
                // The import leads somewhere, or the code would not compile.
                let import = found.iter().find_map(|binding| binding.id.item());
                let cause = match import {
                    Some(PrimaryNodeId::Import(id)) if is_nothing(&cause) => {
                        Cause::ThroughImport(id)
                    }
                    _ => cause,
                };
                return self.outside(path, namespace, cause);
            }
            let names = &self.names.names.names;
            if names.has_more(&found) {
                let paths = names.all_outside(user, path, &[namespace])?;
                let end = match found.iter().find_map(Binding::doubt) {
                    Some(cause) => End::Gap(BodyCause::Name(cause)),
                    None if paths.is_empty() => {
                        let module = place.module;
                        End::Gap(BodyCause::Name(Cause::Several { module }))
                    }
                    None => End::Outside(paths),
                };
                ends.extend(self.there(end));
            }
            return Ok(self.one_of(ends).expect("it has an item"));
        }
        // `::name` is another package, and so is the name after `$crate`.
        if let (Front::Colons | Front::Crate, []) = Front::of(of) {
            return self.outside(path, namespace, self.explain(path, namespace)?);
        }
        Ok(match self.in_modules(of, Namespace::Type)? {
            End::Outside(_) => self.outside(path, namespace, self.explain(of, Namespace::Type)?)?,
            End::Gap(BodyCause::Name(cause)) => self.outside(path, namespace, cause)?,
            End::Own(Importable::Item(PrimaryNodeId::Enum(id)))
                if let Some(end) = self.one_of(self.variants_of(id, name, namespace)) =>
            {
                end
            }
            end => End::Member(end.into(), name.clone()),
        })
    }

    /// The generic parameter of the owner, or of the impl or trait around it.
    fn param_named(&self, name: &str, is_all: bool, namespace: Namespace) -> Option<impls::Arg> {
        let context = self.site.context?;
        let names = self.names.names;
        let key = impls::ParamKey::Own;
        if !is_all || namespace == Namespace::Type {
            if let Some(id) = names.param_named(context, name) {
                return Some(impls::Arg::Type(Ty::Param(key(id.into()))));
            }
        }
        // A word that can be a type and a constant is asked for as each of them.
        if !is_all || namespace != Namespace::Value {
            return None;
        }
        let id = names.const_param(context, &[name.to_string()])?;
        Some(impls::Arg::Const(impls::Const::Param(key(id))))
    }

    fn explain(&self, path: &[String], namespace: Namespace) -> Known<Cause> {
        let names = &self.names.names.names;
        let cause = names.explain(self.site.user, (path, &[namespace]), None, |_| false)?;
        let is_nowhere = matches!(
            cause,
            Cause::NotFound { .. } | Cause::MaybeFromMacro { .. } | Cause::MaybeFromGlob { .. }
        );
        Ok(match path {
            [name] if is_nowhere && PRELUDE_VALUES.contains(&&name[..]) => {
                Cause::OtherCrate("std".to_string())
            }
            // What a glob import brings in comes before the built-in type.
            [name, ..] if matches!(cause, Cause::Builtin) => match self.module_named(&[])? {
                Some(place) => place.not_named(name)?,
                None => cause,
            },
            _ => cause,
        })
    }

    /// Where `path`, which has no link in the package because of `cause`, leads in others.
    fn outside(&self, path: &[String], namespace: Namespace, cause: Cause) -> Known<End<'g>> {
        let may_be_outside = matches!(
            cause,
            Cause::OtherCrate(_) | Cause::ThroughImport(_) | Cause::MaybeFromGlob { .. }
        );
        if may_be_outside {
            let names = &self.names.names.names;
            let paths = names.all_outside(self.site.user, path, &[namespace])?;
            if paths.len() > 1
                && let Some(end) = self.there(End::Outside(paths.clone()))
            {
                return Ok(end);
            }
            if !paths.is_empty() {
                return Ok(End::Outside(paths));
            }
            if let Cause::MaybeFromGlob { module } = cause
                && names.knows_globs(module)
            {
                return Ok(End::Gap(BodyCause::Name(Cause::NotFound { module })));
            }
        }

        Ok(End::Gap(BodyCause::Name(cause)))
    }

    // ---- Traits and bounds ----

    fn around(&self) -> Known<Rc<CodeSite<'a>>> {
        if let Some(known) = self.around.get() {
            return Ok(known.clone());
        }
        let site = Rc::new(self.names.impls.site(self.site.owner)?);
        Ok(self.around.get_or_init(|| site).clone())
    }

    pub(super) fn site(&self) -> Known<Rc<CodeSite<'a>>> {
        self.site_at(&self.ribs)
    }

    /// The owner as code whose value is `body`.
    pub(super) fn owner(&self, body: ExprId) -> Known<CodeStart<'a>> {
        let site = self.around()?;
        let impls = self.names.impls;
        let mut params = Vec::new();
        let output = match (self.site.owner, self.code.owner) {
            (CodeOwner::AssocConst(id), _) => impls.assoc_const_type(&site, id)?,
            (_, BodyOwnerId::Const(id)) => impls.plain_type(self.names.values.types[&id.into()])?,
            (_, BodyOwnerId::Static(id)) => {
                impls.plain_type(self.names.values.types[&id.into()])?
            }
            (owner, _) => {
                let known = impls.code_types(&site, owner)?;
                let own = self.code.params.iter().map(|param| param.pat);
                match known {
                    Some(Called { inputs, output }) if inputs.len() == own.len() => {
                        params.extend(own.zip(inputs));
                        output
                    }
                    _ => {
                        params.extend(own.map(|pat| (pat, UNREAD)));
                        UNREAD
                    }
                }
            }
        };
        Ok(CodeStart {
            site,
            params,
            body,
            output,
        })
    }

    /// With the traits that the blocks up to the end of `ribs` import, and that of the innermost impl around.
    fn site_at(&self, ribs: &[Rib<'g>]) -> Known<Rc<CodeSite<'a>>> {
        let inner_site = |rib: &Rib<'g>| match rib {
            Rib::Block(id) => {
                let block = &self.code[*id];
                let has_more = !block.imports.is_empty() || block.number.is_some();
                has_more.then_some(InnerSite::Block(*id))
            }
            Rib::Header(item) => match &item.kind {
                ItemKind::Impl { of_trait, .. } => Some(InnerSite::Impl(*item, *of_trait)),
                _ => None,
            },
            _ => None,
        };
        let mut all = ribs.iter().enumerate().rev();
        let Some((at, inner)) = all.find_map(|(at, rib)| Some((at, inner_site(rib)?))) else {
            return self.around();
        };
        let known = match inner {
            InnerSite::Block(id) => self.inside.borrow().get(&id).cloned(),
            InnerSite::Impl(item, _) => self
                .headers
                .borrow()
                .get(&std::ptr::from_ref(item))
                .cloned(),
        };
        if let Some(known) = known {
            return Ok(known);
        }
        let around = self.site_at(&ribs[..at])?;
        let impls = self.names.impls;
        Ok(match inner {
            InnerSite::Block(id) => {
                let Brought {
                    own,
                    outside,
                    globs,
                    in_one,
                } = self.brought_by_block(id, &ribs[..=at])?;
                let site = impls.site_with(&around, &own, &outside, &globs, &in_one);
                let site = Rc::new(site);
                self.inside.borrow_mut().insert(id, site.clone());
                site
            }
            InnerSite::Impl(item, of_trait) => {
                let mut found = Brought::default();
                if let Some(of_trait) = of_trait {
                    let of_trait = &self.code[of_trait];
                    let path = self.names_of(of_trait);
                    let (asked, first) = ((&path[..], Namespace::Type), of_trait.names.first());
                    let end = self.find(&ribs[..at], asked, first.copied(), &mut Vec::new())?;
                    self.add_brought(end, (&path, None), &mut found)?;
                }
                let site = impls.site_in_impl(&around, &found.own, &found.outside);
                let site = Rc::new(site);
                let mut headers = self.headers.borrow_mut();
                headers.insert(std::ptr::from_ref(item), site.clone());
                site
            }
        })
    }

    /// The traits that the items and `use` lines of `block`, the last of `ribs`, bring into scope.
    fn brought_by_block(&self, block: BlockId, ribs: &[Rib<'g>]) -> Known<Brought> {
        let mut found = Brought::default();
        if let Some(key) = self.key_of(block) {
            let traits = self.names.names.names.traits_of_block(key);
            found.own.extend(traits);
        }
        let imports = &self.code[block].imports;
        let mut in_front = None;
        for (number, import) in imports.iter().enumerate() {
            let path = self.path_of(import);
            let is_glob = import.brings == Brings::All;
            if is_glob && in_front.is_none() {
                in_front = Some(self.in_front(block, ribs)?);
            }
            let glob = in_front.as_ref().filter(|_| is_glob);
            if glob.is_some_and(|glob| glob.has_unread) {
                // Each trait that it brings can be hidden.
                found.globs.push(OutsideGlob::all(Vec::new()));
                continue;
            }
            if let Some(in_front) = glob
                && let Start::Owner(path) = start_in(ribs, &path)
                && let Some(place) = self.module_named(&path)?
            {
                self.add_module(place, (&path, in_front), &mut found)?;
                continue;
            }
            let end = self.end_of_import(ribs, (block, number), &path)?;
            self.add_brought(end, (&path, glob), &mut found)?;
        }
        Ok(found)
    }

    /// What the import leads to among the types.
    fn end_of_import(
        &self,
        ribs: &[Rib<'g>],
        import: (BlockId, usize),
        path: &[String],
    ) -> Known<End<'g>> {
        self.find(ribs, (path, Namespace::Type), None, &mut vec![import])
    }

    /// The names that `block`, the last of `ribs`, has itself among the types.
    fn in_front(&self, block: BlockId, ribs: &[Rib<'g>]) -> Known<InFront> {
        let mut found = match self.key_of(block) {
            Some(key) => {
                let names = &self.names.names.names;
                names.names_of_block(key, self.site.user)?
            }
            None => InFront::default(),
        };
        let own = &self.code[block];
        for item in &own.items {
            let Some(name) = item.name else {
                found.has_unread |= matches!(item.kind, ItemKind::Unread);
                continue;
            };
            let name = self.text(name).to_string();
            let hidden = match &item.kind {
                // If the node is not among the names, no build has it, or an attribute macro has taken it.
                ItemKind::InGraph { is_type: true, .. } => {
                    match found.names.iter().any(|(own, _)| *own == name) {
                        true => continue,
                        false => Hidden::Unsure,
                    }
                }
                ItemKind::Struct { .. }
                | ItemKind::Enum(_)
                | ItemKind::Union(_)
                | ItemKind::Type { .. }
                | ItemKind::Trait { .. }
                | ItemKind::ExternCrate { .. }
                | ItemKind::Module(_) => Hidden::In(Namespace::Type),
                ItemKind::Unread => Hidden::Unsure,
                ItemKind::Function(_)
                | ItemKind::Value { .. }
                | ItemKind::Impl { .. }
                | ItemKind::Foreign(_)
                | ItemKind::InGraph { is_type: false, .. } => continue,
            };
            found.names.push((name, hidden));
        }
        for (number, import) in own.imports.iter().enumerate() {
            let Some(name) = import.brings.name() else {
                continue;
            };
            let end = self.end_of_import(ribs, (block, number), &self.path_of(import))?;
            let hidden = match self.is_type(&end) {
                Some(true) => Hidden::In(Namespace::Type),
                Some(false) => continue,
                None => Hidden::Unsure,
            };
            found.names.push((self.text(name).to_string(), hidden));
        }
        let made = own.made_names.iter();
        let made = made.map(|name| (self.text(*name).to_string(), Hidden::Unsure));
        found.names.extend(made);
        Ok(found)
    }

    /// Whether a `use` that leads to `end`, which was looked up among the types, brings something there. `None` if nobody knows.
    fn is_type(&self, end: &End<'g>) -> Option<bool> {
        match end {
            End::Either(all) => {
                let mut all = all.iter().map(|end| self.is_type(end));
                let first = all.next()?;
                all.all(|other| other == first).then_some(first).flatten()
            }
            End::Outside(paths) => {
                if self.names.elsewhere.item(paths, Namespace::Type).is_some() {
                    return Some(true);
                }
                let mut all = paths
                    .iter()
                    .map(|path| self.names.impls.is_type_outside(path));
                let first = all.next()?;
                all.all(|other| other == first).then_some(first).flatten()
            }
            End::Gap(_) => end.is_nothing().then_some(false),
            End::Member(..) => None,
            End::Own(_)
            | End::OwnSelf
            | End::Param(_)
            | End::Builtin(_)
            | End::Code(_)
            | End::CodeParam
            | End::Header(_) => Some(true),
            End::Local(_) | End::Foreign(_) => Some(false),
        }
    }

    /// The traits of a module of the package, for a `use path::*`.
    fn add_module(
        &self,
        place: Place<'r>,
        (path, in_front): (&[String], &InFront),
        found: &mut Brought,
    ) -> Known<()> {
        let names = &self.names.names.names;
        let here = names.traits_through(place, self.site.user, in_front)?;
        found.own.extend(here.own);
        let outside = here.outside.into_iter().map(|(_, path)| path);
        found.outside.extend(outside);
        let globs = here.globs.into_iter().map(|(_, glob)| glob);
        found.globs.extend(globs);
        // What is perhaps among its names can be any trait.
        let perhaps = here.perhaps.map(|_| OutsideGlob::all(path.to_vec()));
        found.globs.extend(perhaps);
        found.in_one.extend(here.in_one.map(|some| *some));
        Ok(())
    }

    /// The traits that come with a `use` of `path`, which leads to `end`. With `path::*`, `glob` has the names in front of it.
    fn add_brought(
        &self,
        end: End<'g>,
        (path, glob): (&[String], Option<&InFront>),
        found: &mut Brought,
    ) -> Known<()> {
        let mut ends = vec![end];
        while let Some(end) = ends.pop() {
            match end {
                End::Either(all) => ends.extend(all),
                End::Own(Importable::Item(PrimaryNodeId::Trait(id))) => found.own.push(id),
                End::Outside(paths) => {
                    let elsewhere = self.names.elsewhere;
                    let meant = paths.iter().map(|path| (Some(()), path));
                    let meant = self.names.impls.can_be_meant(meant);
                    let paths: Vec<_> = meant.into_iter().cloned().collect();
                    let globs = glob.map(|in_front| {
                        let without = &in_front.names;
                        let globs = paths.iter().map(|path| OutsideGlob {
                            path: path.clone(),
                            without: without.clone(),
                        });
                        globs.collect::<Vec<_>>()
                    });
                    match (elsewhere.item(&paths, Namespace::Type), globs) {
                        (Some(Importable::Item(PrimaryNodeId::Trait(id))), _) => found.own.push(id),
                        (Some(Importable::Item(PrimaryNodeId::Module(id))), Some(globs)) => {
                            let mut more = elsewhere.traits_in(id);
                            for glob in &globs {
                                more.leave_out(glob);
                            }
                            found.own.extend(more.own.into_iter().map(|(_, id)| id));
                            let outside = more.outside.into_iter().map(|(_, path)| path);
                            found.outside.extend(outside);
                            found.globs.extend(more.globs);
                        }
                        // It brings in no trait.
                        (Some(_), _) => {}
                        (None, Some(globs)) => found.globs.extend(globs),
                        (None, None) => found.outside.extend(paths),
                    }
                }
                End::Own(Importable::Item(PrimaryNodeId::Module(id))) => {
                    if let Some(in_front) = glob {
                        let place = self.names.names.names.at(id).definition();
                        self.add_module(place, (path, in_front), found)?;
                    }
                }
                // It can be any trait.
                end @ End::Gap(_) if !end.is_nothing() => match glob {
                    Some(_) => found.globs.push(OutsideGlob::all(path.to_vec())),
                    None => found.outside.push(path.to_vec()),
                },
                _ => {}
            }
        }
        Ok(())
    }

    // ---- Types ----

    /// The type that `end` is. Open if it is none, or in the code.
    fn type_at_end(&self, end: &End<'g>, args: Option<&'g Args>, missing: Missing) -> Known<Ty> {
        let open = UNREAD;
        Ok(match end {
            End::Own(Importable::Item(id)) => match type_def(*id) {
                Some(id) => self.names.impls.item_type(id, &self.args(args)?, missing)?,
                None => open,
            },
            End::OwnSelf => {
                let around = self.around()?;
                self.names.impls.self_type(&around).cloned().unwrap_or(open)
            }
            End::Param(impls::Arg::Type(ty)) => ty.clone(),
            End::Builtin(name) => {
                let mut names = BUILTIN_TYPES.into_iter();
                names.find(|own| own == name).map_or(open, Ty::Builtin)
            }
            End::Outside(paths) => self.type_outside(paths, args, missing)?,
            End::Header(item) => match &item.kind {
                ItemKind::Impl { of, .. } => self.type_of(*of)?,
                _ => open,
            },
            // `T::Out`
            End::Member(of, name) => match self.type_at_end(of, None, missing)? {
                Ty::Open(_) => open,
                subject => self.assoc_type(subject, None, name)?,
            },
            End::Local(_)
            | End::Own(Importable::Variant(_))
            | End::Param(impls::Arg::Const(_) | impls::Arg::Open(_))
            | End::Code(_)
            | End::Foreign(_)
            | End::CodeParam
            | End::Either(_)
            | End::Gap(_) => open,
        })
    }

    /// The type of another package at `paths`, which are all that it can mean.
    fn type_outside(
        &self,
        paths: &[OutsidePath],
        args: Option<&'g Args>,
        missing: Missing,
    ) -> Known<Ty> {
        let args = self.args(args)?;
        let impls = self.names.impls;
        if let Some(Importable::Item(id)) = self.names.elsewhere.item(paths, Namespace::Type)
            && let Some(id) = type_def(id)
        {
            return impls.item_type(id, &args, missing);
        }
        Ok(match paths {
            [path] => impls.outside_type(path, &args, missing),
            _ => UNREAD,
        })
    }

    fn assoc_type(&self, subject: Ty, of_trait: Option<TraitRef>, name: &str) -> Known<Ty> {
        let around = self.around()?;
        self.names
            .impls
            .assoc_type(&around, subject, of_trait, name)
    }

    /// `<Lamp as Shape>::Out`, or a longer path up to the last but `left` of its names.
    fn type_in(&self, path: &'g Path, left: usize) -> Known<Ty> {
        let (of, of_trait, at) = match path.start {
            PathStart::Type(of) => (of, None, 0),
            PathStart::Trait { of, names, .. } => (of, Some(names as usize), names as usize),
            PathStart::Names(_) => return Ok(UNREAD),
        };
        let mut ty = self.type_of(of)?;
        let mut of_trait = match of_trait {
            Some(count) => match self.trait_at(path, count, &ty)? {
                None => return Ok(UNREAD),
                known => known,
            },
            None => None,
        };
        for name in &path.names[at..path.names.len() - left] {
            if let Ty::Open(_) = ty {
                return Ok(UNREAD);
            }
            ty = self.assoc_type(ty, of_trait.take(), self.text(*name))?;
        }
        Ok(ty)
    }

    /// What is written, with its names looked up.
    pub(super) fn type_of(&self, id: TypeRefId) -> Known<Ty> {
        let open = UNREAD;
        let boxed = |id| self.type_of(id).map(Box::new);
        Ok(match &self.code[id] {
            TypeRef::Path(path) => {
                let path = &self.code[*path];
                match path.start {
                    PathStart::Names(_) => {
                        let end = self.end_of(path, Namespace::Type)?;
                        let args = self.args_of(path);
                        self.type_at_end(&end, args.own, Missing::Default)?
                    }
                    PathStart::Type(_) | PathStart::Trait { .. } => self.type_in(path, 0)?,
                }
            }
            TypeRef::Ref { is_mut, of, .. } => Ty::Reference(*is_mut, boxed(*of)?),
            TypeRef::Pointer { is_mut, of } => Ty::Pointer(*is_mut, boxed(*of)?),
            TypeRef::Slice(of) => Ty::Slice(boxed(*of)?),
            TypeRef::Array { of, len } => Ty::Array(boxed(*of)?, self.length(*len)?),
            TypeRef::Tuple(parts) => {
                let parts = parts.iter().map(|part| self.type_of(*part));
                Ty::Tuple(parts.collect::<Known<_>>()?)
            }
            TypeRef::Never => Ty::Never,
            TypeRef::Dyn(traits) => {
                let object = Ty::Param(impls::ParamKey::Object);
                let mut goals = Vec::new();
                for path in traits {
                    match self.bound(&self.code[*path], &object)? {
                        Some(own) => goals.extend(own),
                        None => return Ok(open),
                    }
                }
                Ty::Object(goals)
            }
            TypeRef::Infer => Ty::Open(None),
            TypeRef::Function {
                params,
                output,
                kind,
            } => {
                let params = params.iter().map(|id| self.type_of(*id));
                let params = params.collect::<Known<_>>()?;
                let output = self.output(*output)?;
                let abi = kind.abi.map(|abi| self.text(abi));
                let impls = self.names.impls;
                impls.function_type(params, output, abi, kind)
            }
            TypeRef::Macro(call) => match self.code[*call].made {
                Expanded::Type(made) => self.type_of(made)?,
                _ => open,
            },
            TypeRef::Impl(_) | TypeRef::Unread => open,
        })
    }

    fn output(&self, output: Option<TypeRefId>) -> Known<Ty> {
        output.map_or(Ok(Ty::unit()), |id| self.type_of(id))
    }

    /// What `dyn Fn(u8) -> u16` or `dyn Iterator<Item = u8>` says about `subject`. `None` if some of it is not read.
    fn bound(&self, path: &'g Path, subject: &Ty) -> Known<Option<Vec<impls::Goal>>> {
        let Some(mut of_trait) = self.trait_at(path, path.names.len(), subject)? else {
            return Ok(None);
        };
        let impls = self.names.impls;
        let mut types = Vec::new();
        match self.args_of(path).own {
            None => {}
            Some(Args::Angles(args)) => {
                for arg in args {
                    match arg {
                        code::Arg::Type(_) | code::Arg::Const(_) => {}
                        code::Arg::IsType(name, ty) => {
                            types.push((self.text(*name), self.type_of(*ty)?));
                        }
                        code::Arg::IsConst(..) | code::Arg::Has(..) | code::Arg::Unread => {
                            return Ok(None);
                        }
                    }
                }
            }
            Some(Args::Function {
                output, has_names, ..
            }) => {
                let output = self.output(*output)?;
                of_trait = impls.for_all(of_trait, &output, *has_names);
                types.push(("Output", output));
            }
        }
        let site = self.around()?;
        let mut goals = Vec::new();
        for (name, ty) in types {
            match impls.assoc_is(&site, (subject, &of_trait), name, ty)? {
                Some(goal) => goals.push(goal),
                None => return Ok(None),
            }
        }
        goals.insert(0, impls::Goal::Has(subject.clone(), of_trait));
        Ok(Some(goals))
    }

    /// The type of `N`, a `const N: usize` of the owner or of what is around it.
    pub(super) fn param_type(&self, path: PathId) -> Known<Option<Ty>> {
        let path = &self.code[path];
        let (Some(context), [name]) = (self.site.context, &path.names[..]) else {
            return Ok(None);
        };
        let End::Param(impls::Arg::Const(_)) = self.end_of(path, Namespace::Value)? else {
            return Ok(None);
        };
        let ty = self.names.names.const_param_type(context, self.text(*name));
        ty.map(|ty| self.names.impls.plain_type(ty)).transpose()
    }

    /// The trait and the type of an impl in the code.
    pub(super) fn header(
        &self,
        of_trait: Option<PathId>,
        of: TypeRefId,
    ) -> Known<(Option<HeaderTrait>, Ty)> {
        let ty = self.type_of(of)?;
        let Some(path) = of_trait.map(|id| &self.code[id]) else {
            return Ok((None, ty));
        };
        let of_trait = match self.trait_at(path, path.names.len(), &ty)? {
            Some(of_trait) => HeaderTrait::Known(of_trait),
            None => match self.end_of(path, Namespace::Type)? {
                End::Code(_) => HeaderTrait::InCode,
                _ => HeaderTrait::Open,
            },
        };
        Ok((Some(of_trait), ty))
    }

    /// The trait that the first `count` names of `path` are.
    fn trait_at(&self, path: &'g Path, count: usize, subject: &Ty) -> Known<Option<TraitRef>> {
        let names = self.names_of(path);
        let more = path.names.len() - count;
        let names = &names[..names.len() - more];
        let args = path.args.iter().flatten();
        let mut args = args.filter(|(at, _)| *at as usize + 1 == count);
        let args = self.args(args.next().map(|(_, args)| args))?;
        let asked = (names, Namespace::Type);
        let impls = self.names.impls;
        let first = path.names.first().copied();
        Ok(
            match self.find(&self.ribs, asked, first, &mut Vec::new())? {
                End::Own(Importable::Item(PrimaryNodeId::Trait(id))) => {
                    Some(impls.own_trait(id, &args, subject)?)
                }
                End::Outside(paths) => {
                    match (
                        self.names.elsewhere.item(&paths, Namespace::Type),
                        &paths[..],
                    ) {
                        (Some(Importable::Item(PrimaryNodeId::Trait(id))), _) => {
                            Some(impls.own_trait(id, &args, subject)?)
                        }
                        (None, [path]) => Some(impls.outside_trait(path, &args, subject)),
                        _ => None,
                    }
                }
                _ => None,
            },
        )
    }

    fn args(&self, args: Option<&'g Args>) -> Known<Vec<WrittenArg>> {
        let args = match args {
            None => return Ok(Vec::new()),
            Some(Args::Angles(args)) => args,
            Some(Args::Function { params, .. }) => {
                let params = params.iter().map(|id| self.type_of(*id));
                let params = Ty::Tuple(params.collect::<Known<_>>()?);
                return Ok(vec![WrittenArg::of_type(params, OpenId::Unread)]);
            }
        };
        self.arguments(args)
    }

    pub(super) fn arguments(&self, args: &'g [code::Arg]) -> Known<Vec<WrittenArg>> {
        let mut found = Vec::new();
        for arg in args {
            found.push(match arg {
                code::Arg::Type(id) => self.type_or_constant(*id)?,
                code::Arg::Const(id) => self.constant(*id)?,
                code::Arg::Unread => WrittenArg::of_type(UNREAD, OpenId::Unread),
                code::Arg::IsType(..) | code::Arg::IsConst(..) | code::Arg::Has(..) => continue,
            });
        }
        Ok(found)
    }

    /// `N` in `Lamp<N>` reads like a type, and only the parameter of `Lamp` says what it is. A path of two words is a type.
    fn type_or_constant(&self, id: TypeRefId) -> Known<WrittenArg> {
        let ty = self.type_of(id)?;
        let place = OpenId::InCode(CodePlace::Type(id));
        Ok(match &self.code[id] {
            TypeRef::Infer => WrittenArg::hole(ty, place),
            TypeRef::Path(path) if self.code[*path].names.len() == 1 => {
                match self.constant_of(&self.code[*path], place)? {
                    Some(value) => WrittenArg::path(ty, value, place),
                    None => WrittenArg::of_type(ty, place),
                }
            }
            _ => WrittenArg::of_type(ty, place),
        })
    }

    /// What can only be a constant.
    fn constant(&self, id: ExprId) -> Known<WrittenArg> {
        let place = OpenId::InCode(CodePlace::Value(id));
        let (text, path) = self.constant_text(id);
        WrittenArg::of_text(text, place, |_| {
            let found = path.map(|path| self.constant_of(path, place)).transpose()?;
            Ok(found.flatten().unwrap_or(impls::Const::Open(Some(place))))
        })
    }

    /// The length of an array.
    pub(super) fn length(&self, id: ExprId) -> Known<impls::Const> {
        Ok(self.constant(id)?.as_length())
    }

    /// As [`ConstText::of`], and the path if it is one.
    fn constant_text(&self, id: ExprId) -> (ConstText, Option<&'g Path>) {
        let code = self.code;
        let literal = |id: ExprId| match &code[id] {
            Expr::Literal(Literal::Int { digits, .. }) => {
                Some(Value::int(false, self.text(*digits).parse().ok()?))
            }
            Expr::Literal(Literal::Byte(value)) => Some(Value::int(false, (*value).into())),
            Expr::Literal(Literal::Bool(value)) => Some(Value::Bool(*value)),
            Expr::Literal(Literal::Char(value)) => Some(Value::Char(*value)),
            _ => None,
        };
        let found = match &code[id] {
            Expr::Underscore => return (ConstText::Hole, None),
            Expr::Block(BlockKind::Plain, block) => {
                let Block {
                    items,
                    imports,
                    statements,
                    made_names,
                    number: _,
                } = &code[*block];
                let is_bare = items.is_empty() && imports.is_empty() && made_names.is_empty();
                return match &statements[..] {
                    &[Statement::Expr { code, end }] if is_bare && end == StatementEnd::Value => {
                        match self.constant_text(code) {
                            (ConstText::Hole, _) => (ConstText::Other, None),
                            found => found,
                        }
                    }
                    _ => (ConstText::Other, None),
                };
            }
            Expr::Path(path) => {
                let path = &code[*path];
                let names = path.names.iter().map(|name| self.text(*name).to_string());
                return (ConstText::Path(names.collect()), Some(path));
            }
            Expr::Operator(id) => match &code[*id] {
                Operator {
                    kind: OperatorKind::Neg,
                    of,
                    other: _,
                } => literal(*of).and_then(Value::negative),
                _ => None,
            },
            _ => literal(id),
        };
        (found.map_or(ConstText::Other, ConstText::Literal), None)
    }

    /// The constant that the path is, open if ploke does not know which one. `None` if it has arguments, so that no constant
    /// is meant.
    fn constant_of(&self, path: &'g Path, place: OpenId) -> Known<Option<impls::Const>> {
        let open = impls::Const::Open(Some(place));
        if path.args.is_some() {
            return Ok(None);
        }
        let PathStart::Names(Front::Nothing) = path.start else {
            return Ok(Some(open));
        };
        Ok(Some(match self.end_of(path, Namespace::Value)? {
            End::Param(impls::Arg::Const(own)) => own,
            End::Own(Importable::Item(PrimaryNodeId::Const(id))) if self.knows_own_consts() => {
                impls::Const::Item(id)
            }
            _ => open,
        }))
    }

    /// As [`TypeRelationResolver::knows_own_consts`], also for the imports in the code.
    fn knows_own_consts(&self) -> bool {
        let mut imports = self
            .code
            .blocks
            .iter()
            .flat_map(|(_, block)| &block.imports);
        self.names.names.knows_own_consts()
            && imports.all(|import| import.edition != Some(ploke_mbe::Edition::E2015))
    }

    // ---- What a use leads to ----

    fn args_of(&self, path: &'g Path) -> PathArgs<'g> {
        let at = |back: usize| {
            let at = path.names.len().checked_sub(back)?;
            let mut args = path.args.iter().flatten();
            let found = args.find(|(own, _)| *own as usize == at);
            found.map(|(_, args)| args)
        };
        PathArgs {
            own: at(1),
            of: at(2),
        }
    }

    fn end_of(&self, path: &'g Path, namespace: Namespace) -> Known<End<'g>> {
        let names = self.names_of(path);
        let first = path.names.first().copied();
        let end = self.find(&self.ribs, (&names, namespace), first, &mut Vec::new())?;
        let can_be_built_in = names.len() > 1 || namespace == Namespace::Type;
        Ok(
            match BUILTIN_TYPES.contains(&&names[0][..]) && can_be_built_in {
                true => self.or_built_in(end, &names),
                false => end,
            },
        )
    }

    /// `names` starts with the name of a built-in type, and `paths` are what globs make of it. rustc asks the globs before
    /// it asks for built-in types (`visit_scopes` in `rustc_resolve/src/ident.rs`), so another package that has no such name
    /// has no part in it.
    fn before_built_in(&self, mut paths: Vec<OutsidePath>, names: &[String]) -> End<'g> {
        let elsewhere = self.names.elsewhere;
        let first = |path: &OutsidePath| path[..path.len() + 1 - names.len()].to_vec();
        paths.retain(|path| !elsewhere.is_absent(&first(path)));
        // A module leaves the type of its name in place, see `or_built_in`.
        let is_type = |path| match elsewhere.item(&[first(path)], Namespace::Type) {
            Some(Importable::Item(id)) => !matches!(id, PrimaryNodeId::Module(_)),
            _ => false,
        };
        match paths.is_empty() {
            true => built_in(names),
            false if paths.iter().all(is_type) => End::Outside(paths),
            false => End::Either(vec![End::Outside(paths), built_in(names)]),
        }
    }

    /// Modules can have the name of a built-in type. As in rustc, `names` leads into the type if it does not lead to an
    /// item through the module: with `use std::str;`, `str::from_utf8` is in the module, and `str::len` and `str` are not.
    fn or_built_in(&self, end: End<'g>, names: &[String]) -> End<'g> {
        let is_alone = names.len() == 1;
        let known = |path: &OutsidePath| self.names.impls.is_beside_type(path, names.len());
        match end {
            End::Own(Importable::Item(PrimaryNodeId::Module(_))) if is_alone => built_in(names),
            End::Code(item) if is_alone && matches!(item.kind, ItemKind::Module(_)) => {
                built_in(names)
            }
            End::Gap(BodyCause::Name(Cause::InsideItem(_))) => built_in(names),
            end if end.is_nothing() => built_in(names),
            End::Outside(mut paths) => {
                paths.retain(|path| known(path) != Some(false));
                // The import of another package can be for a macro: `use snapbox::str;`.
                let is_sure = paths.iter().any(|path| known(path) == Some(true));
                match is_sure {
                    true => End::Outside(paths),
                    false => self.before_built_in(paths, names),
                }
            }
            End::Either(ends) => {
                let mut found = Vec::new();
                let mut is_there = false;
                for end in ends {
                    match self.or_built_in(end, names) {
                        End::Either(ends) => found.extend(ends),
                        end => {
                            // It would have the built-in type beside it if it could be absent.
                            is_there |= matches!(end, End::Outside(_));
                            found.push(end);
                        }
                    }
                }
                let mut ends = found;
                // Once is enough, and not at all beside the module.
                ends.retain(|end| !end.is_built_in() || !std::mem::replace(&mut is_there, true));
                match ends.len() {
                    1 => ends.remove(0),
                    _ => End::Either(ends),
                }
            }
            end => end,
        }
    }

    pub(super) fn meaning(
        &self,
        path: PathId,
        kind: UseKind,
        namespace: Namespace,
    ) -> Known<Meaning> {
        let path = &self.code[path];
        let args = self.args_of(path);
        let names = match path.start {
            PathStart::Names(_) => {
                return match self.end_of(path, namespace)? {
                    End::Local(id) => Ok(Meaning::Local(id)),
                    end => self
                        .leads_of_end(end, (kind, namespace), args)
                        .map(Meaning::from),
                };
            }
            PathStart::Type(_) => &path.names[..],
            PathStart::Trait { names, .. } => &path.names[names as usize..],
        };
        let Some((name, inside)) = names.split_last() else {
            return Ok(Meaning::Leads(Leads::gap(BodyCause::NeedsTypes)));
        };
        if namespace == Namespace::Type {
            // `<Lamp as Shape>::Out { .. }`
            return Ok(Meaning::Leads(Leads::gap(BodyCause::NeedsTypes)));
        }
        let name = self.text(*name);
        if !inside.is_empty() {
            return self
                .item(&self.type_in(path, 1)?, None, (name, namespace), args.own)
                .map(Meaning::Leads);
        }
        Ok(Meaning::Leads(match path.start {
            PathStart::Type(of) => {
                // `<Lamp>::new`
                if let TypeRef::Path(inner) = &self.code[of]
                    && let inner = &self.code[*inner]
                    && let PathStart::Names(_) = inner.start
                {
                    let end = self.end_of(inner, Namespace::Type)?;
                    let args = PathArgs {
                        own: args.own,
                        of: self.args_of(inner).own,
                    };
                    let end = match end {
                        End::Outside(mut paths) => {
                            for path in &mut paths {
                                path.push(name.to_string());
                            }
                            End::Outside(paths)
                        }
                        end => End::Member(end.into(), name.to_string()),
                    };
                    return self
                        .leads_of_end(end, (kind, namespace), args)
                        .map(Meaning::from);
                }
                self.item(&self.type_of(of)?, None, (name, namespace), args.own)?
            }
            PathStart::Trait { of, names, .. } => {
                let subject = self.type_of(of)?;
                match self.trait_at(path, names as usize, &subject)? {
                    Some(of_trait) => {
                        self.item(&subject, Some(&of_trait), (name, namespace), args.own)?
                    }
                    None => Leads::gap(BodyCause::NeedsTypes),
                }
            }
            PathStart::Names(_) => unreachable!("answered above"),
        }))
    }

    /// What the name of a pattern is compared with. `None` if it makes a new name.
    pub(super) fn constant_at(&self, name: Name) -> Known<Option<Leads>> {
        let text = self.text(name);
        if !text.starts_with(char::is_uppercase) && !self.names.small.contains(text) {
            return Ok(None);
        }
        let asked = (&[text.to_string()][..], Namespace::Value);
        let end = self.find(&self.ribs, asked, None, &mut Vec::new())?;
        let is_constant = match &end {
            End::Own(Importable::Item(id)) => !matches!(id, PrimaryNodeId::Function(_)),
            End::Own(Importable::Variant(_)) | End::Outside(_) | End::Either(_) => true,
            End::Code(item) => !matches!(item.kind, ItemKind::Function(_)),
            End::Gap(BodyCause::Name(cause)) => !matches!(
                cause,
                Cause::NotFound { .. } | Cause::OtherKind(_) | Cause::Builtin
            ),
            End::Gap(_) => true,
            // A foreign function, or a parameter: rustc refuses it.
            End::Local(_)
            | End::OwnSelf
            | End::Param(_)
            | End::Builtin(_)
            | End::Foreign(_)
            | End::CodeParam
            | End::Header(_)
            | End::Member(..) => false,
        };
        match is_constant {
            true => {
                let asked = (UseKind::Pattern, Namespace::Value);
                self.leads_of_end(end, asked, PathArgs::default())
            }
            false => Ok(None),
        }
    }

    fn leads_of_end(
        &self,
        end: End<'g>,
        (kind, namespace): (UseKind, Namespace),
        args: PathArgs<'g>,
    ) -> Known<Option<Leads>> {
        let is_type = matches!(kind, UseKind::Type | UseKind::Impl);
        Ok(Some(match end {
            End::Local(_) | End::Param(_) | End::Builtin(_) => return Ok(None),
            End::CodeParam => return Ok(None),
            End::Own(Importable::Variant(id)) => {
                Leads::one(LeadTo::Item(BodyTargetId::Variant(id)))
            }
            End::Own(Importable::Item(id)) => {
                let target = match id {
                    PrimaryNodeId::Function(id) => Some(BodyTargetId::Function(id)),
                    PrimaryNodeId::Const(id) => Some(BodyTargetId::Const(id)),
                    PrimaryNodeId::Static(id) => Some(BodyTargetId::Static(id)),
                    PrimaryNodeId::Struct(id) => Some(BodyTargetId::Struct(id)),
                    PrimaryNodeId::Union(id) => Some(BodyTargetId::Union(id)),
                    PrimaryNodeId::Enum(id) if is_type => Some(BodyTargetId::Enum(id)),
                    PrimaryNodeId::Trait(id) if is_type => Some(BodyTargetId::Trait(id)),
                    PrimaryNodeId::TypeAlias(id) if is_type => Some(BodyTargetId::TypeAlias(id)),
                    // `Alias { .. }` makes the struct behind it.
                    PrimaryNodeId::TypeAlias(_) => {
                        let of = self.type_at_end(&end, None, Missing::Open)?;
                        self.names.impls.def_of(&of).map(BodyTargetId::from)
                    }
                    _ => None,
                };
                match target {
                    Some(target) => Leads::one(LeadTo::Item(target)),
                    None => Leads::gap(BodyCause::Name(Cause::OtherKind(id))),
                }
            }
            // `Self(1)`
            End::OwnSelf | End::Header(_) => {
                let of = self.type_at_end(&end, None, Missing::Open)?;
                if let Some(id) = self.names.impls.def_of(&of) {
                    return Ok(Some(Leads::one(LeadTo::Item(id.into()))));
                }
                match of {
                    Ty::Open(_) => Leads::gap(BodyCause::NeedsTypes),
                    // Whatever it is, the header of the impl names it.
                    _ if is_type => return Ok(None),
                    _ if matches!(end, End::Header(_)) => Leads::one(LeadTo::InCode),
                    _ => Leads::gap(BodyCause::NeedsTypes),
                }
            }
            // It has no code.
            End::Code(_) if is_type => return Ok(None),
            End::Code(_) => Leads::one(LeadTo::InCode),
            End::Foreign(name) => Leads::one(LeadTo::Foreign(name)),
            End::Outside(paths) => self.leads_outside(paths, args)?,
            // `T::Out`
            End::Member(..) if is_type => Leads::gap(BodyCause::NeedsTypes),
            End::Member(of, name) => self.member(&of, (&name, namespace), args)?,
            End::Either(all) => {
                let mut leads = Leads::default();
                let mut has_other = false;
                for end in all {
                    // Whoever finds that no other package has the name needs to know what is left.
                    if let End::Builtin(name) = end {
                        let path = ["std", "primitive", &name].map(str::to_string);
                        leads = leads.or(Leads::one(LeadTo::Outside(path.to_vec())));
                        continue;
                    }
                    match self.leads_of_end(end, (kind, namespace), args)? {
                        Some(more) => leads = leads.or(more),
                        None if kind == UseKind::Call => leads.gaps.push(BodyCause::OfValue),
                        None => has_other = true,
                    }
                }
                for lead in leads.found.iter_mut().filter(|_| has_other) {
                    if matches!(lead.how, How::One | How::Quiet) {
                        lead.how = How::OneOf;
                    }
                }
                leads
            }
            End::Gap(cause) => Leads::gap(cause),
        }))
    }

    fn member(
        &self,
        of: &End<'g>,
        (name, namespace): (&str, Namespace),
        args: PathArgs<'g>,
    ) -> Known<Leads> {
        match of {
            End::Own(Importable::Item(PrimaryNodeId::Trait(id))) => {
                return Ok(match self.names.impls.declared_in(*id, name) {
                    Some(id) => Leads {
                        found: vec![Lead {
                            how: How::AnyImpl,
                            to: target_of(id),
                        }],
                        ..Leads::default()
                    },
                    None => Leads::gap(BodyCause::NoSuchItem),
                });
            }
            End::Code(item) => return Ok(self.member_in_code(item, name, namespace)),
            End::Header(item) => {
                let items = match &item.kind {
                    ItemKind::Impl { items, .. } | ItemKind::Trait { items, .. } => &items[..],
                    _ => &[],
                };
                if self.has_item(items, name) {
                    return Ok(Leads::one(LeadTo::InCode));
                }
                if let ItemKind::Impl { of, .. } = &item.kind
                    && let Some(own) = self.item_in_code(*of)?
                {
                    return Ok(self.member_in_code(own, name, namespace));
                }
            }
            _ => {}
        }
        let ty = self.type_at_end(of, args.of, Missing::Open)?;
        self.item(&ty, None, (name, namespace), args.own)
    }

    fn has_variant(&self, item: &Item, name: &str, namespace: Namespace) -> bool {
        let ItemKind::Enum(variants) = &item.kind else {
            return false;
        };
        let mut variants = variants.iter();
        let is_named = |own: &code::Variant| own.is_value || namespace != Namespace::Value;
        variants.any(|variant| self.text(variant.name) == name && is_named(variant))
    }

    fn has_item(&self, items: &[Item], name: &str) -> bool {
        let mut items = items.iter();
        items.any(|item| item.name.is_some_and(|own| self.text(own) == name))
    }

    /// The item in the code that is the type `id`.
    fn item_in_code(&self, id: TypeRefId) -> Known<Option<&'g Item>> {
        let TypeRef::Path(path) = &self.code[id] else {
            return Ok(None);
        };
        let path = &self.code[*path];
        if !matches!(path.start, PathStart::Names(Front::Nothing)) {
            return Ok(None);
        }
        Ok(match self.end_of(path, Namespace::Type)? {
            End::Code(item) => Some(item),
            _ => None,
        })
    }

    /// `Lamp::name` for an item in the code. Only the code itself can have an impl for it, or a trait for every type.
    fn member_in_code(&self, item: &Item, name: &str, namespace: Namespace) -> Leads {
        let is_here = match &item.kind {
            ItemKind::Trait { items, .. } => self.has_item(items, name),
            _ => self.has_variant(item, name, namespace),
        };
        let blocks = self.code.blocks.iter();
        let mut items = blocks.flat_map(|(_, block)| &block.items);
        let is_given = is_here
            || items.any(|own| match &own.kind {
                ItemKind::Impl { of, items, .. } => {
                    let of = match &self.code[*of] {
                        TypeRef::Path(path) => self.code[*path].names.last().copied(),
                        _ => None,
                    };
                    of.is_some() && of == item.name && self.has_item(items, name)
                }
                _ => false,
            });
        match is_given {
            true => Leads::one(LeadTo::InCode),
            false => Leads::gap(BodyCause::InBody),
        }
    }

    /// `ty::name` or `<ty as of_trait>::name`.
    fn item(
        &self,
        ty: &Ty,
        of_trait: Option<&TraitRef>,
        (name, namespace): (&str, Namespace),
        args: Option<&'g Args>,
    ) -> Known<Leads> {
        if of_trait.is_none()
            && let Some(id) = self.variant(ty, name, namespace)
        {
            return Ok(Leads::one(LeadTo::Item(BodyTargetId::Variant(id))));
        }
        if matches!(ty, Ty::Open(_)) {
            return Ok(Leads::gap(BodyCause::NeedsTypes));
        }
        let args = self.args(args)?;
        let site = self.site_at(&self.ribs)?;
        let found = self.names.impls.item(&site, ty, of_trait, name, &args)?;
        Ok(self.leads_of(found, name, &[]))
    }

    fn variant(&self, ty: &Ty, name: &str, namespace: Namespace) -> Option<VariantNodeId> {
        match self.names.impls.def_of(ty)? {
            OrdinaryTypeDefId::Enum(id) => match self.variants_of(id, name, namespace)[..] {
                [End::Own(Importable::Variant(id))] => Some(id),
                _ => None,
            },
            _ => None,
        }
    }

    /// The variants called `name`. In one build an enum has just one. One with braces is no value, so an item of an impl can have its
    /// name.
    fn variants_of(&self, id: EnumNodeId, name: &str, namespace: Namespace) -> Vec<End<'g>> {
        let of = self.names.enums.get(&id).into_iter();
        let variants = of.flat_map(|of| &of.variants);
        let variants = variants
            .filter(|node| node.name == name && Namespaces::of_variant(node).has(namespace));
        variants
            .map(|node| End::Own(Importable::Variant(node.id)))
            .collect()
    }

    /// `gaps` are the causes of the holes in the types of the code.
    pub(super) fn leads_of(
        &self,
        found: Answer<Candidates, Doubt>,
        name: &str,
        gaps: &[TypeGap],
    ) -> Leads {
        let (all, doubts) = match &found {
            Answer::All(all) => (all, &[][..]),
            Answer::AtLeast(some) => (&some.found, some.gaps()),
        };
        let one = match &found {
            Answer::All(all) => all.meant().cloned(),
            Answer::AtLeast(_) => None,
        };
        let of_methods = all.methods.len();
        let of_outside = all.outside.as_ref();
        let of_outside = of_outside.map_or(0, |of| of.types.len() + of.traits.len());
        let how = match of_methods + of_outside {
            1 => How::One,
            _ => How::OneOf,
        };
        let methods = all.methods.iter();
        let mut found: Vec<_> = methods.map(|method| self.lead_of(method, how)).collect();
        if let Some(OutsideMethod {
            types,
            traits,
            is_any_impl,
            ..
        }) = &all.outside
        {
            let how_trait = match is_any_impl {
                true => How::AnyImpl,
                false => how,
            };
            let types = types.iter().map(|path| match &path[..] {
                [own] => (how, ["std", "primitive", own].map(str::to_string).to_vec()),
                _ => (how, path.clone()),
            });
            let how_trait = match one.as_ref().map(|one| &one.runs) {
                Some(Runs::Nothing) => How::Quiet,
                _ => how_trait,
            };
            let traits = traits.iter().map(|path| (how_trait, path.clone()));
            found.extend(types.chain(traits).map(|(how, mut path)| {
                path.push(name.to_string());
                Lead {
                    how,
                    to: LeadTo::Outside(path),
                }
            }));
        }
        let mut leads = Leads {
            one: one.map(Box::new),
            ..Leads::default()
        };
        for lead in found {
            if !leads.found.contains(&lead) {
                leads.found.push(lead);
            }
        }
        leads.gaps = self.causes(doubts, gaps);
        leads
    }

    /// The same for what runs without a call: all of these, or some of them.
    pub(super) fn leads_of_all(
        &self,
        (runs, is_choice): (Answer<Vec<Method>, Doubt>, bool),
        gaps: &[TypeGap],
    ) -> Answer<Vec<Lead>, BodyCause> {
        let how = match is_choice {
            true => How::OneOf,
            false => How::One,
        };
        let (methods, doubts) = match &runs {
            Answer::All(all) => (all, &[][..]),
            Answer::AtLeast(some) => (&some.found, some.gaps()),
        };
        let mut found = Vec::new();
        // The code of a closure is part of this body, and a function is linked where it is named.
        let methods = methods
            .iter()
            .filter(|method| !matches!(method.runs, Runs::Code(_) | Runs::Std(_)));
        for method in methods {
            let lead = self.lead_of(method, how);
            if !found.contains(&lead) {
                found.push(lead);
            }
        }
        Answer::new(found, self.causes(doubts, gaps))
    }

    /// Each of these once, for what is known to run.
    pub(super) fn leads_to(&self, methods: Vec<Method>, how: How) -> Vec<Lead> {
        let mut found = Vec::new();
        for method in &methods {
            let lead = self.lead_of(method, how);
            if !found.contains(&lead) {
                found.push(lead);
            }
        }
        found
    }

    pub(super) fn reads_source(&self) -> bool {
        self.names.impls.reads_source()
    }

    pub(super) fn causes(&self, doubts: &[Doubt], gaps: &[TypeGap]) -> Vec<BodyCause> {
        let causes = doubts.iter().map(|doubt| match doubt {
            Doubt::NothingFits => BodyCause::NoSuchItem,
            Doubt::Type(Some(OpenId::Code(at))) => {
                BodyCause::NoType(Box::new(gaps[*at as usize].clone()))
            }
            doubt => BodyCause::Doubt(self.names.impls.reason(doubt)),
        });
        causes.collect()
    }

    /// The function `name` of a trait for the types that it is used with. `None` if one of the types that choose the impl is
    /// not known, or if no impl or trait here is known to have it: what `std` runs can call ours in turn. Then it stays that
    /// of any impl.
    pub(super) fn lead_of_impl(
        &self,
        site: &CodeSite<'a>,
        scheme: &Scheme,
        args: Vec<Answer<impls::Arg, &TypeGap>>,
        name: &str,
    ) -> Known<Option<Lead>> {
        // Those of the trait, `Self` first.
        let choosing = args.get(..scheme.own.start).unwrap_or_default();
        if args.len() != scheme.params.len()
            || choosing.iter().any(|arg| matches!(arg, Answer::AtLeast(_)))
        {
            return Ok(None);
        }
        let values = args.into_iter().map(|arg| match arg {
            Answer::All(arg) => arg,
            Answer::AtLeast(more) => more.found,
        });
        let types = scheme.with(&values.collect::<Vec<_>>());
        let (Some(ty), Some(of_trait)) = (&types.self_type, &types.of_trait) else {
            return Ok(None);
        };
        let found = self.names.impls.item(site, ty, Some(of_trait), name, &[])?;
        let Answer::All(found) = &found else {
            return Ok(None);
        };
        let found = found.meant();
        let found = found.filter(|own| matches!(own.runs, Runs::One(_) | Runs::Nothing));
        Ok(found.map(|method| self.lead_of(method, How::One)))
    }

    fn lead_of(&self, method: &Method, how: How) -> Lead {
        let how_open = match how {
            How::One => How::AnyImpl,
            how => how,
        };
        let outside = |declared: &Declared| match declared {
            Declared::Here(id) => target_of(*id),
            Declared::Outside(path) => LeadTo::Outside(path.clone()),
            Declared::Unnamed(name) => {
                unreachable!("`{name}` was found in an impl, so it is known what runs")
            }
        };

        let (how, to) = match method.runs {
            Runs::One(id) => (how, target_of(id)),
            Runs::Outside | Runs::Package(_) | Runs::Code(_) => (how, outside(&method.declared)),
            Runs::Nothing => match how {
                How::One => (How::Quiet, outside(&method.declared)),
                how => (how, outside(&method.declared)),
            },
            Runs::Open(_) => (how_open, outside(&method.declared)),
            Runs::Std(_) => unreachable!("it stands beside the method that is meant"),
        };
        Lead { how, to }
    }

    // ---- What a value is ----

    /// The type or variant that `path` makes or takes apart, if it leads to just one. The arguments that nobody wrote are
    /// open.
    pub(super) fn constructor(
        &self,
        path: PathId,
        leads: &Leads,
        namespace: Namespace,
    ) -> Known<Result<Constructor, TypeGap>> {
        let path = &self.code[path];
        let to = match only_lead(leads) {
            Ok(to) => to,
            Err(gap) => return Ok(Err(gap)),
        };
        let args = self.args_of(path);
        let is_itself = !path.has_lifetime
            && matches!(path.start, PathStart::Names(_))
            && match self.end_of(path, namespace)? {
                // An alias has no variants to import.
                End::Own(Importable::Variant(_)) => true,
                End::Member(of, _) => self.is_type_itself(&of),
                end => self.is_type_itself(&end),
            };
        let open = Missing::Open;
        let (of, variant) = match to {
            LeadTo::Item(BodyTargetId::Variant(id)) => {
                let home = self.names.values.enums[id];
                let named = match path.start {
                    PathStart::Names(_) => match self.end_of(path, namespace)? {
                        End::Member(of, _) => self.type_at_end(&of, args.of, open)?,
                        _ => UNREAD,
                    },
                    PathStart::Type(_) | PathStart::Trait { .. } => self.type_in(path, 1)?,
                };
                let of = match self.names.impls.def_of(&named) {
                    Some(own) if own == home.into() => named,
                    _ => {
                        let args = self.args(args.of.or(args.own))?;
                        self.names.impls.item_type(home.into(), &args, open)?
                    }
                };
                let mut variants = self.names.enums[&home].variants.iter();
                let variant = variants.find(|own| own.id == *id);
                (of, variant.map(|own| own.name.clone()))
            }
            LeadTo::Item(
                BodyTargetId::Struct(_) | BodyTargetId::Union(_) | BodyTargetId::TypeAlias(_),
            ) => {
                let of = match path.start {
                    PathStart::Names(_) => {
                        let end = self.end_of(path, Namespace::Type)?;
                        self.type_at_end(&end, args.own, open)?
                    }
                    PathStart::Type(_) | PathStart::Trait { .. } => self.type_in(path, 0)?,
                };
                (of, None)
            }
            LeadTo::Outside(own) => {
                let impls = self.names.impls;
                // `Option::<u8>::None` or `None::<u8>`
                let of_enum = self.args(args.of.or(args.own))?;
                let own_paths = std::slice::from_ref(own);
                match self.names.elsewhere.item(own_paths, namespace) {
                    Some(Importable::Variant(id)) => {
                        let home = self.names.values.enums[&id];
                        let of = impls.item_type(home.into(), &of_enum, open)?;
                        let mut variants = self.names.enums[&home].variants.iter();
                        let variant = variants.find(|own| own.id == id);
                        (of, variant.map(|own| own.name.clone()))
                    }
                    Some(Importable::Item(id)) => match type_def(id) {
                        Some(id) => (impls.item_type(id, &self.args(args.own)?, open)?, None),
                        None => return Ok(Err(TypeGap::Missed)),
                    },
                    None => match impls.variant_of_std(own, &of_enum) {
                        Some((of, variant)) => (of, Some(variant)),
                        None => match impls.outside_type(own, &self.args(args.own)?, open) {
                            of @ Ty::Item(..) => (of, None),
                            _ => return Ok(Err(TypeGap::Package)),
                        },
                    },
                }
            }
            LeadTo::InCode | LeadTo::Foreign(_) => return Ok(Err(TypeGap::InCode)),
            LeadTo::Item(_) | LeadTo::Elsewhere(_) => return Ok(Err(TypeGap::Missed)),
        };
        Ok(match of {
            Ty::Open(_) => Err(TypeGap::Written),
            of => Ok(Constructor {
                of,
                variant,
                is_itself,
            }),
        })
    }

    /// Whether it is a struct, enum or union of the workspace, and no `Self` or alias.
    fn is_type_itself(&self, end: &End<'g>) -> bool {
        let id = match end {
            End::Own(Importable::Item(id)) => Some(*id),
            End::Outside(paths) => match self.names.elsewhere.item(paths, Namespace::Type) {
                Some(Importable::Item(id)) => Some(id),
                _ => None,
            },
            _ => None,
        };
        let id = id.and_then(type_def);
        id.is_some_and(|id| !matches!(id, OrdinaryTypeDefId::TypeAlias(_)))
    }

    /// What `path` is as a value, or why nobody knows it.
    pub(super) fn value(
        &self,
        id: PathId,
        leads: &Leads,
        is_called: bool,
    ) -> Known<Result<Named, TypeGap>> {
        let impls = self.names.impls;
        let to = match only_lead(leads) {
            Ok(to) => to,
            Err(gap) => return Ok(Err(gap)),
        };
        let constructor = self.constructor(id, leads, Namespace::Value)?;
        if let Ok(of) = &constructor {
            // `struct flock { .. }` beside `fn flock()`: only the function is a value.
            let is_value = |fields: &FieldTypes| fields.iter().all(|(name, _)| name.is_none());
            let is_value = match impls.fields_of(&of.of, of.variant.as_deref())? {
                Some(Answer::All(fields)) => is_value(&fields),
                Some(Answer::AtLeast(some)) => is_value(&some.found),
                None => false,
            };
            if is_value {
                let of = of.clone();
                return Ok(Ok(Named::Made { of, is_called }));
            }
        }
        let path = &self.code[id];
        let args = self.args_of(path);
        let named = |scheme, of_trait, on| {
            let args = self.args(args.own)?;
            Ok(Ok(Named::Item(OfItem {
                scheme,
                of_trait,
                args,
                on,
            })))
        };
        let item = |scheme, on| named(scheme, Vec::new(), on);
        // `Shape::<u8>::area`
        let of_any_type = |scheme| named(scheme, self.args(args.of)?, None);
        if let Some(method) = &leads.one {
            return match impls.scheme_of_method(method)? {
                Some(scheme) => item(scheme, Some(on_of(method))),
                None => Ok(Err(TypeGap::Package)),
            };
        }
        Ok(match to {
            LeadTo::Item(BodyTargetId::Function(id)) => {
                return item(impls.scheme_of_function(*id)?, None);
            }
            LeadTo::Item(BodyTargetId::Const(id)) => self.type_of_value((*id).into())?,
            LeadTo::Item(BodyTargetId::Static(id)) => self.type_of_value((*id).into())?,
            LeadTo::Item(to @ (BodyTargetId::Method(_) | BodyTargetId::AssocConst(_))) => {
                let id = match to {
                    BodyTargetId::Method(id) => AssocId::Method(*id),
                    BodyTargetId::AssocConst(id) => AssocId::Const(*id),
                    _ => unreachable!("it is one of the two"),
                };
                match self.is_of_trait(path)? {
                    // `Shape::unit()`
                    true => return of_any_type(impls.scheme_of_item(id)?),
                    false => Err(TypeGap::Several),
                }
            }
            LeadTo::Outside(own) => {
                let elsewhere = self.names.elsewhere;
                match elsewhere.item(std::slice::from_ref(own), Namespace::Value) {
                    Some(Importable::Item(PrimaryNodeId::Function(id))) => {
                        return item(impls.scheme_of_function(id)?, None);
                    }
                    Some(Importable::Item(
                        id @ (PrimaryNodeId::Const(_) | PrimaryNodeId::Static(_)),
                    )) => return self.type_of_value(id),
                    _ => {}
                }
                // `Default::default()`, and functions.
                if let Some(scheme) = impls.scheme_of_std(own)?
                    && (args.of.is_none() || scheme.types.of_trait.is_some())
                {
                    return of_any_type(scheme);
                }
                let Some((name, of)) = own.split_last() else {
                    return Ok(Err(TypeGap::Package));
                };
                let of = self.type_outside(&[of.to_vec()], args.of, Missing::Open)?;
                if !matches!(of, Ty::Item(..)) {
                    return Ok(Err(TypeGap::Package));
                }
                let site = self.site_at(&self.ribs)?;
                let found = impls.item(&site, &of, None, name, &self.args(args.own)?)?;
                match &found {
                    Answer::All(all) => match all.meant() {
                        Some(method) => match impls.scheme_of_method(method)? {
                            Some(scheme) => return item(scheme, Some(on_of(method))),
                            None => Err(TypeGap::Package),
                        },
                        None => Err(TypeGap::of(all)),
                    },
                    Answer::AtLeast(some) => Err(self.doubted(some.gaps())),
                }
            }
            LeadTo::InCode | LeadTo::Foreign(_) => Err(TypeGap::InCode),
            LeadTo::Item(_) | LeadTo::Elsewhere(_) => {
                Err(constructor.err().unwrap_or(TypeGap::Missed))
            }
        })
    }

    /// Whether the last name of `path` is an item of a trait of the graph, of whatever type.
    fn is_of_trait(&self, path: &'g Path) -> Known<bool> {
        if !matches!(path.start, PathStart::Names(_)) {
            return Ok(false);
        }
        let end = self.end_of(path, Namespace::Value)?;
        Ok(match end {
            End::Member(of, _) => {
                matches!(*of, End::Own(Importable::Item(PrimaryNodeId::Trait(_))))
            }
            _ => false,
        })
    }

    /// The same for a const, static or function in a block around `id`. Its type is written, so it needs no node. `None` for
    /// all else, and for what is in a module in the code.
    pub(super) fn value_in_code(&mut self, id: PathId) -> Known<Option<Named>> {
        let End::Code(item) = self.end_of(&self.code[id], Namespace::Value)? else {
            return Ok(None);
        };
        let has_item = |rib: &Rib<'g>| match rib {
            Rib::Block(id) => {
                let mut items = self.code[*id].items.iter();
                items.any(|own| std::ptr::eq(own, item))
            }
            _ => false,
        };
        let Some(at) = self.ribs.iter().rposition(has_item) else {
            return Ok(None);
        };
        // Its names mean what they mean where it stands, not here.
        let mut ribs = self.ribs[..=at].to_vec();
        let Rib::Block(block) = ribs[at] else {
            unreachable!("it has items");
        };
        let mut items = self.code[block].items.iter();
        let place = items.position(|own| std::ptr::eq(own, item));
        let of = ItemAt(block, place.expect("it is in this block"));
        ribs.extend([Rib::Wall, Rib::Params(&item.generics.params)]);
        let here = std::mem::replace(&mut self.ribs, ribs);
        let found = self.type_of_item(item, of);
        self.ribs = here;
        found
    }

    fn type_of_item(&self, item: &Item, of: ItemAt) -> Known<Option<Named>> {
        Ok(match &item.kind {
            ItemKind::Value { ty, .. } => Some(Named::Is(self.type_of(*ty)?)),
            ItemKind::Function(own) => {
                let inputs = own.params.iter().map(|param| match param.ty {
                    Some(ty) => self.type_of(ty),
                    None => Ok(UNREAD),
                });
                let inputs = inputs.collect::<Known<_>>()?;
                let output = match own.output {
                    // It gives a future, whose type has no name.
                    _ if own.is_async => UNREAD,
                    Some(ty) => self.type_of(ty)?,
                    None => Ty::unit(),
                };
                Some(Named::InCode {
                    of,
                    is_safe: !own.is_unsafe,
                    called: Called { inputs, output },
                })
            }
            _ => None,
        })
    }

    /// Why the lookup of a method or field does not say what it is.
    pub(super) fn doubted(&self, doubts: &[Doubt]) -> TypeGap {
        TypeGap::doubted(self.names.impls, doubts)
    }

    fn type_of_value(&self, id: PrimaryNodeId) -> Known<Result<Named, TypeGap>> {
        let ty = self.names.values.types[&id];
        let ty = self.names.impls.type_of_value(id, ty)?;
        Ok(Ok(Named::Is(ty)))
    }

    /// `paths` are all that it can mean in other packages. `String::from` can also be ours: `impl From<Lamp> for String`.
    fn leads_outside(&self, paths: Vec<OutsidePath>, args: PathArgs<'g>) -> Known<Leads> {
        // `Clone::clone(x)` runs what the type of `x` has.
        if let [path] = &paths[..]
            && let Some((name, of)) = path.split_last()
            && let Some(mut path) = self.names.impls.std_trait_at(of)
        {
            path.push(name.clone());
            return Ok(Leads {
                found: vec![Lead {
                    how: How::AnyImpl,
                    to: LeadTo::Outside(path),
                }],
                gaps: Vec::new(),
                one: None,
            });
        }
        let elsewhere = self.names.elsewhere;
        // `other::Lamp::new`, or what a trait gives to `Lamp`. Variants and items of modules are linked by their path.
        if elsewhere.item(&paths, Namespace::Value).is_none()
            && let [path] = &paths[..]
            && let Some((name, of)) = path.split_last()
            && let Some(Importable::Item(id)) = elsewhere.item(&[of.to_vec()], Namespace::Type)
            && let Some(id) = type_def(id)
        {
            let of = self.args(args.of)?;
            let ty = self.names.impls.item_type(id, &of, Missing::Open)?;
            let site = self.site_at(&self.ribs)?;
            let args = self.args(args.own)?;
            let found = self.names.impls.item(&site, &ty, None, name, &args)?;
            // Without a known release of Rust no answer by a type is whole. The path alone still leads to what the type has
            // itself, which comes before all traits.
            if !is_of_no_release(&found) {
                let leads = self.leads_of(found, name, &[]);
                if !leads.found.is_empty() {
                    return Ok(leads);
                }
            }
        }
        let own = match &paths[..] {
            [path] => match path.split_last() {
                Some((name, of))
                    if of.len() > 1 && !is_std_module(of) && self.names.impls.may_have(name) =>
                {
                    let args_of = self.args(args.of)?;
                    let ty = self.names.impls.outside_type(of, &args_of, Missing::Open);
                    let site = self.site_at(&self.ribs)?;
                    let args = self.args(args.own)?;
                    let found = self.names.impls.item(&site, &ty, None, name, &args)?;
                    Some((found, name.clone(), ty))
                }
                _ => None,
            },
            _ => None,
        };
        let leads = Leads::one_of(paths.into_iter().map(LeadTo::Outside).collect());
        let Some((mut found, name, ty)) = own else {
            return Ok(leads);
        };
        let is_one = matches!(&found, Answer::All(all) if all.one().is_some());
        let is_elsewhere =
            !is_of_no_release(&found) && self.names.impls.is_elsewhere(&found, &ty, &name);
        Ok(match (is_elsewhere, is_one, ty) {
            (true, ..) => leads,
            // Of a type of `std` it is known what it has itself.
            (false, true, Ty::Item(..)) => self.leads_of(found, &name, &[]),
            _ => {
                // `leads` has it already, if it is one of these.
                let methods = match &mut found {
                    Answer::All(all) => &mut all.methods,
                    Answer::AtLeast(some) => &mut some.found.methods,
                };
                methods.retain(|method| !method.is_of_std_type());
                leads.or(self.leads_of(found, &name, &[]))
            }
        })
    }
}

/// Whether an answer is open because the release of Rust is another one than that of the list, or is not known.
fn is_of_no_release(found: &Answer<Candidates, Doubt>) -> bool {
    let is_release = |gap: &Doubt| matches!(gap, Doubt::OtherRelease | Doubt::UnknownRelease);
    matches!(found, Answer::AtLeast(some) if some.gaps().iter().any(is_release))
}

fn type_def(id: PrimaryNodeId) -> Option<OrdinaryTypeDefId> {
    Some(match id {
        PrimaryNodeId::Struct(id) => id.into(),
        PrimaryNodeId::Enum(id) => id.into(),
        PrimaryNodeId::Union(id) => id.into(),
        PrimaryNodeId::TypeAlias(id) => id.into(),
        _ => return None,
    })
}

/// The type that has the method, with the arguments of the trait.
fn on_of(method: &Method) -> (Ty, Vec<impls::Arg>) {
    let of_trait = method.of_trait.as_ref();
    let args = of_trait.map_or(Vec::new(), |of| of.args.clone());
    (method.on.clone(), args)
}

/// The one thing that a name leads to, or why it is not known.
fn only_lead(leads: &Leads) -> Result<&LeadTo, TypeGap> {
    match (&leads.found[..], leads.gaps.first()) {
        (_, Some(gap)) => Err(TypeGap::Name(Box::new(gap.clone()))),
        ([Lead { to, .. }], None) => Ok(to),
        _ => Err(TypeGap::Several),
    }
}
