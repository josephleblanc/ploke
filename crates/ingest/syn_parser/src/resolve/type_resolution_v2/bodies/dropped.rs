//! Which values the code of an owner can drop.
//!
//! rustc works out for each place whether its value was moved away. A rule that is forgotten there would hide a `Drop`, so
//! ploke asks less: each value that the code has can be dropped in it. Where it goes does not matter, and the old value
//! that `x = new` drops has the type of `new`. A part of a value is not listed, as the type of the whole has it.
//!
//! Each `match` names every kind of part, so that a new one cannot be forgotten.

use std::collections::HashSet;

use super::*;
use crate::parser::code::{
    Arg, Args, BlockId, BlockKind, Closure, Expanded, Expr, ExprId, ForId, Item, ItemKind, LocalId,
    Name, OperatorId, OperatorKind, Pat, PatId, PathId, PathStart, Root, Statement, StatementEnd,
    TypeRef, TypeRefId,
};

/// A value that the code has. Its type decides what runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CodeValue {
    /// Of this expression, after what the place that it stands in turns it into.
    Expr(ExprId),
    /// All of a parameter, of the owner or of a closure or function in it. `_: Lamp` is dropped too.
    Param(PatId),
    /// What `into_iter` makes of the value of a `for`.
    Iterator(ForId),
    /// What `next` gives there.
    Element(ForId),
    /// What `into_future` makes of the value before `.await`.
    Future(OperatorId),
}

/// The values of the code of one owner.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodeValues {
    pub kept: Vec<CodeValue>,
    /// What the owner, or a closure or function in it, gives to its caller. It is dropped here only if another drop
    /// panics after it was made. So it counts if anything of `kept` can run code, and else not.
    pub given: Vec<ExprId>,
    /// What each closure and `async` block takes from the code around it. An unexpanded macro call in it can take more.
    pub captures: Vec<(ExprId, Answer<Vec<Captured>, BodyCause>)>,
}

/// A local name of the code around a closure. rustc takes only the part that is used, such as `lamp.bulb`, so its type can
/// say that more is dropped than is, and never less.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Captured {
    pub local: LocalId,
    /// It can be moved into the closure. If not, there is only a reference in it, and nothing to drop.
    pub is_moved: bool,
}

impl BodyReport<'_> {
    /// Without what stands in macro calls that are not expanded, or that `syn` does not read: both are gaps of their own.
    pub fn values(&self) -> CodeValues {
        values_of(self.code, &self.uses)
    }
}

/// `uses` are those of its paths.
pub(super) fn values_of(code: &Code, uses: &[CodeUse<'_>]) -> CodeValues {
    let is_static = |lead: &Lead| matches!(lead.to, LeadTo::Item(BodyTargetId::Static(_)));
    let mut names = HashSet::new();
    for one in uses {
        let is_place = matches!(&one.leads, Answer::All(leads) if !leads.is_empty() && leads.iter().all(is_static));
        if one.kind == UseKind::Value && !is_place {
            names.insert(one.place);
        }
    }
    let mut walk = Walk {
        code,
        names,
        found: CodeValues::default(),
        seen: Seen::default(),
    };
    let params = code.params.iter();
    walk.found.kept = params.map(|own| CodeValue::Param(own.pat)).collect();
    for param in &code.params {
        walk.pat(param.pat);
    }
    match code.root {
        Root::Code(id) | Root::ItemsInGraph(id) => walk.given(id),
        Root::Unread => {}
    }
    walk.found
}

struct Walk<'g> {
    code: &'g Code,
    /// The paths that make a value: consts, functions, variants. Others lead to a local name or a static.
    names: HashSet<BodyPlace>,
    found: CodeValues,
    seen: Seen,
}

/// What was read so far, in the order of the text.
#[derive(Default)]
struct Seen {
    /// The local names that are used.
    used: Vec<(ExprId, Name)>,
    /// Those below a `&`.
    borrowed: HashSet<ExprId>,
    bound: Vec<LocalId>,
    gaps: Vec<BodyCause>,
}

impl Walk<'_> {
    fn keep(&mut self, value: CodeValue) {
        self.found.kept.push(value);
    }

    /// The value of `id` goes to the caller. Of a block or `if` it is that of the last expression in each branch.
    fn given(&mut self, id: ExprId) {
        let code = self.code;
        match &code[id] {
            Expr::Block(kind, block) => match kind {
                BlockKind::Plain | BlockKind::Unsafe | BlockKind::Const => self.block(*block, true),
                BlockKind::Labeled(_) | BlockKind::Async { .. } | BlockKind::Try => {
                    self.value(id, false)
                }
            },
            Expr::If {
                condition,
                then,
                other,
            } => {
                self.expr(*condition);
                self.given(*then);
                other.iter().for_each(|other| self.given(*other));
            }
            Expr::Match { of, arms } => {
                self.expr(*of);
                for arm in arms {
                    self.pat(arm.pat);
                    arm.guard.iter().for_each(|guard| self.expr(*guard));
                    self.given(arm.body);
                }
            }
            Expr::Macro(call) => match code[*call].made {
                Expanded::Expr(made) => self.given(made),
                Expanded::Not(_) => self.seen.gaps.push(BodyCause::MacroCall),
                Expanded::Pat(_) | Expanded::Type(_) | Expanded::Statements => {}
            },
            _ => self.value(id, false),
        }
    }

    fn expr(&mut self, id: ExprId) {
        self.value(id, true);
    }

    fn all(&mut self, ids: &[ExprId]) {
        ids.iter().for_each(|id| self.expr(*id));
    }

    /// Lists the value of `id`, if it has one that is not a part of another, and all values in it.
    fn value(&mut self, id: ExprId, is_kept: bool) {
        let code = self.code;
        let is_value = match &code[id] {
            Expr::Path(path) => {
                self.name(id, *path);
                self.names.contains(&code.place_of(*path))
            }
            Expr::Block(BlockKind::Async { is_move }, block) => {
                self.capturing(id, *is_move, |walk| walk.block(*block, false));
                true
            }
            Expr::Block(_, block) => {
                self.block(*block, false);
                true
            }
            Expr::If {
                condition,
                then,
                other,
            } => {
                self.all(&[*condition, *then]);
                self.all(other.as_slice());
                true
            }
            Expr::Let { pat, value } => {
                self.expr(*value);
                self.pat(*pat);
                false
            }
            // The value is that of a `break`.
            Expr::Loop { body, .. } => {
                self.expr(*body);
                true
            }
            Expr::While {
                condition, body, ..
            } => {
                self.all(&[*condition, *body]);
                false
            }
            Expr::For(of) => {
                let own = &code[*of];
                self.expr(own.over);
                self.keep(CodeValue::Iterator(*of));
                self.keep(CodeValue::Element(*of));
                self.pat(own.pat);
                self.expr(own.body);
                false
            }
            Expr::Match { of, arms } => {
                self.expr(*of);
                for arm in arms {
                    self.pat(arm.pat);
                    self.all(arm.guard.as_slice());
                    self.expr(arm.body);
                }
                true
            }
            Expr::Call(call) => {
                let call = &code[*call];
                match &code[call.callee] {
                    // Its name makes no value that is dropped. All names that one macro call makes have one place, so `names`
                    // can have this place for another name.
                    Expr::Path(path) => self.name(call.callee, *path),
                    _ => self.expr(call.callee),
                }
                self.all(&call.args);
                true
            }
            Expr::MethodCall(call) => {
                let call = &code[*call];
                self.expr(call.of);
                call.types.iter().for_each(|types| self.args(types));
                self.all(&call.args);
                true
            }
            Expr::Operator(of) => {
                let own = &code[*of];
                self.expr(own.of);
                self.all(own.other.as_slice());
                match own.kind {
                    // A place behind a reference, or in the value before it.
                    OperatorKind::Deref | OperatorKind::Index => false,
                    OperatorKind::Await => {
                        self.keep(CodeValue::Future(*of));
                        true
                    }
                    OperatorKind::Not
                    | OperatorKind::Neg
                    | OperatorKind::Try
                    | OperatorKind::Math(_) => true,
                    // They give `()` or `bool`.
                    OperatorKind::MathAssign(_)
                    | OperatorKind::Equal(_)
                    | OperatorKind::Order(_) => false,
                }
            }
            Expr::Lazy(_, left, right) => {
                self.all(&[*left, *right]);
                false
            }
            Expr::Struct { path, fields, rest } => {
                self.path(*path);
                fields.iter().for_each(|(_, value)| self.expr(*value));
                self.all(rest.as_slice());
                true
            }
            Expr::Field { of, .. } => {
                self.expr(*of);
                false
            }
            Expr::Ref { of, .. } => {
                let mut place = *of;
                while let Expr::Field { of, .. } = &code[place] {
                    place = *of;
                }
                self.seen.borrowed.insert(place);
                self.expr(*of);
                false
            }
            Expr::Assign { to, value } => {
                self.all(&[*to, *value]);
                false
            }
            // `x as Box<dyn Shape>` too.
            Expr::Cast { of, to } => {
                self.expr(*of);
                self.ty(*to);
                true
            }
            Expr::Closure(own) => {
                self.capturing(id, own.is_move, |walk| walk.closure(own));
                true
            }
            Expr::Tuple(parts) | Expr::Array(parts) => {
                self.all(parts);
                true
            }
            Expr::Repeat { value, len } => {
                self.all(&[*value, *len]);
                true
            }
            Expr::Range { start, end, .. } => {
                self.all(start.as_slice());
                self.all(end.as_slice());
                true
            }
            Expr::Return(value) => {
                value.iter().for_each(|value| self.given(*value));
                false
            }
            Expr::Break { value, .. } | Expr::Yield(value) => {
                self.all(value.as_slice());
                false
            }
            Expr::Macro(call) => {
                match code[*call].made {
                    Expanded::Expr(made) => self.value(made, is_kept),
                    Expanded::Not(_) => self.seen.gaps.push(BodyCause::MacroCall),
                    Expanded::Pat(_) | Expanded::Type(_) | Expanded::Statements => {}
                }
                false
            }
            Expr::Unread => {
                self.seen.gaps.push(BodyCause::InBody);
                false
            }
            Expr::Literal(_) | Expr::Continue { .. } | Expr::Underscore => false,
        };
        match (is_value, is_kept) {
            (true, true) => self.keep(CodeValue::Expr(id)),
            (true, false) => self.found.given.push(id),
            (false, _) => {}
        }
    }

    fn name(&mut self, id: ExprId, path: PathId) {
        self.path(path);
        if let [name] = &self.code[path].names[..] {
            self.seen.used.push((id, *name));
        }
    }

    /// Notes which local names from before `read` are used in what it reads.
    fn capturing(&mut self, id: ExprId, is_move: bool, read: impl FnOnce(&mut Self)) {
        let (used, bound, gaps) = (
            self.seen.used.len(),
            self.seen.bound.len(),
            self.seen.gaps.len(),
        );
        read(self);
        let mut all: Vec<Captured> = Vec::new();
        for (at, name) in &self.seen.used[used..] {
            let is_moved = is_move || !self.seen.borrowed.contains(at);
            // Of several with this name, one hides the others. All count: the scopes are not looked at here. The text decides, as
            // the name that a macro made can mean the one before its definition.
            let text = self.code.text(*name);
            let around = self.seen.bound[..bound].iter();
            for local in around.filter(|local| self.code.text(self.code[**local].name) == text) {
                match all.iter_mut().find(|own| own.local == *local) {
                    Some(own) => own.is_moved |= is_moved,
                    None => all.push(Captured {
                        local: *local,
                        is_moved,
                    }),
                }
            }
        }
        let mut gaps = self.seen.gaps[gaps..].to_vec();
        gaps.sort_unstable();
        gaps.dedup();
        self.found.captures.push((id, Answer::new(all, gaps)));
    }

    fn closure(&mut self, own: &Closure) {
        for param in &own.params {
            self.keep(CodeValue::Param(param.pat));
            param.ty.iter().for_each(|ty| self.ty(*ty));
            self.pat(param.pat);
        }
        own.output.iter().for_each(|ty| self.ty(*ty));
        self.given(own.body);
    }

    /// `is_given`: its last value goes to the caller.
    fn block(&mut self, id: BlockId, is_given: bool) {
        let block = &self.code[id];
        block.items.iter().for_each(|item| self.item(item));
        for statement in &block.statements {
            match statement {
                Statement::Let {
                    pat,
                    ty,
                    value,
                    other,
                } => {
                    ty.iter().for_each(|ty| self.ty(*ty));
                    self.all(value.as_slice());
                    self.all(other.as_slice());
                    self.pat(*pat);
                }
                // An `if` or `match` before the end has the value `()`, so nothing of it is dropped here
                Statement::Expr {
                    code,
                    end: StatementEnd::Value | StatementEnd::Block,
                } if is_given => self.given(*code),
                Statement::Expr { code, .. } => self.expr(*code),
                Statement::Macro(_) => {}
            }
        }
    }

    fn item(&mut self, item: &Item) {
        match &item.kind {
            ItemKind::Function(own) => {
                for param in &own.params {
                    self.keep(CodeValue::Param(param.pat));
                    self.pat(param.pat);
                }
                own.body.iter().for_each(|body| self.given(*body));
            }
            ItemKind::Value { value, .. } => value.iter().for_each(|value| self.given(*value)),
            ItemKind::Enum(variants) => {
                let values = variants.iter().filter_map(|variant| variant.value);
                values.for_each(|value| self.expr(value));
            }
            ItemKind::Trait { items, .. } | ItemKind::Impl { items, .. } => {
                items.iter().for_each(|item| self.item(item));
            }
            ItemKind::Module(block) => self.block(*block, false),
            ItemKind::Struct { .. }
            | ItemKind::Union(_)
            | ItemKind::Type { .. }
            | ItemKind::ExternCrate { .. }
            | ItemKind::InGraph { .. }
            | ItemKind::Foreign(_)
            | ItemKind::Unread => {}
        }
    }

    /// The constants in a pattern are compared, and `const { .. }` can hold a value.
    fn pat(&mut self, id: PatId) {
        match &self.code[id] {
            Pat::Bind { local, inner, .. } => {
                self.seen.bound.push(*local);
                inner.iter().for_each(|inner| self.pat(*inner));
            }
            Pat::Path(path) => self.path(*path),
            Pat::TupleStruct(path, parts) => {
                self.path(*path);
                parts.iter().for_each(|part| self.pat(*part));
            }
            Pat::Struct(path, fields) => {
                self.path(*path);
                fields.iter().for_each(|(_, part)| self.pat(*part));
            }
            Pat::Tuple(parts) | Pat::Slice(parts) | Pat::Or(parts) => {
                parts.iter().for_each(|part| self.pat(*part));
            }
            Pat::Ref(inner) => self.pat(*inner),
            Pat::Value(value) => self.expr(*value),
            Pat::Range { start, end, .. } => {
                self.all(start.as_slice());
                self.all(end.as_slice());
            }
            Pat::Typed(inner, ty) => {
                self.ty(*ty);
                self.pat(*inner);
            }
            Pat::Macro(call) => match self.code[*call].made {
                Expanded::Pat(made) => self.pat(made),
                Expanded::Expr(_) | Expanded::Type(_) | Expanded::Statements | Expanded::Not(_) => {
                }
            },
            Pat::Wild | Pat::Rest | Pat::Unread => {}
        }
    }

    // ---- Constants in types ----

    fn path(&mut self, id: PathId) {
        let path = &self.code[id];
        match path.start {
            PathStart::Type(of) | PathStart::Trait { of, .. } => self.ty(of),
            PathStart::Names | PathStart::Colons => {}
        }
        for (_, args) in path.args.iter().flatten() {
            match args {
                Args::Angles(args) => self.args(args),
                Args::Function { params, output, .. } => {
                    params.iter().for_each(|ty| self.ty(*ty));
                    output.iter().for_each(|ty| self.ty(*ty));
                }
            }
        }
    }

    fn args(&mut self, args: &[Arg]) {
        for arg in args {
            match arg {
                Arg::Type(ty) | Arg::IsType(_, ty) => self.ty(*ty),
                Arg::Const(value) | Arg::IsConst(_, value) => self.expr(*value),
                Arg::Has(_, traits) => traits.iter().for_each(|path| self.path(*path)),
                Arg::Unread => {}
            }
        }
    }

    fn ty(&mut self, id: TypeRefId) {
        match &self.code[id] {
            TypeRef::Path(path) => self.path(*path),
            TypeRef::Ref { of, .. } | TypeRef::Pointer { of, .. } | TypeRef::Slice(of) => {
                self.ty(*of);
            }
            TypeRef::Tuple(parts) => parts.iter().for_each(|part| self.ty(*part)),
            TypeRef::Array { of, len } => {
                self.ty(*of);
                self.expr(*len);
            }
            TypeRef::Function { params, output, .. } => {
                params.iter().for_each(|ty| self.ty(*ty));
                output.iter().for_each(|ty| self.ty(*ty));
            }
            TypeRef::Dyn(traits) | TypeRef::Impl(traits) => {
                traits.iter().for_each(|path| self.path(*path));
            }
            TypeRef::Macro(call) => match self.code[*call].made {
                Expanded::Type(made) => self.ty(made),
                Expanded::Expr(_) | Expanded::Pat(_) | Expanded::Statements | Expanded::Not(_) => {}
            },
            TypeRef::Never | TypeRef::Infer | TypeRef::Unread => {}
        }
    }
}
