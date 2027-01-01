//! What is written in the code of one piece, from its tree. [`Sites`] says where something can run. The rules here say where
//! the types that are written nearby settle that nothing does. Whatever is not surely harmless is a gap.
//!
//! These rules know only [`Known`] of a type. They go when each expression has its type.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use syn_parser::parser::bodies::BodyPlace;
use syn_parser::parser::code::{
    BlockId, BlockKind, Brings, BuiltValue, Code, Expanded, Expr, ExprId, Function, Item, ItemKind,
    Literal, LocalId, MathOp, Name, Operator, OperatorId, OperatorKind, OrderOp, Param, Pat, PatId,
    PathId, PathStart, Root, Statement, StatementEnd, TypeRef, TypeRefId,
};
use syn_parser::resolve::type_resolution_v2::bodies::BodyReport;
use syn_parser::resolve::type_resolution_v2::bodies::sites::{Around as Inside, SiteKind, Sites};

use super::builds::can_have;
use super::facts::Reason;
use super::source::{self, Around, Closure, Found, Known, NUMBERS, Names, Seen, Written, plain_if};
use Known::{Number, NumberRef, Other, Plain, Reference};

/// The code of one owner, kept until all packages are stored.
pub struct Tree {
    pub(super) code: Arc<Code>,
    /// Sorted by path.
    locals: Vec<(PathId, LocalId)>,
    pub(super) sites: Sites,
    /// The names of the uses of the sites, by path.
    written: HashMap<PathId, String>,
}

impl Tree {
    pub fn new(
        code: Arc<Code>,
        report: &BodyReport,
    ) -> Result<Self, syn_parser::error::SynParserError> {
        let sites = report.sites()?;
        let names = sites.all.iter().filter_map(|site| match site.what {
            SiteKind::Name {
                path,
                number: Some(number),
                ..
            } => Some((path, report.uses[number].path.join("::"))),
            _ => None,
        });
        Ok(Self {
            written: names.collect(),
            code,
            locals: report.locals.clone(),
            sites,
        })
    }

    fn local(&self, path: PathId) -> Option<LocalId> {
        let at = self.locals.binary_search_by_key(&path, |one| one.0).ok()?;
        Some(self.locals[at].1)
    }

    /// The names that the items in the code take: those of built-in types, and all aliases.
    pub fn add_names(&self, names: &mut Names) {
        for (_, block) in self.code.blocks.iter() {
            let imports = block.imports.iter().filter_map(|one| match one.brings {
                // `use std::str` is a module, which leaves the type its name.
                Brings::Name(name) if !self.is_of_std(&one.path) => Some(name),
                _ => None,
            });
            let taken = imports.map(|name| self.code.text(name).to_string());
            names.taken.extend(taken);
            block
                .items
                .iter()
                .for_each(|item| self.names_of(item, names));
        }
    }

    /// The names that imports in the code bring, each with its path.
    pub fn add_imports(&self, found: &mut Vec<(String, Vec<String>)>) {
        for (_, block) in self.code.blocks.iter() {
            for one in &block.imports {
                if let Brings::Name(name) = one.brings {
                    let path = one
                        .path
                        .iter()
                        .map(|name| self.code.text(*name).to_string());
                    found.push((self.code.text(name).to_string(), path.collect()));
                }
            }
        }
    }

    /// Whether a block has a glob import that is not from the standard library.
    pub fn has_glob(&self) -> bool {
        let mut imports = self
            .code
            .blocks
            .iter()
            .flat_map(|(_, block)| &block.imports);
        imports.any(|one| matches!(one.brings, Brings::All) && !self.is_of_std(&one.path))
    }

    fn has_impl(&self) -> bool {
        let mut items = self.code.blocks.iter().flat_map(|(_, block)| &block.items);
        items.any(|item| matches!(item.kind, ItemKind::Impl { .. } | ItemKind::Trait { .. }))
    }

    fn is_of_std(&self, path: &[Name]) -> bool {
        let first = path.first().map(|name| self.code.text(*name));
        matches!(first, Some("std" | "core"))
    }

    fn names_of(&self, item: &Item, names: &mut Names) {
        let params = item.generics.params.iter().copied();
        for name in item.name.into_iter().chain(params.clone()) {
            names.taken.insert(self.code.text(name).to_string());
        }
        names
            .aliases
            .extend(params.map(|name| self.code.text(name).to_string()));
        match &item.kind {
            ItemKind::Type { .. } => {
                let name = item.name.map(|name| self.code.text(name).to_string());
                names.aliases.extend(name);
            }
            ItemKind::Trait { items, .. } | ItemKind::Impl { items, .. } => {
                items.iter().for_each(|item| self.names_of(item, names));
            }
            _ => {}
        }
    }
}

/// Where a value goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fate {
    /// Nowhere: the place needs a `()`.
    Unit,
    /// To the callee or into a larger value: who takes it answers for it. Also for what is surely `bool`.
    Moved,
    /// To the caller.
    Returned,
    /// It ends in this code.
    Ends,
    /// Something is read of it, or a reference is made. A new value ends here too.
    Place,
}
use Fate::*;

struct Reader<'a> {
    tree: &'a Tree,
    code: &'a Code,
    names: &'a Names,
    around: &'a dyn Around,
    written: Written,
    /// What is known of each expression that was read.
    known: HashMap<ExprId, Known>,
    /// The same for local names, and whether it is declared with a `dyn`.
    locals: HashMap<LocalId, (Known, bool)>,
    own_self: Option<LocalId>,
    /// The blocks with a name around this place, and what is known of the values that a `break` gives them.
    labels: Vec<(&'a str, Option<Known>)>,
    /// Whether what is returned may be changed with `Deref`.
    returns_reference: bool,
    /// Whether `Self` can be a reference.
    of_self: bool,
}

fn bytes(place: BodyPlace) -> Range<usize> {
    place.start as usize..place.end as usize
}

/// `signature`: that of the owner, if it is a function.
pub fn read(
    tree: &Tree,
    signature: Option<&source::Inside>,
    names: &Names,
    around: &dyn Around,
) -> Written {
    let code = &*tree.code;
    let own_self = code
        .params
        .first()
        .and_then(|param| match &code[param.pat] {
            Pat::Bind { local, .. } if code.text(code[*local].name) == "self" => Some(*local),
            _ => None,
        });
    let mut reader = Reader {
        tree,
        code,
        names,
        around,
        written: Written::default(),
        known: HashMap::new(),
        locals: HashMap::new(),
        own_self,
        labels: Vec::new(),
        returns_reference: false,
        // An impl in the code has a `Self` of its own.
        of_self: around.of_self() || tree.has_impl(),
    };
    reader.written.closures = tree
        .sites
        .closures
        .iter()
        .map(|id| Closure {
            bytes: bytes(code.whole(*id)),
            around: reader.closure_of(tree.sites.exprs[id]),
        })
        .collect();
    let inside = tree.sites.exprs.iter();
    let (settled, running): (Vec<_>, Vec<_>) = inside.partition(|(_, inside)| inside.is_const);
    let sign = |(id, _): (&ExprId, _)| bytes(code.sign(*id));
    reader.written.consts = settled.into_iter().map(sign).collect();
    for one in running {
        reader.written.consts.remove(&sign(one));
    }
    reader.owner(signature);
    reader.sites();
    reader.written
}

impl Reader<'_> {
    /// The length of an array and the like are not read by the rules.
    fn known_of(&self, id: ExprId) -> Known {
        self.known.get(&id).copied().unwrap_or(Other)
    }

    /// Its number.
    fn closure_of(&self, inside: Inside) -> Option<usize> {
        let id = inside.closure?;
        self.tree.sites.closures.iter().position(|one| *one == id)
    }

    fn push(&mut self, seen: Seen, place: BodyPlace, inside: Inside) {
        let closure = self.closure_of(inside);
        self.written.found.push(Found {
            seen,
            bytes: bytes(place),
            closure,
            is_const: inside.is_const,
        });
    }

    fn gap(&mut self, reason: Reason, name: impl Into<String>, place: BodyPlace, inside: Inside) {
        self.push(Seen::Gap(reason, name.into()), place, inside);
    }

    fn gap_at(&mut self, reason: Reason, name: &str, id: ExprId) {
        let inside = self.tree.sites.exprs[&id];
        self.gap(reason, name, self.code.whole(id), inside);
    }

    // ---- What the written types say ----

    fn single_name(&self, path: PathId) -> Option<&str> {
        let path = &self.code[path];
        match (path.start, &path.names[..], &path.args) {
            (PathStart::Names, [name], None) => Some(self.code.text(*name)),
            _ => None,
        }
    }

    fn type_known(&self, id: TypeRefId) -> Known {
        match &self.code[id] {
            TypeRef::Path(path) => match self.single_name(*path) {
                Some(name) if NUMBERS.contains(&name) && !self.names.taken.contains(name) => Number,
                _ => Other,
            },
            TypeRef::Ref { of, .. } => match self.type_known(*of) {
                Number => NumberRef,
                _ => Reference,
            },
            TypeRef::Pointer { .. } | TypeRef::Function { .. } | TypeRef::Never => Plain,
            TypeRef::Array { of, .. } => plain_if(self.type_known(*of) != Other),
            TypeRef::Tuple(parts) => {
                plain_if(parts.iter().all(|part| self.type_known(*part) != Other))
            }
            TypeRef::Macro(call) => match self.code[*call].made {
                Expanded::Type(made) => self.type_known(made),
                _ => Other,
            },
            TypeRef::Slice(_)
            | TypeRef::Dyn(_)
            | TypeRef::Impl(_)
            | TypeRef::Infer
            | TypeRef::Unread => Other,
        }
    }

    /// Whether a value for this type can be changed by the compiler with `Deref`.
    fn may_be_reference(&self, id: TypeRefId) -> bool {
        match &self.code[id] {
            TypeRef::Path(path) => {
                let own = &self.code[*path];
                let name = |at: usize| own.names.get(at).map(|name| self.code.text(*name));
                let mut names = own.names.iter().map(|name| self.code.text(*name));
                matches!(own.start, PathStart::Type(_) | PathStart::Trait { .. })
                    || name(0) == Some("Self") && (own.names.len() > 1 || self.of_self)
                    || names.any(|name| self.names.aliases.contains(name))
            }
            TypeRef::Array { .. }
            | TypeRef::Function { .. }
            | TypeRef::Impl(_)
            | TypeRef::Never
            | TypeRef::Pointer { .. }
            | TypeRef::Slice(_) => false,
            TypeRef::Tuple(parts) => parts.iter().any(|part| self.may_be_reference(*part)),
            TypeRef::Ref { .. }
            | TypeRef::Dyn(_)
            | TypeRef::Infer
            | TypeRef::Macro(_)
            | TypeRef::Unread => true,
        }
    }

    fn has_dyn(&self, id: TypeRefId) -> bool {
        use syn_parser::parser::code::{Arg, Args};
        match &self.code[id] {
            TypeRef::Dyn(_) => true,
            TypeRef::Ref { of, .. } => self.has_dyn(*of),
            TypeRef::Path(path) => {
                let args = self.code[*path].args.iter().flatten();
                let args = args.filter_map(|(_, args)| match args {
                    Args::Angles(args) => Some(args),
                    Args::Function { .. } => None,
                });
                let mut args = args.flatten();
                args.any(|arg| matches!(arg, Arg::Type(ty) if self.has_dyn(*ty)))
            }
            _ => false,
        }
    }

    // ---- Functions, patterns and items ----

    fn owner(&mut self, signature: Option<&source::Inside>) {
        let params = &self.code.params;
        if let Some(signature) = signature {
            if signature.is_unsafe {
                let start = BodyPlace { start: 0, end: 0 };
                self.gap(Reason::Unsafe, "unsafe fn", start, Inside::default());
            }
            self.returns_reference = signature.returns_reference;
            // A `cfg` on one of them, which is read in another way there
            let is_same = signature.inputs.len() == params.len();
            for (at, param) in params.iter().enumerate() {
                let (known, is_dyn) = match is_same {
                    true => signature.inputs[at],
                    false => (Other, false),
                };
                self.param(*param, known, is_dyn);
            }
        }
        match self.code.root {
            Root::Code(id) | Root::ItemsInGraph(id) => match (&self.code[id], signature) {
                (Expr::Block(BlockKind::Plain, block), Some(_)) => {
                    self.block(*block, Returned);
                }
                _ => {
                    self.expr(id, Moved);
                }
            },
            Root::Unread => {}
        }
    }

    fn param(&mut self, param: Param, known: Known, is_dyn: bool) {
        let place = self.code.place_of(param.pat);
        let is_self = matches!(&self.code[param.pat], Pat::Bind { local, .. }
            if self.code.text(self.code[*local].name) == "self");
        if known == Other {
            let name = if is_self { "self" } else { "a parameter" };
            let mut inside = Inside::default();
            // All of a parameter of a function in the code counts for what is around it.
            inside.closure = self.closure_around(place);
            self.gap(Reason::Drop, name, place, inside);
        }
        // `self: Rc<Self>` too: only its fields are asked for.
        self.pattern(param.pat, if is_self { Other } else { known });
        if let Pat::Bind { local, .. } = &self.code[param.pat] {
            self.locals.entry(*local).and_modify(|one| one.1 = is_dyn);
        }
    }

    fn closure_around(&self, place: BodyPlace) -> Option<ExprId> {
        self.tree.sites.closures_at(self.code, place)[0]
    }

    fn pattern(&mut self, id: PatId, known: Known) {
        // What a pattern takes out of a reference is a reference, and of a number a number.
        let part = match known {
            Number | NumberRef => known,
            _ => Other,
        };
        let code = self.code;
        match &code[id] {
            Pat::Bind { local, inner, .. } => {
                let own = match code[*local].is_ref {
                    true if known == Number => NumberRef,
                    true => Reference,
                    false => known,
                };
                self.locals.insert(*local, (own, false));
                inner.iter().for_each(|inner| self.pattern(*inner, known));
            }
            Pat::Typed(inner, ty) => self.pattern(*inner, self.type_known(*ty)),
            Pat::Ref(inner) => {
                let known = if known == NumberRef { Number } else { Other };
                self.pattern(*inner, known);
            }
            Pat::Or(cases) => cases.iter().for_each(|case| self.pattern(*case, known)),
            Pat::Slice(parts) => parts.iter().for_each(|case| self.pattern(*case, part)),
            Pat::Tuple(parts) | Pat::TupleStruct(_, parts) => {
                parts.iter().for_each(|case| self.pattern(*case, Other));
            }
            Pat::Struct(_, fields) => {
                fields
                    .iter()
                    .for_each(|(_, case)| self.pattern(*case, Other));
            }
            Pat::Macro(call) => match code[*call].made {
                Expanded::Pat(made) => self.pattern(made, known),
                Expanded::Expr(_) | Expanded::Type(_) | Expanded::Statements | Expanded::Not(_) => {
                }
            },
            Pat::Value(value) => {
                self.expr(*value, Moved);
            }
            Pat::Range { start, end, .. } => {
                for value in [start, end].into_iter().flatten() {
                    self.expr(*value, Moved);
                }
            }
            Pat::Path(_) | Pat::Wild | Pat::Rest | Pat::Unread => {}
        }
    }

    fn item(&mut self, item: &Item) {
        match &item.kind {
            ItemKind::Function(Function {
                params,
                output,
                body,
                is_async: _,
                is_unsafe: _,
            }) => {
                if let Some(body) = body {
                    for param in params {
                        let ty = param
                            .ty
                            .expect("a function has the types of its parameters");
                        self.param(*param, self.type_known(ty), self.has_dyn(ty));
                    }
                    let returns = output.is_some_and(|ty| self.may_be_reference(ty));
                    let before = std::mem::replace(&mut self.returns_reference, returns);
                    self.expr(*body, Returned);
                    self.returns_reference = before;
                }
            }
            ItemKind::Value { value, .. } => {
                value.iter().for_each(|value| {
                    self.expr(*value, Moved);
                });
            }
            ItemKind::Enum(variants) => {
                for value in variants.iter().filter_map(|variant| variant.value) {
                    self.expr(value, Moved);
                }
            }
            ItemKind::Trait { items, .. } | ItemKind::Impl { items, .. } => {
                items.iter().for_each(|item| self.item(item));
            }
            ItemKind::Module(block) => {
                self.block(*block, Moved);
            }
            // The last three are in the tree as sites or not read, or run nothing.
            ItemKind::Struct { .. }
            | ItemKind::Union(_)
            | ItemKind::Type { .. }
            | ItemKind::ExternCrate { .. }
            | ItemKind::Foreign(_)
            | ItemKind::Unread => {}
        }
    }

    fn block(&mut self, id: BlockId, fate: Fate) -> Known {
        let block = &self.code[id];
        block.items.iter().for_each(|item| self.item(item));
        let mut result = Plain;
        for statement in &block.statements {
            match statement {
                Statement::Let {
                    pat,
                    ty,
                    value,
                    other,
                } => self.binding(*pat, *ty, *value, *other),
                Statement::Expr { code, end } => match end {
                    StatementEnd::Value => result = self.expr(*code, fate),
                    // It is `()`
                    StatementEnd::Block => {
                        self.expr(*code, Unit);
                    }
                    StatementEnd::Semicolon => {
                        self.expr(*code, Ends);
                    }
                },
                Statement::Macro(_) => {}
            }
        }
        result
    }

    fn binding(
        &mut self,
        pat: PatId,
        ty: Option<TypeRefId>,
        value: Option<ExprId>,
        other: Option<ExprId>,
    ) {
        let mut known = ty.map(|ty| self.type_known(ty));
        if let Some(value) = value {
            // `let x = y` moves what another name answers for. `let _ = y` too leaves it where it is.
            let is_known = known.is_some_and(|known| known != Other);
            let own = self.expr(value, if is_known { Moved } else { Ends });
            if ty.is_some_and(|ty| self.may_be_reference(ty)) {
                self.adjusted(value, own);
            }
            if ty.is_none() {
                known = Some(own);
            }
        }
        if let Some(other) = other {
            self.expr(other, Ends);
        }
        self.pattern(pat, known.unwrap_or(Other));
    }

    // ---- Values ----

    /// A value that this code made, and nobody takes.
    fn made(&mut self, known: Known, fate: Fate, id: ExprId, what: &str) -> Known {
        if known == Other && matches!(fate, Ends | Place) {
            self.gap_at(Reason::Drop, what, id);
        }
        known
    }

    /// The compiler can change a value on its way to a place whose type is a reference: `&String` to `&str` runs `deref`.
    fn adjusted(&mut self, id: ExprId, known: Known) {
        let is_settled = match &self.code[self.behind(id)] {
            // The parts of a list are asked for themselves.
            Expr::Literal(_)
            | Expr::Closure(_)
            | Expr::Tuple(_)
            | Expr::Array(_)
            | Expr::Repeat { .. }
            | Expr::Range { .. }
            | Expr::Break { .. }
            | Expr::Continue { .. }
            | Expr::Loop { .. }
            | Expr::While { .. }
            | Expr::For(_)
            | Expr::Struct { .. } => true,
            Expr::Ref {
                is_raw: false, of, ..
            } => {
                matches!(
                    &self.code[self.behind(*of)],
                    Expr::Literal(_) | Expr::Array(_)
                )
            }
            _ => false,
        };
        // `&u8` and numbers have no `Deref` of ours.
        if !is_settled && !matches!(known, Number | NumberRef | Plain) {
            self.gap_at(Reason::Coercion, "a reference that is passed on", id);
        }
    }

    /// Several values go to one place, and one of them is taken. rustc converts each to the type of the others, with or without a
    /// written type, and also an earlier one when a later one is read (`CoerceMany` in `rustc_hir_typeck/src/coercion.rs`).
    fn meet(&mut self, values: &[(ExprId, Known)], fate: Fate) -> Known {
        // If one is surely no reference, the place has no type that a `Deref` leads to.
        let is_value = values.iter().any(|(id, known)| self.is_value(*id, *known));
        if self.is_asked_here(fate) && values.len() > 1 && !is_value {
            for (id, known) in values {
                self.adjusted(*id, *known);
            }
        }
        let known = values.iter().map(|(_, known)| *known);
        known.reduce(joined).unwrap_or(Plain)
    }

    /// Whether nobody has asked yet if a value is converted. What is returned was asked for itself.
    fn is_asked_here(&self, fate: Fate) -> bool {
        fate != Unit && !(fate == Returned && self.returns_reference)
    }

    /// Whether it is surely a value of its own, and no reference.
    fn is_value(&self, id: ExprId, known: Known) -> bool {
        known == Number
            || matches!(
                &self.code[self.behind(id)],
                Expr::Tuple(_)
                    | Expr::Array(_)
                    | Expr::Repeat { .. }
                    | Expr::Range { .. }
                    | Expr::Struct { .. }
                    | Expr::Closure(_)
            )
    }

    /// What a macro call stands for.
    fn behind(&self, id: ExprId) -> ExprId {
        match &self.code[id] {
            Expr::Macro(call) => match self.code[*call].made {
                Expanded::Expr(made) => self.behind(made),
                _ => id,
            },
            _ => id,
        }
    }

    fn expr(&mut self, id: ExprId, fate: Fate) -> Known {
        let known = self.bare(id, fate);
        self.known.insert(id, known);
        // These hand on what is in them, which was asked for itself.
        let is_way = match &self.code[id] {
            Expr::Block(kind, _) => match kind {
                BlockKind::Plain | BlockKind::Labeled(_) | BlockKind::Unsafe => true,
                BlockKind::Async { .. } | BlockKind::Const | BlockKind::Try => false,
            },
            Expr::If { .. } | Expr::Match { .. } | Expr::Return(_) => true,
            Expr::Macro(call) => matches!(self.code[*call].made, Expanded::Expr(_)),
            _ => false,
        };
        if fate == Returned && self.returns_reference && !is_way {
            self.adjusted(id, known);
        }
        known
    }

    fn all(&mut self, ids: &[ExprId], fate: Fate) -> Vec<Known> {
        ids.iter().map(|id| self.expr(*id, fate)).collect()
    }

    fn bare(&mut self, id: ExprId, fate: Fate) -> Known {
        let code = self.code;
        match &code[id] {
            Expr::Literal(literal) => match literal {
                Literal::Text(_) => NumberRef,
                Literal::CText | Literal::Bytes(_) => Reference,
                Literal::Byte(_)
                | Literal::Char(_)
                | Literal::Int { .. }
                | Literal::Float { .. }
                | Literal::Bool(_) => Number,
                Literal::Built(BuiltValue::Number | BuiltValue::Flag) => Number,
                Literal::Built(BuiltValue::Text) => NumberRef,
                Literal::Built(BuiltValue::MaybeText) => Plain,
                Literal::Built(BuiltValue::Bytes) => Reference,
                Literal::Unread => Other,
            },
            Expr::Path(path) => self.name(id, *path, fate),
            Expr::Block(kind, block) => match kind {
                BlockKind::Plain | BlockKind::Unsafe => self.block(*block, fate),
                BlockKind::Labeled(label) => {
                    self.labels.push((code.text(*label), None));
                    let end = self.block(*block, fate);
                    let (_, given) = self.labels.pop().expect("it was put there above");
                    let Some(given) = given else {
                        return end;
                    };
                    // Each `break` was asked for itself.
                    if self.is_asked_here(fate) {
                        self.adjusted(id, end);
                    }
                    self.made(given, fate, id, "the value of a block");
                    joined(given, end)
                }
                BlockKind::Const => {
                    self.block(*block, Moved);
                    self.made(Other, fate, id, "the value of a const")
                }
                BlockKind::Async { .. } => {
                    let returns = std::mem::replace(&mut self.returns_reference, true);
                    self.block(*block, Returned);
                    self.returns_reference = returns;
                    self.made(Other, fate, id, "a future")
                }
                BlockKind::Try => {
                    self.block(*block, Moved);
                    self.gap_at(Reason::Unread, "syntax that is not known", id);
                    Other
                }
            },
            Expr::If {
                condition,
                then,
                other,
            } => {
                self.expr(*condition, Moved);
                match other {
                    Some(other) => {
                        let arms = [*then, *other].map(|arm| (arm, self.expr(arm, fate)));
                        self.meet(&arms, fate)
                    }
                    None => {
                        self.expr(*then, Unit);
                        Plain
                    }
                }
            }
            Expr::Let { pat, value } => {
                let of = self.expr(*value, Place);
                self.pattern(*pat, of);
                Number
            }
            Expr::Loop { body, .. } => {
                self.expr(*body, Unit);
                self.made(Other, fate, id, "the value of a loop")
            }
            Expr::While {
                condition, body, ..
            } => {
                self.expr(*condition, Moved);
                self.expr(*body, Unit);
                Plain
            }
            Expr::For(own) => {
                let own = code[*own];
                self.expr(own.over, Moved);
                let item = if self.is_number_range(own.over) {
                    Number
                } else {
                    let inside = self.tree.sites.exprs[&id];
                    self.gap(Reason::Drop, "the iterator", code.sign(id), inside);
                    Other
                };
                self.pattern(own.pat, item);
                self.expr(own.body, Unit);
                Plain
            }
            Expr::Match { of, arms } => {
                let of = self.expr(*of, Place);
                let mut values = Vec::new();
                for arm in arms {
                    self.pattern(arm.pat, of);
                    self.all(arm.guard.as_slice(), Moved);
                    values.push((arm.body, self.expr(arm.body, fate)));
                }
                self.meet(&values, fate)
            }
            Expr::Call(call) => {
                let call = &code[*call];
                let is_name = matches!(&code[call.callee], Expr::Path(path) if self.tree.local(*path).is_none());
                let mut signature = None;
                if is_name {
                    let start = bytes(code.whole(call.callee)).start;
                    signature = self.around.callee(start);
                } else {
                    self.expr(call.callee, Place);
                }
                // `T::go(&x)` has `self` as an argument.
                let params = signature.as_ref().map_or(0, |own| own.params.len());
                let before = call.args.len().saturating_sub(params);
                for (number, value) in call.args.iter().enumerate() {
                    let known = self.expr(*value, Moved);
                    // Who is not known can have any parameters. That is a part of the gap for the call.
                    let may_change = signature.as_ref().is_some_and(|own| {
                        let number = number.checked_sub(before);
                        number
                            .and_then(|number| own.params.get(number).copied())
                            .unwrap_or(true)
                    });
                    if may_change {
                        self.adjusted(*value, known);
                    }
                }
                let known = signature.and_then(|own| own.result).unwrap_or(Other);
                self.made(known, fate, id, "the result of a call")
            }
            Expr::MethodCall(call) => {
                let call = &code[*call];
                self.expr(call.of, Place);
                self.all(&call.args, Moved);
                self.made(Other, fate, id, "the result of a call")
            }
            Expr::Operator(own) => self.operator(id, code[*own], fate),
            Expr::Lazy(_, left, right) => {
                self.all(&[*left, *right], Moved);
                Number
            }
            Expr::Struct { path, fields, rest } => {
                let start = bytes(code.place_of(*path)).start;
                for (name, value) in fields {
                    let known = self.expr(*value, Moved);
                    let name = code.text(*name);
                    let is_number = name.starts_with(|sign: char| sign.is_ascii_digit());
                    if !is_number && self.around.may_change(start, name) {
                        self.adjusted(*value, known);
                    }
                }
                self.all(rest.as_slice(), Ends);
                self.made(Other, fate, id, "a new value")
            }
            Expr::Field { of, .. } => match self.field_of_self(id) {
                Some(known) => {
                    self.known.insert(*of, Other);
                    known
                }
                None => {
                    self.expr(*of, Place);
                    Other
                }
            },
            Expr::Assign { to, value } => {
                let new = self.expr(*value, Moved);
                let old = match &code[*to] {
                    Expr::Underscore => new,
                    _ => self.expr(*to, Place),
                };
                if new == Other && old == Other {
                    self.gap_at(Reason::Drop, "the old value", *to);
                }
                if !matches!(old, Number | Plain) {
                    self.adjusted(*value, new);
                }
                Plain
            }
            Expr::Ref { of, is_raw, .. } => match (self.expr(*of, Place), is_raw) {
                (_, true) => Plain,
                (Number, false) => NumberRef,
                _ => Reference,
            },
            Expr::Cast { of, to } => {
                let known = self.expr(*of, Moved);
                if self.may_be_reference(*to) {
                    self.adjusted(*of, known);
                }
                self.type_known(*to)
            }
            Expr::Closure(own) => {
                // It owns what it takes with it.
                self.made(plain_if(!own.is_move), fate, id, "a closure");
                let inside = Inside {
                    closure: Some(id),
                    is_const: false,
                };
                let returns = own.output.is_none_or(|ty| self.may_be_reference(ty));
                let before = std::mem::replace(&mut self.returns_reference, returns);
                for param in &own.params {
                    let known = param.ty.map_or(Other, |ty| self.type_known(ty));
                    if known == Other {
                        let place = code.place_of(param.pat);
                        self.gap(Reason::Drop, "a parameter", place, inside);
                    }
                    self.pattern(param.pat, known);
                }
                self.expr(own.body, Returned);
                self.returns_reference = before;
                Other
            }
            Expr::Tuple(parts) | Expr::Array(parts) => {
                let mut is_plain = true;
                for value in parts {
                    let known = self.expr(*value, Moved);
                    self.adjusted(*value, known);
                    is_plain &= known != Other;
                }
                let what = match &code[id] {
                    Expr::Tuple(_) => "a tuple",
                    _ => "an array",
                };
                self.made(plain_if(is_plain), fate, id, what)
            }
            Expr::Repeat { value, len } => {
                let known = self.expr(*value, Moved);
                self.adjusted(*value, known);
                self.expr(*len, Moved);
                self.made(plain_if(known != Other), fate, id, "an array")
            }
            Expr::Range { start, end, .. } => {
                let ends: Vec<_> = [start, end].into_iter().flatten().copied().collect();
                let known = self.all(&ends, Moved);
                for (end, known) in ends.iter().zip(&known) {
                    self.adjusted(*end, *known);
                }
                self.made(plain_if(!known.contains(&Other)), fate, id, "a range")
            }
            Expr::Return(value) => {
                self.all(value.as_slice(), Returned);
                Plain
            }
            Expr::Break { label, value } => {
                for value in value {
                    let known = self.expr(*value, Moved);
                    self.adjusted(*value, known);
                    let label = label.map(|label| code.text(label));
                    // A label of a macro is not that of the caller, also with the same text. Which one is meant is not known
                    // here, so it counts for each.
                    let labels = self.labels.iter_mut();
                    for (_, given) in labels.filter(|(own, _)| Some(*own) == label) {
                        *given = Some(given.map_or(known, |before| joined(before, known)));
                    }
                }
                Plain
            }
            Expr::Yield(value) => {
                self.all(value.as_slice(), Moved);
                self.gap_at(Reason::Unread, "syntax that is not known", id);
                Other
            }
            Expr::Macro(call) => match code[*call].made {
                Expanded::Expr(made) => self.expr(made, fate),
                Expanded::Statements => Plain,
                // The gap for the call says all.
                Expanded::Not(_) => Other,
                Expanded::Pat(_) | Expanded::Type(_) => {
                    unreachable!("a macro call in the place of a value makes a value")
                }
            },
            Expr::Continue { .. } | Expr::Underscore => Plain,
            Expr::Unread => Other,
        }
    }

    fn name(&mut self, id: ExprId, path: PathId, fate: Fate) -> Known {
        if let Some(local) = self.tree.local(path) {
            // A name that a pattern of this reader did not come to has no value yet.
            return self.locals.get(&local).map_or(Other, |one| one.0);
        }
        let value = self.around.value(bytes(self.code.whole(id)).start);
        let known = value
            .as_ref()
            .map(|value| value.known)
            .or_else(|| self.limit(path));
        // `GUARD.x` and `let _ = GUARD;` make a value of the const, which is dropped. That of a static stays.
        let is_static = value.is_some_and(|value| value.is_static);
        let known = known.unwrap_or(Other);
        match (is_static, fate) {
            (true, _) => known,
            (false, Place) => self.made(known, Ends, id, "the value of a name"),
            (false, _) => self.made(known, fate, id, "the value of a name"),
        }
    }

    /// `u8::MAX`
    fn limit(&self, path: PathId) -> Option<Known> {
        let own = &self.code[path];
        let (PathStart::Names, [of, rest @ ..]) = (own.start, &own.names[..]) else {
            return None;
        };
        let of = self.code.text(*of);
        let is_number = NUMBERS.contains(&of) && !self.names.taken.contains(of);
        let mut rest = rest.iter().map(|name| self.code.text(*name));
        let is_limit = rest.len() > 0 && rest.all(|name| !name.contains(char::is_lowercase));
        (is_number && is_limit).then_some(Number)
    }

    fn field_of_self(&self, id: ExprId) -> Option<Known> {
        let Expr::Field { of, name } = &self.code[id] else {
            return None;
        };
        let name = self.code.text(*name);
        let is_own = match &self.code[*of] {
            Expr::Path(path) => self.own_self.is_some() && self.tree.local(*path) == self.own_self,
            _ => false,
        };
        let is_number = name.starts_with(|sign: char| sign.is_ascii_digit());
        (is_own && !is_number)
            .then(|| self.around.field_of_self(name))
            .flatten()
    }

    fn operator(&mut self, id: ExprId, own: Operator, fate: Fate) -> Known {
        let what = "the result of an operator";
        match own.kind {
            OperatorKind::Deref => match self.expr(own.of, Place) {
                NumberRef => Number,
                _ => Other,
            },
            OperatorKind::Not | OperatorKind::Neg => match self.expr(own.of, Moved) {
                Number => Number,
                _ => self.made(Other, fate, id, what),
            },
            OperatorKind::Index => {
                self.expr(own.of, Place);
                self.all(own.other.as_slice(), Moved);
                Other
            }
            OperatorKind::Try => {
                self.expr(own.of, Moved);
                self.made(Other, fate, id, "the result of `?`")
            }
            OperatorKind::Await => {
                self.expr(own.of, Moved);
                self.made(Other, fate, id, "the result of `.await`")
            }
            OperatorKind::Equal(_) | OperatorKind::Order(_) => {
                self.expr(own.of, Place);
                self.all(own.other.as_slice(), Place);
                Number
            }
            OperatorKind::MathAssign(_) => {
                self.expr(own.of, Place);
                self.all(own.other.as_slice(), Moved);
                Plain
            }
            OperatorKind::Math(_) => {
                self.expr(own.of, Moved);
                self.all(own.other.as_slice(), Moved);
                let known = if self.is_built_in(own) { Number } else { Other };
                self.made(known, fate, id, what)
            }
        }
    }

    /// The operator between two values of the language runs nothing.
    fn is_built_in(&self, own: Operator) -> bool {
        let known = |id: ExprId| self.known_of(id);
        own.other
            .is_some_and(|other| known(own.of) == Number && known(other) == Number)
    }

    fn is_number_range(&self, id: ExprId) -> bool {
        let is_number = |end: ExprId| match &self.code[end] {
            Expr::Literal(value) => matches!(value, Literal::Int { .. }),
            Expr::Path(path) => {
                let local = self.tree.local(*path);
                local
                    .is_some_and(|local| self.locals.get(&local).is_some_and(|one| one.0 == Number))
            }
            _ => false,
        };
        match &self.code[id] {
            Expr::Range { start, end, .. } => {
                start.is_some_and(is_number) && end.is_none_or(is_number)
            }
            _ => false,
        }
    }

    // ---- The sites ----

    fn sites(&mut self) {
        for site in &self.tree.sites.all {
            let code = self.code;
            let (place, inside) = (site.place, site.around);
            let mut gap = |reason, name: &str| {
                self.gap(reason, name, place, inside);
            };
            match site.what {
                SiteKind::Name { path, call, .. } => {
                    let name = self.written_of(path);
                    let is_call = call.is_some();
                    self.push(Seen::Path { name, is_call }, code.place_of(path), inside);
                }
                SiteKind::Value(call) => {
                    let name = match &code[code[call].callee] {
                        Expr::Path(path) => self.written_of(*path),
                        Expr::Field { name, .. } => {
                            let name = code.text(*name);
                            let is_number = name.starts_with(|sign: char| sign.is_ascii_digit());
                            if is_number {
                                String::new()
                            } else {
                                name.to_string()
                            }
                        }
                        _ => String::new(),
                    };
                    self.gap(Reason::FunctionValue, name, place, inside);
                }
                SiteKind::Method(call) => {
                    let own = &code[call];
                    let is_dyn = match &code[own.of] {
                        Expr::Path(path) => {
                            let local = self.tree.local(*path);
                            local
                                .and_then(|local| self.locals.get(&local))
                                .is_some_and(|one| one.1)
                        }
                        _ => false,
                    };
                    let reason = if is_dyn { Reason::Dyn } else { Reason::Method };
                    self.gap(reason, code.text(own.name), place, inside);
                }
                SiteKind::Operator(id) => self.operator_site(id, place, inside),
                SiteKind::Field(id) => {
                    if self.field_of_self(id).is_none()
                        && let Expr::Field { name, .. } = &code[id]
                    {
                        let name = format!(".{}", code.text(*name));
                        self.gap(Reason::Deref, name, place, inside);
                    }
                }
                SiteKind::For(id) => {
                    // The one iterator that can be named without types.
                    if self.is_number_range(code[id].over) {
                        let name = "std::ops::Range::next".to_string();
                        self.push(
                            Seen::Path {
                                name,
                                is_call: true,
                            },
                            place,
                            inside,
                        );
                    } else {
                        self.gap(Reason::ForLoop, "for", place, inside);
                    }
                }
                SiteKind::Macro(call) => {
                    let name = self.written_of(code[call].path);
                    self.gap(Reason::CodeMacro, name, place, inside);
                }
                SiteKind::Derive(path) => {
                    let name = self.written_of(path);
                    self.gap(Reason::CodeMacro, name, place, inside);
                }
                SiteKind::Unsafe => gap(Reason::Unsafe, "unsafe"),
                SiteKind::GlobImport(block, number) => {
                    let import = &code[block].imports[number];
                    let names = import.path.iter().map(|name| code.text(*name));
                    let path = names.map(|name| format!("{name}::")).collect();
                    self.push(Seen::GlobImport(path), place, inside);
                }
                SiteKind::Attribute(number) => {
                    // A derive is a site of its own.
                    const HARMLESS: [&str; 12] = [
                        "cfg", "cfg_attr", "allow", "expect", "warn", "deny", "forbid", "doc",
                        "derive", "inline", "rustfmt", "must_use",
                    ];
                    let attribute = &code.attributes[number];
                    let path = &attribute.path;
                    let first = path.split("::").next().unwrap_or_default();
                    if attribute.is_open || !HARMLESS.contains(&first) && first != "clippy" {
                        gap(Reason::AttributeMacro, path);
                    }
                }
                SiteKind::LeftOut(number) => {
                    let conditions = &code.left_out[number].conditions;
                    if conditions.iter().all(|one| can_have(one, self.names)) {
                        let name = conditions.join(", ");
                        self.gap(Reason::LeftOut, name, place, inside);
                    }
                }
                SiteKind::InOneBuild => gap(Reason::LeftOut, "code that one of two builds has"),
                SiteKind::Unread => gap(Reason::Unread, "syntax that is not known"),
            }
        }
    }

    fn written_of(&self, path: PathId) -> String {
        if let Some(name) = self.tree.written.get(&path) {
            return name.clone();
        }
        let own = &self.code[path];
        let names = own.names.iter().map(|name| self.code.text(*name));
        let names = names.collect::<Vec<_>>().join("::");
        match own.start {
            PathStart::Colons => format!("::{names}"),
            _ => names,
        }
    }

    fn operator_site(&mut self, id: OperatorId, place: BodyPlace, inside: Inside) {
        let own = self.code[id];
        let of = self.known_of(own.of);
        let is_built_in = self.is_built_in(own);
        let (reason, name) = match own.kind {
            OperatorKind::Deref => match of {
                NumberRef | Reference => return,
                _ => (Reason::Deref, "*"),
            },
            OperatorKind::Not if of == Number => return,
            OperatorKind::Neg if of == Number => return self.push(Seen::Panic, place, inside),
            OperatorKind::Not => (Reason::Operator, "!"),
            OperatorKind::Neg => (Reason::Operator, "-"),
            OperatorKind::Index => (Reason::Operator, "[]"),
            OperatorKind::Try => (Reason::Question, "?"),
            OperatorKind::Await => (Reason::Await, ".await"),
            OperatorKind::Equal(_) | OperatorKind::Order(_) if is_built_in => return,
            OperatorKind::Equal(_) | OperatorKind::Order(_)
                if of == NumberRef && own.other.map(|id| self.known_of(id)) == Some(NumberRef) =>
            {
                // `std` has the code for `&u8` and `&str`.
                let name = "std::cmp::PartialOrd".to_string();
                return self.push(
                    Seen::Path {
                        name,
                        is_call: true,
                    },
                    place,
                    inside,
                );
            }
            OperatorKind::Math(MathOp::BitXor | MathOp::BitAnd | MathOp::BitOr)
            | OperatorKind::MathAssign(MathOp::BitXor | MathOp::BitAnd | MathOp::BitOr)
                if is_built_in =>
            {
                return;
            }
            OperatorKind::Math(_) | OperatorKind::MathAssign(_) if is_built_in => {
                return self.push(Seen::Panic, place, inside);
            }
            kind => (Reason::Operator, sign_of(kind)),
        };
        self.gap(reason, name, place, inside);
    }
}

/// What is known of a value that is one of two. Both are of one type or become it, so what is known of one counts: of a `!`
/// (`Plain`) and a reference, that it is a reference. Of two references only that. Of what cannot meet in one place, nothing.
fn joined(one: Known, other: Known) -> Known {
    match (one, other) {
        _ if one == other => one,
        (Other, _) | (_, Other) => Other,
        (Plain, known) | (known, Plain) => known,
        (Reference, NumberRef) | (NumberRef, Reference) => Reference,
        _ => Other,
    }
}

/// As it is written.
fn sign_of(kind: OperatorKind) -> &'static str {
    use MathOp::*;
    use OrderOp::*;
    match kind {
        OperatorKind::Deref => "*",
        OperatorKind::Not => "!",
        OperatorKind::Neg => "-",
        OperatorKind::Index => "[]",
        OperatorKind::Try => "?",
        OperatorKind::Await => ".await",
        OperatorKind::Equal(true) => "==",
        OperatorKind::Equal(false) => "!=",
        OperatorKind::Order(Less) => "<",
        OperatorKind::Order(LessEqual) => "<=",
        OperatorKind::Order(Greater) => ">",
        OperatorKind::Order(GreaterEqual) => ">=",
        OperatorKind::Math(Add) => "+",
        OperatorKind::Math(Sub) => "-",
        OperatorKind::Math(Mul) => "*",
        OperatorKind::Math(Div) => "/",
        OperatorKind::Math(Rem) => "%",
        OperatorKind::Math(BitXor) => "^",
        OperatorKind::Math(BitAnd) => "&",
        OperatorKind::Math(BitOr) => "|",
        OperatorKind::Math(Shl) => "<<",
        OperatorKind::Math(Shr) => ">>",
        OperatorKind::MathAssign(Add) => "+=",
        OperatorKind::MathAssign(Sub) => "-=",
        OperatorKind::MathAssign(Mul) => "*=",
        OperatorKind::MathAssign(Div) => "/=",
        OperatorKind::MathAssign(Rem) => "%=",
        OperatorKind::MathAssign(BitXor) => "^=",
        OperatorKind::MathAssign(BitAnd) => "&=",
        OperatorKind::MathAssign(BitOr) => "|=",
        OperatorKind::MathAssign(Shl) => "<<=",
        OperatorKind::MathAssign(Shr) => ">>=",
    }
}
