//! Where in the code of one owner something can run.
//!
//! This says only that something can run there. What it is depends on names, which the uses have, and on types. The values
//! that are dropped are in [`super::dropped`], and what the compiler puts in to convert a value comes with its type.
//!
//! Each `match` names every kind of part, so that a new one cannot be forgotten, and [`Walk::check`] looks whether each part
//! was visited.

use std::collections::{HashMap, HashSet};

use super::*;
use crate::parser::code::{
    Arg, Args, Block, BlockId, BlockKind, Brings, CallId, Expanded, Expr, ExprId, ForId, Function,
    Item, ItemKind, MacroCallId, MethodCallId, OperatorId, Param, Part, Pat, PatId, PathStart,
    Root, Statement, TypeRef, TypeRefId,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Site {
    pub what: SiteKind,
    pub place: BodyPlace,
    pub around: Around,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiteKind {
    /// A path that is no local name. `number`: its use, or `None` if it has none, so that nothing is known of it.
    Name {
        path: PathId,
        number: Option<usize>,
        call: Option<CallId>,
    },
    /// A call of what a value holds.
    Value(CallId),
    Method(MethodCallId),
    Operator(OperatorId),
    /// `x.name`, which can go through a `Deref`.
    Field(ExprId),
    For(ForId),
    /// It is not expanded, so it can do anything.
    Macro(MacroCallId),
    /// It adds an impl that is not known.
    Derive(PathId),
    /// The start of a block or of the code of a function.
    Unsafe,
    /// The number of the import in the block. Which names it brings can be unknown.
    GlobImport(BlockId, usize),
    /// By its number in [`Code::attributes`].
    Attribute(usize),
    /// By its number in [`Code::left_out`].
    LeftOut(usize),
    /// Under a `cfg` that holds in one of two builds. See [`Code::in_one`].
    InOneBuild,
    /// Syntax that is not read.
    Unread,
}

/// What a part of the code stands in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Around {
    /// The innermost closure.
    pub closure: Option<ExprId>,
    /// The compiler runs it, and not the program: the value of a const, the length of an array.
    pub is_const: bool,
}

#[derive(Debug, Default)]
pub struct Sites {
    pub all: Vec<Site>,
    /// Each expression of the code.
    pub exprs: HashMap<ExprId, Around>,
    /// An outer one comes before those in it.
    pub closures: Vec<ExprId>,
}

impl BodyReport<'_> {
    /// # Errors
    /// If the walk did not come to some part of the code. That is a fault of ploke.
    pub fn sites(&self) -> Result<Sites, SynParserError> {
        let mut walk = Walk {
            report: self,
            code: self.code,
            around: Around {
                closure: None,
                is_const: match self.owner {
                    BodyOwnerId::Const(_) | BodyOwnerId::AssocConst(_) | BodyOwnerId::Static(_) => {
                        true
                    }
                    BodyOwnerId::Function(_) | BodyOwnerId::Method(_) | BodyOwnerId::Macro(_) => {
                        false
                    }
                },
            },
            found: Sites::default(),
            seen: Seen::default(),
        };
        walk.params(&self.code.params);
        match self.code.root {
            Root::Code(id) | Root::ItemsInGraph(id) => walk.expr(id),
            Root::Unread => walk.add(SiteKind::Unread, BodyPlace { start: 0, end: 0 }),
        }
        walk.check()?;
        walk.without_expr();
        Ok(walk.found)
    }
}

/// The parts that the walk came to, without expressions.
#[derive(Default)]
struct Seen {
    pats: HashSet<PatId>,
    types: HashSet<TypeRefId>,
    paths: HashSet<PathId>,
    blocks: HashSet<BlockId>,
    macros: HashSet<MacroCallId>,
}

struct Walk<'w, 'g> {
    report: &'w BodyReport<'g>,
    code: &'g Code,
    around: Around,
    found: Sites,
    seen: Seen,
}

impl Walk<'_, '_> {
    fn add(&mut self, what: SiteKind, place: BodyPlace) {
        self.found.all.push(Site {
            what,
            place,
            around: self.around,
        });
    }

    fn within(&mut self, around: Around, read: impl FnOnce(&mut Self)) {
        let before = std::mem::replace(&mut self.around, around);
        read(self);
        self.around = before;
    }

    /// What the compiler runs.
    fn in_const(&mut self, read: impl FnOnce(&mut Self)) {
        let is_const = true;
        self.within(
            Around {
                is_const,
                ..self.around
            },
            read,
        );
    }

    fn all<T: Copy>(&mut self, parts: &[T], mut read: impl FnMut(&mut Self, T)) {
        parts.iter().for_each(|part| read(self, *part));
    }

    /// Whether all parts of the tree were visited.
    fn check(&self) -> Result<(), SynParserError> {
        fn missing<'a, I: Part + Copy + Ord + std::fmt::Debug, T: 'a>(
            mut all: impl Iterator<Item = (I, T)>,
            is_seen: impl Fn(&I) -> bool,
        ) -> Option<String> {
            all.find(|(id, _)| !is_seen(id))
                .map(|(id, _)| format!("{id:?}"))
        }
        let (code, seen) = (self.code, &self.seen);
        let missing = [
            missing(code.exprs.iter(), |id| self.found.exprs.contains_key(id)),
            missing(code.pats.iter(), |id| seen.pats.contains(id)),
            missing(code.types.iter(), |id| seen.types.contains(id)),
            missing(code.paths.iter(), |id| seen.paths.contains(id)),
            missing(code.blocks.iter(), |id| seen.blocks.contains(id)),
            missing(code.macro_calls.iter(), |id| seen.macros.contains(id)),
        ];
        match missing.into_iter().flatten().next() {
            Some(part) => Err(SynParserError::InternalState(format!(
                "{part} in the code of {:?} is in no other part",
                code.owner
            ))),
            None => Ok(()),
        }
    }

    /// Those that the tree has as a list of places. Each counts for the innermost closure around it, and in code that a macro
    /// has made several can have that place: then it counts for each.
    fn without_expr(&mut self) {
        let code = self.code;
        let attributes = code.attributes.iter().enumerate();
        let attributes = attributes.map(|(at, one)| (SiteKind::Attribute(at), one.place));
        let left_out = code.left_out.iter().enumerate();
        let left_out = left_out.map(|(at, one)| (SiteKind::LeftOut(at), one.place));
        let unread = code.unread.iter().map(|place| (SiteKind::Unread, *place));
        let in_one = code.in_one.iter();
        let in_one = in_one.map(|place| (SiteKind::InOneBuild, *place));
        for (what, place) in attributes.chain(left_out).chain(in_one).chain(unread) {
            for closure in self.found.closures_at(code, place) {
                self.found.all.push(Site {
                    what,
                    place,
                    around: Around {
                        closure,
                        is_const: false,
                    },
                });
            }
        }
    }

    // ---- Names ----

    /// The use of a path that is no local name.
    fn use_of(&self, id: PathId, kind: UseKind) -> Option<usize> {
        let (place, name) = (self.code.place_of(id), self.code[id].names.last());
        let name = name.map(|name| self.code.text(*name));
        let uses = &self.report.uses;
        let first = uses.partition_point(|one| (one.place, one.kind) < (place, kind));
        let mut same = (first..).zip(&uses[first..]);
        let mut same = same
            .by_ref()
            .take_while(|(_, one)| (one.place, one.kind) == (place, kind));
        same.find(|(_, one)| one.path.last().copied() == name)
            .map(|(at, _)| at)
    }

    fn is_local(&self, id: PathId) -> bool {
        let locals = &self.report.locals;
        locals.binary_search_by_key(&id, |one| one.0).is_ok()
    }

    /// The parts of a path, such as the types in it.
    fn path(&mut self, id: PathId) {
        self.seen.paths.insert(id);
        let path = &self.code[id];
        match path.start {
            PathStart::Type(of) | PathStart::Trait { of, .. } => self.ty(of),
            PathStart::Names | PathStart::Colons => {}
        }
        for (_, args) in path.args.iter().flatten() {
            match args {
                Args::Angles(args) => self.args(args),
                Args::Function { params, output, .. } => {
                    self.all(params, Self::ty);
                    self.all(output.as_slice(), Self::ty);
                }
            }
        }
    }

    fn args(&mut self, args: &[Arg]) {
        for arg in args {
            match arg {
                Arg::Type(ty) | Arg::IsType(_, ty) => self.ty(*ty),
                Arg::Const(value) | Arg::IsConst(_, value) => {
                    self.in_const(|walk| walk.expr(*value));
                }
                Arg::Has(_, traits) => self.all(traits, Self::path),
                // In `Code::unread`
                Arg::Unread => {}
            }
        }
    }

    fn ty(&mut self, id: TypeRefId) {
        self.seen.types.insert(id);
        match &self.code[id] {
            TypeRef::Path(path) => self.path(*path),
            TypeRef::Ref { of, .. } | TypeRef::Pointer { of, .. } | TypeRef::Slice(of) => {
                self.ty(*of);
            }
            TypeRef::Tuple(parts) => self.all(parts, Self::ty),
            TypeRef::Array { of, len } => {
                self.ty(*of);
                self.in_const(|walk| walk.expr(*len));
            }
            TypeRef::Function { params, output, .. } => {
                self.all(params, Self::ty);
                self.all(output.as_slice(), Self::ty);
            }
            TypeRef::Dyn(traits) | TypeRef::Impl(traits) => self.all(traits, Self::path),
            TypeRef::Macro(call) => self.macro_call(*call),
            TypeRef::Never | TypeRef::Infer | TypeRef::Unread => {}
        }
    }

    fn macro_call(&mut self, id: MacroCallId) {
        self.seen.macros.insert(id);
        let call = &self.code[id];
        self.path(call.path);
        match call.made {
            Expanded::Expr(made) => self.expr(made),
            Expanded::Pat(made) => self.pat(made),
            Expanded::Type(made) => self.ty(made),
            // The block has them.
            Expanded::Statements => {}
            Expanded::Not(_) => self.add(SiteKind::Macro(id), self.code.place_of(id)),
        }
    }

    /// The compiler compares with the constants in it.
    fn pat(&mut self, id: PatId) {
        self.seen.pats.insert(id);
        match &self.code[id] {
            Pat::Bind { inner, .. } => self.all(inner.as_slice(), Self::pat),
            Pat::Path(path) => self.path(*path),
            Pat::TupleStruct(path, parts) => {
                self.path(*path);
                self.all(parts, Self::pat);
            }
            Pat::Struct(path, fields) => {
                self.path(*path);
                self.all(fields, |walk, (_, part)| walk.pat(part));
            }
            Pat::Tuple(parts) | Pat::Slice(parts) | Pat::Or(parts) => self.all(parts, Self::pat),
            Pat::Ref(inner) => self.pat(*inner),
            Pat::Value(value) => self.constant(*value),
            Pat::Range { start, end, .. } => {
                self.all(start.as_slice(), Self::constant);
                self.all(end.as_slice(), Self::constant);
            }
            Pat::Typed(inner, ty) => {
                self.ty(*ty);
                self.pat(*inner);
            }
            Pat::Macro(call) => self.macro_call(*call),
            Pat::Wild | Pat::Rest | Pat::Unread => {}
        }
    }

    /// A value in a pattern. The use of a name there is one of the kind `Pattern`.
    fn constant(&mut self, id: ExprId) {
        match &self.code[id] {
            Expr::Path(path) => {
                self.found.exprs.insert(id, self.around);
                self.path(*path);
            }
            _ => self.in_const(|walk| walk.expr(id)),
        }
    }

    // ---- Expressions ----

    fn expr(&mut self, id: ExprId) {
        self.found.exprs.insert(id, self.around);
        let code = self.code;
        match &code[id] {
            Expr::Path(path) => {
                self.path(*path);
                if !self.is_local(*path) {
                    let (path, number) = (*path, self.use_of(*path, UseKind::Value));
                    let call = None;
                    self.add(SiteKind::Name { path, number, call }, code.sign(id));
                }
            }
            Expr::Block(kind, block) => match kind {
                BlockKind::Plain
                | BlockKind::Labeled(_)
                | BlockKind::Async { .. }
                | BlockKind::Try => self.block(*block),
                BlockKind::Unsafe => {
                    self.add(SiteKind::Unsafe, code.whole(id));
                    self.block(*block);
                }
                BlockKind::Const => self.in_const(|walk| walk.block(*block)),
            },
            Expr::If {
                condition,
                then,
                other,
            } => {
                self.all(&[*condition, *then], Self::expr);
                self.all(other.as_slice(), Self::expr);
            }
            Expr::Let { pat, value } => {
                self.expr(*value);
                self.pat(*pat);
            }
            Expr::Loop { body, .. } => self.expr(*body),
            Expr::While {
                condition, body, ..
            } => self.all(&[*condition, *body], Self::expr),
            Expr::For(own) => {
                self.add(SiteKind::For(*own), code.sign(id));
                let own = &code[*own];
                self.expr(own.over);
                self.pat(own.pat);
                self.expr(own.body);
            }
            Expr::Match { of, arms } => {
                self.expr(*of);
                for arm in arms {
                    self.pat(arm.pat);
                    self.all(arm.guard.as_slice(), Self::expr);
                    self.expr(arm.body);
                }
            }
            Expr::Call(call) => {
                let own = &code[*call];
                match &code[own.callee] {
                    Expr::Path(path) if !self.is_local(*path) => {
                        self.found.exprs.insert(own.callee, self.around);
                        self.path(*path);
                        let (path, number) = (*path, self.use_of(*path, UseKind::Call));
                        let call = Some(*call);
                        self.add(SiteKind::Name { path, number, call }, code.sign(own.callee));
                    }
                    _ => {
                        self.expr(own.callee);
                        self.add(SiteKind::Value(*call), code.whole(own.callee));
                    }
                }
                self.all(&own.args, Self::expr);
            }
            Expr::MethodCall(call) => {
                self.add(SiteKind::Method(*call), code.sign(id));
                let own = &code[*call];
                self.expr(own.of);
                own.types.iter().for_each(|types| self.args(types));
                self.all(&own.args, Self::expr);
            }
            Expr::Operator(own) => {
                self.add(SiteKind::Operator(*own), code.sign(id));
                self.expr(code[*own].of);
                self.all(code[*own].other.as_slice(), Self::expr);
            }
            Expr::Lazy(_, left, right) => self.all(&[*left, *right], Self::expr),
            Expr::Struct { path, fields, rest } => {
                self.path(*path);
                self.all(fields, |walk, (_, value)| walk.expr(value));
                self.all(rest.as_slice(), Self::expr);
            }
            Expr::Field { of, .. } => {
                self.add(SiteKind::Field(id), code.sign(id));
                self.expr(*of);
            }
            Expr::Ref { of, .. } => self.expr(*of),
            Expr::Assign { to, value } => self.all(&[*to, *value], Self::expr),
            Expr::Cast { of, to } => {
                self.expr(*of);
                self.ty(*to);
            }
            Expr::Closure(own) => {
                self.found.closures.push(id);
                let inside = Around {
                    closure: Some(id),
                    is_const: false,
                };
                self.within(inside, |walk| {
                    walk.params(&own.params);
                    walk.all(own.output.as_slice(), Self::ty);
                    walk.expr(own.body);
                });
            }
            Expr::Tuple(parts) | Expr::Array(parts) => self.all(parts, Self::expr),
            Expr::Repeat { value, len } => {
                self.expr(*value);
                self.in_const(|walk| walk.expr(*len));
            }
            Expr::Range { start, end, .. } => {
                self.all(start.as_slice(), Self::expr);
                self.all(end.as_slice(), Self::expr);
            }
            Expr::Return(value) | Expr::Break { value, .. } | Expr::Yield(value) => {
                self.all(value.as_slice(), Self::expr);
            }
            Expr::Macro(call) => self.macro_call(*call),
            // The last is in `Code::unread`.
            Expr::Literal(_) | Expr::Continue { .. } | Expr::Underscore | Expr::Unread => {}
        }
    }

    fn params(&mut self, params: &[Param]) {
        for param in params {
            self.all(param.ty.as_slice(), Self::ty);
            self.pat(param.pat);
        }
    }

    // ---- Blocks and items ----

    fn block(&mut self, id: BlockId) {
        self.seen.blocks.insert(id);
        let Block {
            items,
            imports,
            statements,
            // Names only
            made_names: _,
            number: _,
        } = &self.code[id];
        for (at, import) in imports.iter().enumerate() {
            match import.brings {
                Brings::All => self.add(SiteKind::GlobImport(id, at), self.code.place_of(id)),
                Brings::Name(_) | Brings::OnlyType(_) | Brings::Nameless => {}
            }
        }
        items.iter().for_each(|item| self.item(item));
        for statement in statements {
            match statement {
                Statement::Let {
                    pat,
                    ty,
                    value,
                    other,
                } => {
                    self.all(ty.as_slice(), Self::ty);
                    self.all(value.as_slice(), Self::expr);
                    self.all(other.as_slice(), Self::expr);
                    self.pat(*pat);
                }
                Statement::Expr { code, .. } => self.expr(*code),
                // Each of its calls is expanded or a site.
                Statement::Macro(_) => {}
            }
        }
    }

    /// An item in the code. It runs only if something names it or its type, and the graph has no node for it, so what it does
    /// counts for the owner.
    fn item(&mut self, item: &Item) {
        let Item {
            name: _,
            derives,
            generics,
            kind,
        } = item;
        for path in derives {
            self.path(*path);
            if self.use_of(*path, UseKind::MacroCall).is_some() {
                self.add(SiteKind::Derive(*path), self.code.place_of(*path));
            }
        }
        for (of, of_trait) in &generics.bounds {
            self.ty(*of);
            self.path(*of_trait);
        }
        self.all(&generics.without_traits, Self::ty);
        let around = Around {
            is_const: false,
            ..self.around
        };
        self.within(around, |walk| match kind {
            ItemKind::Function(Function {
                is_async: _,
                is_unsafe,
                params,
                output,
                body,
            }) => {
                walk.params(params);
                walk.all(output.as_slice(), Self::ty);
                if let Some(body) = body {
                    if *is_unsafe {
                        walk.add(SiteKind::Unsafe, walk.code.sign(*body));
                    }
                    walk.expr(*body);
                }
            }
            ItemKind::Value { ty, value } => {
                walk.ty(*ty);
                walk.in_const(|walk| walk.all(value.as_slice(), Self::expr));
            }
            ItemKind::Struct { fields, .. } | ItemKind::Union(fields) => {
                walk.all(fields, |walk, field| walk.ty(field.ty));
            }
            ItemKind::Enum(variants) => {
                for variant in variants {
                    walk.all(&variant.fields, |walk, field| walk.ty(field.ty));
                    walk.in_const(|walk| walk.all(variant.value.as_slice(), Self::expr));
                }
            }
            ItemKind::Type { ty } => walk.all(ty.as_slice(), Self::ty),
            ItemKind::Trait { above, items } => {
                walk.all(above, Self::path);
                items.iter().for_each(|item| walk.item(item));
            }
            ItemKind::Impl {
                of_trait,
                of,
                items,
            } => {
                walk.all(of_trait.as_slice(), Self::path);
                walk.ty(*of);
                items.iter().for_each(|item| walk.item(item));
            }
            ItemKind::Module(block) => walk.block(*block),
            // A call of a foreign function is a use. The last is in `Code::unread`.
            ItemKind::ExternCrate { .. }
            | ItemKind::Foreign(_)
            | ItemKind::InGraph { .. }
            | ItemKind::Unread => {}
        });
    }
}

impl Sites {
    /// The innermost closures around a place, which are several if a macro has made them, or none.
    pub fn closures_at(&self, code: &Code, place: BodyPlace) -> Vec<Option<ExprId>> {
        let around = self.closures.iter().filter_map(|id| {
            let own = code.whole(*id);
            let is_in = own.start <= place.start && place.end <= own.end;
            is_in.then_some((own.end - own.start, *id))
        });
        let around: Vec<_> = around.collect();
        match around.iter().map(|(size, _)| *size).min() {
            Some(least) => {
                let inner = around.iter().filter(|(size, _)| *size == least);
                inner.map(|(_, id)| Some(*id)).collect()
            }
            None => vec![None],
        }
    }
}
