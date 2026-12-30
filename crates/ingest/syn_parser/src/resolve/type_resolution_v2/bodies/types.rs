//! The type of each expression in the code of an owner: `design-inference.md`.
//!
//! So far these are the types that follow from the parts of an expression and from what is written. What only other
//! expressions say, such as the `T` of `Vec::new()`, is an unknown that is never filled. rustc knows its type, and may convert a
//! value because of it. So a type with an unknown decides nothing, and each has its cause ([`TypeGap`]).

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use fxhash::FxHashMap;
use ploke_core::Answer;
use ploke_mbe::BuiltValue;

use super::super::super::impls::{
    Arg, Called, Candidates, CodeSite, Const, Doubt, FieldLookup, Impls, Kind, OpenId, Operation,
    Outcome, Part, Table, Ty, TyAt, TypeKey, Types, ValueType,
};
use super::names::Constructor;
use super::*;
use crate::parser::code::{
    self, Args, Block, BlockId, BlockKind, CallId, Closure, Code, Expanded, Expr, ExprId, Literal,
    LocalId, MacroCallId, MathOp, MethodCallId, Name, NotExpanded, OperatorId, OperatorKind, Param,
    Pat, PatId, PathId, Statement, TypeRef, TypeRefId,
};

type Found<T> = Result<T, SynParserError>;

/// Why the type of an expression, or a part of it, is not known.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum TypeGap {
    /// What the name leads to is not known.
    Name(Box<BodyCause>),
    /// The name can lead to more than one thing.
    Several,
    /// The macro call is not expanded.
    Macro(NotExpanded),
    /// Only other expressions say it: `Vec::new()`, `None`, `let x;`.
    Later,
    /// A number without a suffix, which other expressions decide.
    Number { is_float: bool },
    /// A closure, or a parameter of one.
    Closure,
    /// An `async` block.
    Async,
    /// A function as a value.
    Function,
    /// The function in `glow()`. The call leads to it, and nobody asks for its type.
    Callee,
    /// The call of a value.
    Value,
    /// The arms of an `if` or `match`, or the elements of an array, have different types.
    Join,
    /// Whether the end of the block is reached.
    End,
    /// An item in the code itself, which has no node.
    InCode,
    /// Another package has it.
    Package,
    /// The list of `std` does not say what this gives.
    Std,
    /// What is written is not read yet, such as `fn(u8)` or `impl Shape`.
    Written,
    /// What the lookup of a method or field does not know, in words.
    Doubt(String),
    /// Syntax that is not read.
    Unread,
    /// The code compiles, so ploke has a fault here.
    Missed,
}

impl TypeGap {
    /// A short name, for counting.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Name(cause) => cause.label(),
            Self::Several => "several things",
            Self::Macro(_) => "type of a macro call",
            Self::Later => "type from later code",
            Self::Number { .. } => "number",
            Self::Closure => "closure",
            Self::Async => "async block",
            Self::Function => "function as a value",
            Self::Callee => "function that is called",
            Self::Value => "call of a value",
            Self::Join => "arms of different types",
            Self::End => "end of a block",
            Self::InCode => "item in the body",
            Self::Package => "type of another package",
            Self::Std => "type from std",
            Self::Written => "written type",
            Self::Doubt(_) => "doubt about a type",
            Self::Unread => "code that is not read",
            Self::Missed => "fault in types",
        }
    }

    /// Why nobody knows what the one that is meant gives.
    pub(super) fn of(all: &Candidates) -> Self {
        let Some(outside) = &all.outside else {
            return Self::Several;
        };
        let mut homes = outside.types.iter().chain(&outside.traits);
        match (homes.next(), homes.next()) {
            (Some(path), None) if all.methods.is_empty() => {
                // `str` and `slice` have no path.
                let is_std = matches!(&path[0][..], "std" | "core" | "alloc") || path.len() == 1;
                if is_std { Self::Std } else { Self::Package }
            }
            _ => Self::Several,
        }
    }

    pub(super) fn doubted(impls: &Impls<'_>, doubts: &[Doubt]) -> Self {
        match doubts {
            [] | [Doubt::NothingFits, ..] => Self::Missed,
            [doubt, ..] => Self::Doubt(impls.reason(doubt)),
        }
    }
}

/// The types in the code of one owner.
#[derive(Debug, Clone, Default)]
pub struct CodeTypes {
    /// That of the package, once all its bodies are read.
    table: Arc<Types>,
    /// By the number of the expression.
    exprs: Box<[TyAt]>,
    locals: Box<[TyAt]>,
    /// The cause of each unknown.
    gaps: Vec<TypeGap>,
}

impl CodeTypes {
    pub fn expr(&self, code: &Code, id: ExprId) -> Answer<Ty, &TypeGap> {
        self.answer(self.exprs[code.number_of(id)])
    }

    pub fn local(&self, code: &Code, id: LocalId) -> Answer<Ty, &TypeGap> {
        self.answer(self.locals[code.number_of(id)])
    }

    /// The causes of the unknowns, by their numbers.
    pub(super) fn gaps(&self) -> &[TypeGap] {
        &self.gaps
    }

    fn answer(&self, at: TyAt) -> Answer<Ty, &TypeGap> {
        let mut gaps = Vec::new();
        self.table.each_unknown(at, &mut |number| {
            let gap = match number {
                Some(number) => &self.gaps[number as usize],
                None => &TypeGap::Written,
            };
            if !gaps.contains(&gap) {
                gaps.push(gap);
            }
        });
        Answer::new(self.table.tree(at), gaps)
    }
}

/// Puts the types of all these bodies into one table. Its order is that of the bodies.
pub(super) fn share<'t>(bodies: impl Iterator<Item = &'t mut CodeTypes>) {
    let mut table = Table::default();
    let moved = bodies.map(|own| {
        let mut known = FxHashMap::default();
        for ty in own.exprs.iter_mut().chain(&mut own.locals) {
            *ty = table.take(&own.table, *ty, &mut known);
        }
        own.table = Arc::default();
        own
    });
    let moved: Vec<_> = moved.collect();
    let table = Arc::new(table.closed());
    for own in moved {
        own.table = table.clone();
    }
}

/// What the walk with the scopes found for the types. No later step looks at scopes.
#[derive(Default)]
pub(super) struct Meant<'a> {
    pub(super) values: HashMap<PathId, Result<ValueType, TypeGap>>,
    pub(super) locals: HashMap<PathId, LocalId>,
    /// Paths of struct literals and patterns.
    pub(super) constructors: HashMap<PathId, Result<Constructor, TypeGap>>,
    /// Names in patterns that are constants.
    pub(super) constants: Vec<PatId>,
    pub(super) types: HashMap<TypeRefId, Ty>,
    pub(super) sites: HashMap<BlockId, Rc<CodeSite<'a>>>,
    pub(super) args: HashMap<MethodCallId, Vec<Arg>>,
    /// Code that stands for itself, the owner first.
    pub(super) roots: Vec<CodeStart<'a>>,
}

impl Meant<'_> {
    fn constructor(&self, path: PathId) -> Result<&Constructor, TypeGap> {
        match self.constructors.get(&path) {
            Some(own) => own.as_ref().map_err(TypeGap::clone),
            None => Err(TypeGap::Missed),
        }
    }
}

/// Where a part of the code starts that shares no unknown type with the code around it.
pub(super) struct CodeStart<'a> {
    pub(super) site: Rc<CodeSite<'a>>,
    pub(super) params: Vec<(PatId, Ty)>,
    pub(super) body: ExprId,
    /// What the body has to be. `None` if the place does not say it.
    pub(super) output: Ty,
}

/// What the code around an expression says about its type.
#[derive(Clone, Copy)]
enum Expected {
    Nothing,
    /// The type can be this one.
    Hint(TyAt),
    /// The value is converted to this type.
    Is(TyAt),
}

impl Expected {
    fn is(self) -> Option<TyAt> {
        match self {
            Self::Is(ty) => Some(ty),
            Self::Nothing | Self::Hint(_) => None,
        }
    }

    fn any(self) -> Option<TyAt> {
        match self {
            Self::Is(ty) | Self::Hint(ty) => Some(ty),
            Self::Nothing => None,
        }
    }
}

/// How a pattern takes a value: as it is, or through the `&` that it looked through.
#[derive(Clone, Copy)]
enum Taken {
    Moved,
    Borrowed { is_mut: bool },
}

/// Whether the code goes on after this place.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Ends {
    No,
    Maybe,
    Yes,
}

struct Loop {
    label: Option<String>,
    /// `break` without a label leaves this one.
    is_loop: bool,
    expected: Expected,
    values: Vec<TyAt>,
    /// A macro call in it can have a `break`.
    has_macro: bool,
}

/// What a function or a value takes and gives. Without inputs, these are not known.
struct Callee {
    inputs: Vec<TyAt>,
    output: TyAt,
}

enum Value {
    Is(TyAt),
    Called(Callee),
}

type Fields = Vec<(Option<String>, TyAt)>;

/// Types that the language itself names.
struct Basic {
    unit: TyAt,
    never: TyAt,
    bool: TyAt,
    char: TyAt,
    str: TyAt,
    u8: TyAt,
    u32: TyAt,
    usize: TyAt,
}

impl Basic {
    fn new(table: &mut Table) -> Self {
        Self {
            unit: table.unit(),
            never: table.never(),
            bool: table.builtin("bool"),
            char: table.builtin("char"),
            str: table.builtin("str"),
            u8: table.builtin("u8"),
            u32: table.builtin("u32"),
            usize: table.builtin("usize"),
        }
    }
}

struct Typing<'w, 'a, 'g> {
    impls: &'w Impls<'a>,
    code: &'g Code,
    meant: &'w Meant<'a>,
    site: Rc<CodeSite<'a>>,
    table: Table,
    basic: Basic,
    /// What `return` gives.
    given: TyAt,
    loops: Vec<Loop>,
    ends: Ends,
    exprs: Vec<Option<TyAt>>,
    locals: Vec<Option<TyAt>>,
    methods: Vec<(MethodCallId, Answer<Candidates, Doubt>)>,
    gaps: Vec<TypeGap>,
}

/// The types, and what each `x.name()` means.
pub(super) struct Typed {
    pub(super) types: CodeTypes,
    pub(super) methods: Vec<(MethodCallId, Answer<Candidates, Doubt>)>,
}

pub(super) fn types_in<'a>(impls: &Impls<'a>, code: &Code, meant: &Meant<'a>) -> Found<Typed> {
    let Some(first) = meant.roots.first() else {
        return Ok(Typed {
            types: CodeTypes::default(),
            methods: Vec::new(),
        });
    };
    let mut table = Table::default();
    let basic = Basic::new(&mut table);
    let mut typing = Typing {
        impls,
        code,
        meant,
        site: first.site.clone(),
        given: basic.unit,
        table,
        basic,
        loops: Vec::new(),
        ends: Ends::No,
        exprs: vec![None; code.exprs.len()],
        locals: vec![None; code.locals.len()],
        methods: Vec::new(),
        gaps: Vec::new(),
    };
    for start in &meant.roots {
        typing.start(start)?;
    }
    Ok(typing.finish())
}

fn is_int(name: &str) -> bool {
    let mut letters = name.chars();
    let is_first = letters.next().is_some_and(|own| matches!(own, 'i' | 'u'));
    let rest = letters.as_str();
    is_first && (rest == "size" || rest.parse::<u32>().is_ok())
}

impl<'a, 'g> Typing<'_, 'a, 'g> {
    fn finish(mut self) -> Typed {
        let missed = self.hole(TypeGap::Missed);
        let all = |types: Vec<Option<TyAt>>| {
            let types = types.into_iter().map(|ty| ty.unwrap_or(missed));
            types.collect()
        };
        Typed {
            types: CodeTypes {
                exprs: all(self.exprs),
                locals: all(self.locals),
                table: Arc::new(self.table.closed()),
                gaps: self.gaps,
            },
            methods: self.methods,
        }
    }

    fn start(&mut self, start: &CodeStart<'a>) -> Found<()> {
        let CodeStart {
            site,
            params,
            body,
            output,
        } = start;
        self.site = site.clone();
        self.ends = Ends::No;
        self.loops.clear();
        self.given = self.filled(output, TypeGap::Written);
        for (pat, ty) in params {
            let ty = self.filled(ty, TypeGap::Written);
            self.pat(*pat, ty, Taken::Moved)?;
        }
        self.expr_as(*body, self.given)?;
        Ok(())
    }

    // ---- Types ----

    fn hole(&mut self, gap: TypeGap) -> TyAt {
        self.gaps.push(gap);
        self.table.unknown(self.gaps.len() as u32 - 1)
    }

    /// `ty` with `gap` as the cause of what is open in it without a cause.
    fn filled(&mut self, ty: &Ty, gap: TypeGap) -> TyAt {
        let mut has_open = false;
        ty.each_hole(&mut |hole| has_open |= hole.is_none());
        let own = has_open.then(|| self.hole(gap));
        self.keyed(ty, own)
    }

    /// `own` stands for what is open without a cause.
    fn keyed(&mut self, ty: &Ty, own: Option<TyAt>) -> TyAt {
        let (impls, gaps) = (self.impls, &mut self.gaps);
        self.table.add(ty, &mut |table, id| match (id, own) {
            (Some(OpenId::Code(number)), _) => table.unknown(number),
            (None, Some(own)) => own,
            (id, _) => {
                gaps.push(match id {
                    Some(_) => TypeGap::doubted(impls, &[Doubt::Type(id)]),
                    None => TypeGap::Written,
                });
                table.unknown(gaps.len() as u32 - 1)
            }
        })
    }

    /// The unknown that these doubts are about, or a new one.
    fn doubted(&mut self, doubts: &[Doubt]) -> TyAt {
        let of_code = doubts.iter().find_map(|doubt| match doubt {
            Doubt::Type(Some(OpenId::Code(number))) => Some(*number),
            _ => None,
        });
        match of_code {
            Some(number) => self.table.unknown(number),
            None => self.hole(TypeGap::doubted(self.impls, doubts)),
        }
    }

    fn is_hole(&self, ty: TyAt) -> bool {
        matches!(self.table.kind(ty), Kind::Unknown(_))
    }

    /// The type behind a `&`, or that of the elements of an array or slice.
    fn inner(&self, ty: TyAt) -> TyAt {
        let mut types = self.table.types(ty);
        types.next().expect("this kind has a part")
    }

    /// The name of a type that the language itself has.
    fn builtin(&self, ty: TyAt) -> Option<&'static str> {
        match self.table.kind(ty) {
            Kind::Builtin(name) => Some(name),
            _ => None,
        }
    }

    fn is_int(&self, ty: TyAt) -> bool {
        self.builtin(ty).is_some_and(is_int)
    }

    fn is_float(&self, ty: TyAt) -> bool {
        matches!(self.builtin(ty), Some("f16" | "f32" | "f64" | "f128"))
    }

    fn number(&self, ty: TyAt) -> Option<bool> {
        let Kind::Unknown(number) = self.table.kind(ty) else {
            return None;
        };
        match self.gaps[number as usize] {
            TypeGap::Number { is_float } => Some(is_float),
            _ => None,
        }
    }

    /// The type of two numbers that have the same one, if one of them says it.
    fn same_number(&self, one: TyAt, other: TyAt) -> Option<TyAt> {
        let fits = |number: TyAt, ty: TyAt| match self.number(number) {
            Some(false) => self.is_int(ty),
            Some(true) => self.is_float(ty),
            None => false,
        };
        match (fits(one, other), fits(other, one)) {
            (true, _) => Some(other),
            (_, true) => Some(one),
            _ if self.number(one).is_some() && self.number(one) == self.number(other) => Some(one),
            _ => None,
        }
    }

    /// The type of a value that comes from one of several places.
    fn joined(&mut self, types: Vec<TyAt>, expected: Expected) -> TyAt {
        if let Some(ty) = expected.is() {
            return ty;
        }
        let never = self.basic.never;
        let mut types = types.into_iter().filter(|ty| *ty != never);
        let Some(mut found) = types.next() else {
            return never;
        };
        for ty in types {
            if let Some(number) = self.same_number(found, ty) {
                found = number;
            } else if self.is_hole(found) {
                break;
            } else if self.is_hole(ty) {
                found = ty;
                break;
            } else if found != ty || self.table.has_unknown(found) {
                found = self.hole(TypeGap::Join);
                break;
            }
        }
        found
    }

    // ---- Expressions ----

    fn expr(&mut self, id: ExprId, expected: Expected) -> Found<TyAt> {
        // What came before says nothing about the end of this one (`rustc_hir_typeck::expr`).
        let before = std::mem::replace(&mut self.ends, Ends::No);
        let ty = self.type_of(id, expected)?;
        let own = match self.table.kind(ty) {
            Kind::Never => Ends::Yes,
            Kind::Unknown(_) if self.number(ty).is_none() => Ends::Maybe,
            _ => Ends::No,
        };
        self.ends = self.ends.max(own).max(before);
        self.exprs[self.code.number_of(id)] = Some(ty);
        Ok(ty)
    }

    fn expr_as(&mut self, id: ExprId, ty: TyAt) -> Found<TyAt> {
        self.expr(id, Expected::Is(ty))
    }

    fn free(&mut self, id: ExprId) -> Found<TyAt> {
        self.expr(id, Expected::Nothing)
    }

    fn type_of(&mut self, id: ExprId, expected: Expected) -> Found<TyAt> {
        let code = self.code;
        let Basic {
            unit, never, bool, ..
        } = self.basic;
        Ok(match &code[id] {
            Expr::Path(path) => match self.meant.locals.get(path) {
                Some(local) => self.local(*local),
                None => match self.value(*path) {
                    Ok(Value::Is(ty)) => ty,
                    Ok(Value::Called(_)) => self.hole(TypeGap::Function),
                    Err(hole) => hole,
                },
            },
            Expr::Literal(literal) => self.literal(*literal, expected),
            Expr::Block(kind, block) => self.block_as(*kind, *block, expected)?,
            Expr::If {
                condition,
                then,
                other,
            } => {
                self.expr_as(*condition, bool)?;
                let before = self.ends;
                let Some(other) = other else {
                    self.expr_as(*then, unit)?;
                    self.ends = before;
                    return Ok(unit);
                };
                self.arms(&[*then, *other], expected, before)?
            }
            Expr::Let { pat, value } => {
                let ty = self.free(*value)?;
                self.pat(*pat, ty, Taken::Moved)?;
                bool
            }
            Expr::Loop { label, body } => {
                let own = self.in_loop(*label, *body, expected)?;
                match own.has_macro {
                    true => self.hole(TypeGap::End),
                    // Without a `break` it does not end.
                    false if own.values.is_empty() => never,
                    false => self.joined(own.values, expected),
                }
            }
            Expr::While {
                label,
                condition,
                body,
            } => {
                self.expr_as(*condition, bool)?;
                self.in_loop(*label, *body, Expected::Nothing)?;
                unit
            }
            Expr::For(own) => {
                let own = &code[*own];
                let over = self.free(own.over)?;
                let ty = self.operation(over, Operation::Each)?;
                let before = self.ends;
                self.pat(own.pat, ty, Taken::Moved)?;
                self.in_loop(own.label, own.body, Expected::Nothing)?;
                self.ends = before;
                unit
            }
            Expr::Match { of, arms } => {
                let of = self.free(*of)?;
                let before = self.ends;
                let mut bodies = Vec::new();
                for arm in arms {
                    self.pat(arm.pat, of, Taken::Moved)?;
                    if let Some(guard) = arm.guard {
                        self.expr_as(guard, bool)?;
                    }
                    bodies.push(arm.body);
                }
                self.arms(&bodies, expected, before)?
            }
            Expr::Call(call) => self.call(*call)?,
            Expr::MethodCall(call) => self.method_call(*call)?,
            Expr::Operator(own) => self.operator(*own)?,
            Expr::Lazy(_, left, right) => {
                self.expr_as(*left, bool)?;
                let before = self.ends;
                self.expr_as(*right, bool)?;
                self.ends = before;
                bool
            }
            Expr::Struct { path, fields, rest } => self.literal_of(*path, fields, *rest)?,
            Expr::Field { of, name } => {
                let of = self.free(*of)?;
                let of = self.table.tree(of);
                match self.impls.field(&self.site, &of, code.text(*name))? {
                    FieldLookup::One { ty, .. } => self.filled(&ty, TypeGap::Later),
                    FieldLookup::Unknown(doubts) => self.doubted(&doubts),
                }
            }
            Expr::Assign { to, value } => {
                let to = self.free(*to)?;
                self.expr_as(*value, to)?;
                unit
            }
            Expr::Ref { is_mut, is_raw, of } => {
                let inner = match expected.any().map(|ty| (ty, self.table.kind(ty))) {
                    Some((ty, Kind::Reference(_) | Kind::Pointer(_))) => {
                        let inner = self.inner(ty);
                        match self.is_unsized(inner) && !self.is_place(*of) {
                            true => Expected::Hint(inner),
                            false => Expected::Is(inner),
                        }
                    }
                    Some((hole, Kind::Unknown(_))) => Expected::Is(hole),
                    _ => Expected::Nothing,
                };
                let of = self.expr(*of, inner)?;
                let kind = match is_raw {
                    true => Kind::Pointer(*is_mut),
                    false => Kind::Reference(*is_mut),
                };
                self.table.make(kind, &[Part::Type(of)])
            }
            Expr::Cast { of, to } => {
                let to = self.written(*to);
                self.expr(*of, Expected::Hint(to))?;
                to
            }
            Expr::Closure(own) => {
                self.closure(own)?;
                self.hole(TypeGap::Closure)
            }
            Expr::Tuple(parts) => {
                let expected = expected.is().map(|ty| (ty, self.table.kind(ty)));
                let types = match expected {
                    Some((ty, Kind::Tuple)) => {
                        let types: Vec<_> = self.table.types(ty).collect();
                        (types.len() == parts.len()).then_some(types)
                    }
                    Some((hole, Kind::Unknown(_))) => Some(vec![hole; parts.len()]),
                    _ => None,
                };
                let mut found = Vec::new();
                for (at, part) in parts.iter().enumerate() {
                    found.push(match &types {
                        // The part is converted before the tuple is made.
                        Some(types) => {
                            self.expr_as(*part, types[at])?;
                            types[at]
                        }
                        None => self.free(*part)?,
                    });
                }
                self.table.tuple(found)
            }
            Expr::Array(parts) => {
                let part = self.part_of_array(expected);
                let mut types = Vec::new();
                for id in parts {
                    types.push(self.expr(*id, part)?);
                }
                let ty = match types.is_empty() && part.is().is_none() {
                    true => self.hole(TypeGap::Later),
                    false => self.joined(types, part),
                };
                self.array(ty, parts.len().to_string())
            }
            Expr::Repeat { value, len } => {
                let part = self.part_of_array(expected);
                let ty = self.expr(*value, part)?;
                self.expr_as(*len, self.basic.usize)?;
                let len = match &code[*len] {
                    Expr::Literal(Literal::Int { digits, .. }) => code.text(*digits).to_string(),
                    _ => format!("{len:?}"),
                };
                self.array(part.is().unwrap_or(ty), len)
            }
            Expr::Range {
                start,
                end,
                has_end,
            } => self.range((*start, *end), *has_end, expected)?,
            Expr::Return(value) => {
                if let Some(value) = value {
                    self.expr_as(*value, self.given)?;
                }
                never
            }
            Expr::Break { label, value } => {
                let label = label.map(|label| code.text(label));
                let own = self.loops.iter().rposition(|own| match label {
                    Some(label) => own.label.as_deref() == Some(label),
                    None => own.is_loop,
                });
                let expected = own.map_or(Expected::Nothing, |at| self.loops[at].expected);
                let ty = match value {
                    Some(value) => self.expr(*value, expected)?,
                    None => unit,
                };
                if let Some(at) = own {
                    self.loops[at].values.push(ty);
                }
                never
            }
            Expr::Continue { .. } => never,
            Expr::Yield(value) => {
                if let Some(value) = value {
                    let hole = self.hole(TypeGap::Later);
                    self.expr_as(*value, hole)?;
                }
                self.hole(TypeGap::Later)
            }
            Expr::Macro(call) => match code[*call].made {
                Expanded::Expr(made) => self.expr(made, expected)?,
                // They are among the statements of the block.
                Expanded::Statements => unit,
                made => self.not_made(*call, made),
            },
            // The place of a value that is dropped: `_ = f();`
            Expr::Underscore => self.hole(TypeGap::Later),
            Expr::Unread => self.hole(TypeGap::Unread),
        })
    }

    fn array(&mut self, of: TyAt, length: String) -> TyAt {
        let length = self.table.add_const(&Const::Written(length));
        self.table
            .make(Kind::Array, &[Part::Type(of), Part::Const(length)])
    }

    /// `str`, `[u8]` and `dyn Shape`.
    fn is_unsized(&self, ty: TyAt) -> bool {
        match self.table.kind(ty) {
            Kind::Slice | Kind::Builtin("str") => true,
            Kind::Other(rest) => matches!(self.table.rest(rest), Ty::Object(_)),
            _ => false,
        }
    }

    /// What a macro call in the place of a value is that makes none.
    fn not_made(&mut self, _: MacroCallId, made: Expanded) -> TyAt {
        for own in &mut self.loops {
            own.has_macro = true;
        }
        self.ends = self.ends.max(Ends::Maybe);
        match made {
            Expanded::Not(why) => self.hole(TypeGap::Macro(why)),
            Expanded::Expr(_) | Expanded::Pat(_) | Expanded::Type(_) | Expanded::Statements => {
                self.hole(TypeGap::Missed)
            }
        }
    }

    /// Whether the expression is a place in memory, such as `x.a[0]`.
    fn is_place(&self, id: ExprId) -> bool {
        match &self.code[id] {
            Expr::Path(_) | Expr::Field { .. } => true,
            Expr::Operator(own) => matches!(
                self.code[*own].kind,
                OperatorKind::Deref | OperatorKind::Index
            ),
            Expr::Macro(call) => match self.code[*call].made {
                Expanded::Expr(made) => self.is_place(made),
                _ => false,
            },
            _ => false,
        }
    }

    fn local(&mut self, id: LocalId) -> TyAt {
        match self.locals[self.code.number_of(id)] {
            Some(ty) => ty,
            None => self.hole(TypeGap::Missed),
        }
    }

    fn value(&mut self, path: PathId) -> Result<Value, TyAt> {
        match self.meant.values.get(&path) {
            Some(Ok(ValueType::Is(ty))) => Ok(Value::Is(self.filled(ty, TypeGap::Later))),
            Some(Ok(ValueType::Called(Called { inputs, output }))) => {
                let inputs = inputs.iter().map(|ty| self.filled(ty, TypeGap::Later));
                let inputs = inputs.collect();
                let output = self.filled(output, TypeGap::Later);
                Ok(Value::Called(Callee { inputs, output }))
            }
            Some(Err(gap)) => Err(self.hole(gap.clone())),
            None => Err(self.hole(TypeGap::Missed)),
        }
    }

    fn written(&mut self, id: TypeRefId) -> TyAt {
        let gap = match self.has_blank(id) {
            true => TypeGap::Later,
            false => TypeGap::Written,
        };
        match self.meant.types.get(&id) {
            Some(ty) => self.filled(ty, gap),
            None => self.hole(TypeGap::Missed),
        }
    }

    /// Whether the written type leaves something to the rest of the code: `Vec<_>`.
    fn has_blank(&self, id: TypeRefId) -> bool {
        let code = self.code;
        let in_all = |ids: &[TypeRefId]| ids.iter().any(|id| self.has_blank(*id));
        match &code[id] {
            TypeRef::Infer => true,
            TypeRef::Ref { of, .. } | TypeRef::Pointer { of, .. } => self.has_blank(*of),
            TypeRef::Slice(of) | TypeRef::Array { of, .. } => self.has_blank(*of),
            TypeRef::Tuple(parts) => in_all(parts),
            TypeRef::Path(path) => {
                let mut args = code[*path].args.iter().flatten();
                args.any(|(_, args)| match args {
                    Args::Angles(args) => args.iter().any(|arg| match arg {
                        code::Arg::Type(ty) => self.has_blank(*ty),
                        _ => false,
                    }),
                    Args::Function { params, .. } => in_all(params),
                })
            }
            TypeRef::Function { .. } | TypeRef::Dyn(_) | TypeRef::Impl(_) => false,
            TypeRef::Never | TypeRef::Macro(_) | TypeRef::Unread => false,
        }
    }

    /// The type of the standard library at this path.
    fn std_type(&mut self, path: &str, args: Vec<Arg>) -> TyAt {
        let ty = self.impls.type_of_std(path, args);
        self.keyed(&ty, None)
    }

    fn literal(&mut self, literal: Literal, expected: Expected) -> TyAt {
        let named = |suffix| {
            let own = self.code.text(suffix);
            let mut names = BUILTIN_TYPES.into_iter();
            names.find(|name| *name == own)
        };
        let expected = expected.any();
        match literal {
            Literal::Text(_) | Literal::Built(BuiltValue::Text) => {
                self.table.reference(false, self.basic.str)
            }
            Literal::Bytes | Literal::Built(BuiltValue::Bytes) => {
                let bytes = self.array(self.basic.u8, "_".to_string());
                self.table.reference(false, bytes)
            }
            Literal::CText => {
                let text = self.std_type("ffi::CStr", Vec::new());
                self.table.reference(false, text)
            }
            Literal::Byte(_) => self.basic.u8,
            Literal::Char(_) => self.basic.char,
            Literal::Int {
                suffix: Some(own), ..
            }
            | Literal::Float {
                suffix: Some(own), ..
            } => match named(own) {
                Some(name) => self.table.builtin(name),
                None => self.hole(TypeGap::Unread),
            },
            Literal::Int { suffix: None, .. } => match expected {
                Some(ty) if self.is_int(ty) => ty,
                Some(ty) if ty == self.basic.char => self.basic.u8,
                Some(ty) if self.is_address(ty) => self.basic.usize,
                _ => self.hole(TypeGap::Number { is_float: false }),
            },
            Literal::Float { suffix: None, .. } => match expected {
                Some(ty) if self.is_float(ty) => ty,
                _ => self.hole(TypeGap::Number { is_float: true }),
            },
            Literal::Bool(_) | Literal::Built(BuiltValue::Flag) => self.basic.bool,
            Literal::Built(BuiltValue::Number) => self.basic.u32,
            Literal::Built(BuiltValue::MaybeText) => {
                let text = Ty::Reference(false, Ty::Builtin("str").into());
                self.std_type("option::Option", vec![Arg::Type(text)])
            }
            Literal::Unread => self.hole(TypeGap::Unread),
        }
    }

    /// `*const u8` and `fn()`.
    fn is_address(&self, ty: TyAt) -> bool {
        match self.table.kind(ty) {
            Kind::Pointer(_) => true,
            Kind::Other(rest) => matches!(self.table.rest(rest), Ty::Function { .. }),
            _ => false,
        }
    }

    /// Of several expressions, one runs.
    fn arms(&mut self, arms: &[ExprId], expected: Expected, before: Ends) -> Found<TyAt> {
        let mut types = Vec::new();
        let mut ends = Ends::Yes;
        for arm in arms {
            self.ends = before;
            types.push(self.expr(*arm, expected)?);
            ends = ends.min(self.ends);
        }
        self.ends = before.max(ends);
        Ok(match arms.is_empty() {
            true => self.basic.never,
            false => self.joined(types, expected),
        })
    }

    /// `expected` is what a `break` gives.
    fn in_loop(&mut self, label: Option<Name>, body: ExprId, expected: Expected) -> Found<Loop> {
        let before = self.ends;
        self.loops.push(Loop {
            label: label.map(|label| self.code.text(label).to_string()),
            is_loop: true,
            expected,
            values: Vec::new(),
            has_macro: false,
        });
        self.expr_as(body, self.basic.unit)?;
        self.ends = before;
        Ok(self.loops.pop().expect("it was put there above"))
    }

    fn part_of_array(&self, expected: Expected) -> Expected {
        let Some(ty) = expected.any() else {
            return Expected::Nothing;
        };
        match self.table.kind(ty) {
            Kind::Array | Kind::Slice => Expected::Is(self.inner(ty)),
            Kind::Unknown(_) => Expected::Is(ty),
            _ => Expected::Nothing,
        }
    }

    fn range(
        &mut self,
        (start, end): (Option<ExprId>, Option<ExprId>),
        has_end: bool,
        expected: Expected,
    ) -> Found<TyAt> {
        let name = match (start, end, has_end) {
            (None, None, _) => return Ok(self.std_type("ops::RangeFull", Vec::new())),
            (Some(_), None, _) => "ops::RangeFrom",
            (None, Some(_), false) => "ops::RangeTo",
            (None, Some(_), true) => "ops::RangeToInclusive",
            (Some(_), Some(_), false) => "ops::Range",
            (Some(_), Some(_), true) => "ops::RangeInclusive",
        };
        let part = match expected.is().map(|ty| (ty, self.table.kind(ty))) {
            Some((ty, Kind::Item(_))) => match self.table.parts(ty)[..] {
                [Part::Type(part)] => (self.range_of(name, part) == ty).then_some(part),
                _ => None,
            },
            Some((hole, Kind::Unknown(_))) => Some(hole),
            _ => None,
        };
        let mut types = Vec::new();
        for id in start.into_iter().chain(end) {
            types.push(match part {
                Some(part) => self.expr_as(id, part)?,
                None => self.free(id)?,
            });
        }
        let ty = match part {
            Some(part) => part,
            None => self.joined(types, Expected::Nothing),
        };
        Ok(self.range_of(name, ty))
    }

    fn range_of(&mut self, name: &str, part: TyAt) -> TyAt {
        let part = Arg::Type(self.table.tree(part));
        self.std_type(name, vec![part])
    }

    // ---- Calls ----

    /// Arguments are converted to `inputs`. What these are is not known for each function.
    fn args(&mut self, args: &[ExprId], inputs: Vec<TyAt>) -> Found<()> {
        let is_known = inputs.len() == args.len();
        for (at, arg) in args.iter().enumerate() {
            let input = match is_known {
                true => inputs[at],
                false => self.hole(TypeGap::Later),
            };
            self.expr_as(*arg, input)?;
        }
        Ok(())
    }

    fn call(&mut self, id: CallId) -> Found<TyAt> {
        let call = &self.code[id];
        let Callee { inputs, output } = match &self.code[call.callee] {
            Expr::Path(path) if !self.meant.locals.contains_key(path) => {
                let ty = self.hole(TypeGap::Callee);
                self.exprs[self.code.number_of(call.callee)] = Some(ty);
                match self.value(*path) {
                    Ok(Value::Called(called)) => called,
                    Ok(Value::Is(ty)) => self.called(ty),
                    Err(output) => Callee {
                        inputs: Vec::new(),
                        output,
                    },
                }
            }
            _ => {
                let ty = self.free(call.callee)?;
                self.called(ty)
            }
        };
        self.args(&call.args, inputs)?;
        Ok(output)
    }

    /// What the call of a value gives.
    fn called(&mut self, ty: TyAt) -> Callee {
        let mut ty = ty;
        while let Kind::Reference(_) = self.table.kind(ty) {
            ty = self.inner(ty);
        }
        let (inputs, output) = match self.table.kind(ty) {
            Kind::Other(rest) if matches!(self.table.rest(rest), Ty::Function { .. }) => {
                let mut types: Vec<_> = self.table.types(ty).collect();
                let output = types.pop().expect("a function gives something");
                (types, output)
            }
            Kind::Unknown(_) => (Vec::new(), ty),
            _ => (Vec::new(), self.hole(TypeGap::Value)),
        };
        Callee { inputs, output }
    }

    fn method_call(&mut self, id: MethodCallId) -> Found<TyAt> {
        let call = &self.code[id];
        let of = self.free(call.of)?;
        let of = self.table.tree(of);
        let args = match self.meant.args.get(&id) {
            Some(args) => &args[..],
            None => &[],
        };
        let name = self.code.text(call.name);
        let found = self.impls.method(&self.site, &of, name, args)?;
        let output = match &found {
            Answer::All(all) => match all.meant() {
                Some(method) => self.filled(&method.output, TypeGap::Later),
                None => self.hole(TypeGap::of(all)),
            },
            Answer::AtLeast(some) => self.doubted(some.gaps()),
        };
        self.methods.push((id, found));
        self.args(&call.args, Vec::new())?;
        Ok(output)
    }

    /// The type that an operator gives.
    fn operation(&mut self, of: TyAt, operation: Operation<'_>) -> Found<TyAt> {
        if self.is_hole(of) {
            return Ok(of);
        }
        let of = self.table.tree(of);
        let Outcome { ty, .. } = self.impls.operation(&self.site, &of, operation)?;
        Ok(match ty {
            Answer::All(ty) => self.filled(&ty, TypeGap::Later),
            Answer::AtLeast(some) => {
                let hole = self.doubted(some.gaps());
                match some.found {
                    Ty::Open(_) => hole,
                    ty => self.keyed(&ty, Some(hole)),
                }
            }
        })
    }

    fn operator(&mut self, id: OperatorId) -> Found<TyAt> {
        let own = &self.code[id];
        let of = self.free(own.of)?;
        // The types of both sides come before the operator is looked up.
        let other = match own.other {
            Some(other) => {
                let expected = match own.kind {
                    OperatorKind::Index => Expected::Nothing,
                    // As in rustc, only a number says what the other side has to be.
                    _ if self.is_int(of) || self.is_float(of) => Expected::Hint(of),
                    _ => Expected::Nothing,
                };
                match self.is_number(other) {
                    true => self.expr(other, expected)?,
                    false => self.free(other)?,
                }
            }
            None => self.basic.unit,
        };
        let is_same = !matches!(own.kind, OperatorKind::Math(MathOp::Shl | MathOp::Shr));
        match own.kind {
            OperatorKind::Deref => self.operation(of, Operation::Deref { is_written: false }),
            OperatorKind::Not => self.operation(of, Operation::Not),
            OperatorKind::Neg => self.operation(of, Operation::Neg),
            OperatorKind::Index => {
                let at = match self.number(other) {
                    // Only `usize` is an index that a number can be, for all but maps.
                    Some(false) if self.is_list(of) => self.basic.usize,
                    _ => other,
                };
                let at = self.table.tree(at);
                self.operation(
                    of,
                    Operation::Index {
                        at: &at,
                        is_written: false,
                    },
                )
            }
            OperatorKind::Try => {
                let given = Ty::Open(None);
                self.operation(of, Operation::Try { given: &given })
            }
            OperatorKind::Await => self.operation(of, Operation::Await),
            OperatorKind::Math(op) => match self.same_number(of, other).filter(|_| is_same) {
                Some(ty) => Ok(ty),
                None => {
                    let other = self.table.tree(other);
                    self.operation(of, Operation::Math(op, &other))
                }
            },
            OperatorKind::MathAssign(_) => Ok(self.basic.unit),
            OperatorKind::Equal(_) | OperatorKind::Order(_) => Ok(self.basic.bool),
        }
    }

    /// Whether the expression is a number that is written there.
    fn is_number(&self, id: ExprId) -> bool {
        matches!(
            self.code[id],
            Expr::Literal(Literal::Int { .. } | Literal::Float { .. })
        )
    }

    fn is_list(&self, ty: TyAt) -> bool {
        match self.table.kind(ty) {
            Kind::Slice | Kind::Array => true,
            Kind::Reference(_) => self.is_list(self.inner(ty)),
            _ => false,
        }
    }

    fn literal_of(
        &mut self,
        path: PathId,
        fields: &[(Name, ExprId)],
        rest: Option<ExprId>,
    ) -> Found<TyAt> {
        let meant = self.meant;
        let ty = match meant.constructor(path) {
            Ok(own) => self.filled(&own.of, TypeGap::Later),
            Err(gap) => self.hole(gap),
        };
        let types = self.fields_in(path, ty)?;
        for (name, value) in fields {
            let ty = match &types {
                Ok(types) => field_named(types, self.code.text(*name)),
                Err(hole) => Some(*hole),
            };
            let ty = ty.unwrap_or_else(|| self.hole(TypeGap::Missed));
            self.expr_as(*value, ty)?;
        }
        if let Some(rest) = rest {
            self.expr_as(rest, ty)?;
        }
        Ok(ty)
    }

    // ---- Blocks ----

    fn block_as(&mut self, kind: BlockKind, id: BlockId, expected: Expected) -> Found<TyAt> {
        Ok(match kind {
            BlockKind::Plain | BlockKind::Unsafe | BlockKind::Const => self.block(id, expected)?,
            BlockKind::Labeled(label) => {
                self.loops.push(Loop {
                    label: Some(self.code.text(label).to_string()),
                    is_loop: false,
                    expected,
                    values: Vec::new(),
                    has_macro: false,
                });
                let before = self.ends;
                let ty = self.block(id, expected)?;
                let mut own = self.loops.pop().expect("it was put there above");
                if own.values.is_empty() {
                    return Ok(ty);
                }
                self.ends = before;
                own.values.insert(0, ty);
                self.joined(own.values, expected)
            }
            BlockKind::Async { .. } | BlockKind::Try => {
                let given = self.hole(TypeGap::Async);
                self.apart(given, |typing| typing.block(id, Expected::Is(given)))?;
                self.hole(TypeGap::Async)
            }
        })
    }

    /// For code with a `return` of its own.
    fn apart<T>(&mut self, given: TyAt, run: impl FnOnce(&mut Self) -> Found<T>) -> Found<T> {
        let given = std::mem::replace(&mut self.given, given);
        let loops = std::mem::take(&mut self.loops);
        let ends = std::mem::replace(&mut self.ends, Ends::No);
        let found = run(self)?;
        (self.given, self.loops, self.ends) = (given, loops, ends);
        Ok(found)
    }

    fn block(&mut self, id: BlockId, expected: Expected) -> Found<TyAt> {
        let site = match self.meant.sites.get(&id) {
            Some(site) => std::mem::replace(&mut self.site, site.clone()),
            None => self.site.clone(),
        };
        let Block { statements, .. } = &self.code[id];
        let mut tail = None;
        for statement in statements {
            match statement {
                Statement::Let {
                    pat,
                    ty,
                    value,
                    other,
                } => {
                    let written = ty.map(|ty| self.written(ty));
                    let found = match (value, written) {
                        (Some(value), Some(ty)) => Some(self.expr_as(*value, ty)?),
                        (Some(value), None) => Some(self.free(*value)?),
                        (None, _) => None,
                    };
                    if let Some(other) = other {
                        let before = self.ends;
                        self.expr_as(*other, self.basic.never)?;
                        self.ends = before;
                    }
                    let ty = match (written, found) {
                        (Some(ty), _) => ty,
                        // The edition says what a value is that never comes.
                        (None, Some(ty)) if ty == self.basic.never => self.hole(TypeGap::End),
                        (None, Some(ty)) => ty,
                        (None, None) => self.hole(TypeGap::Later),
                    };
                    self.pat(*pat, ty, Taken::Moved)?;
                }
                Statement::Expr { code, is_value } => match is_value {
                    true => tail = Some(self.expr(*code, expected)?),
                    false => {
                        self.free(*code)?;
                    }
                },
                // `macro_rules!`
                Statement::Macro(_) => {}
            }
        }
        self.site = site;
        Ok(match (tail, expected.is(), self.ends) {
            (Some(_), Some(ty), _) => ty,
            (Some(ty), ..) => ty,
            (None, _, Ends::No) => self.basic.unit,
            (None, _, Ends::Yes) => self.basic.never,
            (None, _, Ends::Maybe) => self.hole(TypeGap::End),
        })
    }

    fn closure(&mut self, own: &Closure) -> Found<()> {
        let Closure {
            params,
            output,
            is_async: _,
            is_move: _,
            body,
        } = own;
        for Param { pat, ty } in params {
            let ty = match ty {
                Some(ty) => self.written(*ty),
                None => self.hole(TypeGap::Closure),
            };
            self.pat(*pat, ty, Taken::Moved)?;
        }
        let given = match output {
            Some(ty) => self.written(*ty),
            None => self.hole(TypeGap::Closure),
        };
        self.apart(given, |typing| typing.expr_as(*body, given))?;
        Ok(())
    }

    // ---- Patterns ----

    /// Gives a type to each name in the pattern (`rustc_hir_typeck::pat`).
    fn pat(&mut self, id: PatId, ty: TyAt, taken: Taken) -> Found<()> {
        let code = self.code;
        match &code[id] {
            Pat::Bind {
                local,
                is_plain: _,
                inner,
            } => {
                if self.meant.constants.contains(&id) {
                    return Ok(());
                }
                let own = &code[*local];
                let ty_of_name = match taken {
                    _ if own.is_ref => self.table.reference(own.is_mut, ty),
                    // `mut x` takes the value as it is, also behind a `&`.
                    Taken::Borrowed { is_mut } if !own.is_mut => self.table.reference(is_mut, ty),
                    Taken::Borrowed { .. } | Taken::Moved => ty,
                };
                self.locals[code.number_of(*local)] = Some(ty_of_name);
                match inner {
                    Some(inner) => self.pat(*inner, ty, taken),
                    None => Ok(()),
                }
            }
            Pat::TupleStruct(path, parts) => {
                let (ty, taken) = self.through(ty, taken);
                let fields = self.fields_in(*path, ty)?;
                let types = fields.map(|fields| fields.into_iter().map(|(_, ty)| ty).collect());
                self.parts(parts, types, taken)
            }
            Pat::Struct(path, parts) => {
                let (ty, taken) = self.through(ty, taken);
                let fields = self.fields_in(*path, ty)?;
                for (name, part) in parts {
                    let own = match &fields {
                        Ok(fields) => field_named(fields, code.text(*name)),
                        Err(hole) => Some(*hole),
                    };
                    let own = own.unwrap_or_else(|| self.hole(TypeGap::Missed));
                    self.pat(*part, own, taken)?;
                }
                Ok(())
            }
            Pat::Tuple(parts) => {
                let (ty, taken) = self.through(ty, taken);
                let types = match self.table.kind(ty) {
                    Kind::Tuple => Ok(self.table.types(ty).collect()),
                    _ => Err(self.unknown_part(ty)),
                };
                self.parts(parts, types, taken)
            }
            Pat::Slice(parts) => {
                let (ty, taken) = self.through(ty, taken);
                let (part, rest) = match self.table.kind(ty) {
                    Kind::Slice => (self.inner(ty), ty),
                    // The length of the rest is not written anywhere.
                    Kind::Array => {
                        let part = self.inner(ty);
                        (part, self.array(part, format!("{id:?}")))
                    }
                    _ => {
                        let hole = self.unknown_part(ty);
                        (hole, hole)
                    }
                };
                for own in parts {
                    let is_rest = match &code[*own] {
                        Pat::Bind { inner, .. } => {
                            inner.is_some_and(|inner| matches!(code[inner], Pat::Rest))
                        }
                        _ => false,
                    };
                    self.pat(*own, if is_rest { rest } else { part }, taken)?;
                }
                Ok(())
            }
            Pat::Or(parts) => parts.iter().try_for_each(|part| self.pat(*part, ty, taken)),
            Pat::Ref(inner) => {
                let ty = match self.table.kind(ty) {
                    Kind::Reference(_) => self.inner(ty),
                    _ => self.unknown_part(ty),
                };
                self.pat(*inner, ty, Taken::Moved)
            }
            Pat::Value(value) => self.constant(*value, ty),
            Pat::Range { start, end, .. } => {
                let mut ends = start.iter().chain(end);
                ends.try_for_each(|value| self.constant(*value, ty))
            }
            Pat::Typed(inner, own) => {
                let own = self.written(*own);
                self.pat(*inner, own, taken)
            }
            Pat::Macro(call) => match code[*call].made {
                Expanded::Pat(made) => self.pat(made, ty, taken),
                made => {
                    self.not_made(*call, made);
                    Ok(())
                }
            },
            Pat::Path(_) | Pat::Wild | Pat::Rest | Pat::Unread => Ok(()),
        }
    }

    /// A number or constant that a value is compared with.
    fn constant(&mut self, id: ExprId, ty: TyAt) -> Found<()> {
        let (ty, _) = self.through(ty, Taken::Moved);
        match &self.code[id] {
            Expr::Path(path) if !self.meant.values.contains_key(path) => {
                self.exprs[self.code.number_of(id)] = Some(ty);
            }
            _ => {
                self.expr(id, Expected::Hint(ty))?;
            }
        }
        Ok(())
    }

    /// `ty` without its `&`, as a pattern that is none looks through them.
    fn through(&self, ty: TyAt, taken: Taken) -> (TyAt, Taken) {
        let (mut ty, mut taken) = (ty, taken);
        while let Kind::Reference(is_mut) = self.table.kind(ty) {
            let was_mut = match taken {
                Taken::Moved => true,
                Taken::Borrowed { is_mut } => is_mut,
            };
            taken = Taken::Borrowed {
                is_mut: is_mut && was_mut,
            };
            ty = self.inner(ty);
        }
        (ty, taken)
    }

    /// The hole that a part of a `ty` has.
    fn unknown_part(&mut self, ty: TyAt) -> TyAt {
        match self.table.kind(ty) {
            Kind::Unknown(_) => ty,
            // Such as the enum of another package
            Kind::Other(rest) if matches!(self.table.rest(rest), Ty::Outside { .. }) => {
                self.hole(TypeGap::Package)
            }
            _ => self.hole(TypeGap::Missed),
        }
    }

    /// The fields of `ty` that `path` takes apart, or the hole that each of them has.
    fn fields_in(&mut self, path: PathId, ty: TyAt) -> Found<Result<Fields, TyAt>> {
        if self.is_hole(ty) {
            return Ok(Err(ty));
        }
        let meant = self.meant;
        let own = match meant.constructor(path) {
            Ok(own) => own,
            Err(gap) => return Ok(Err(self.hole(gap))),
        };
        let whole = self.table.tree(ty);
        let Some(fields) = self.impls.fields_of(&whole, own.variant.as_deref())? else {
            return Ok(Err(match whole {
                Ty::Item(TypeKey::Std(_), _) => self.hole(TypeGap::Std),
                _ => self.unknown_part(ty),
            }));
        };
        let fields = match fields {
            Answer::All(fields) => fields.into_iter(),
            Answer::AtLeast(some) => return Ok(Err(self.doubted(some.gaps()))),
        };
        let fields = fields.map(|(name, ty)| (name, self.filled(&ty, TypeGap::Later)));
        Ok(Ok(fields.collect()))
    }

    /// The parts of a tuple, where `..` stands for those that are left out. If the types are not known, all have one hole.
    fn parts(
        &mut self,
        parts: &[PatId],
        types: Result<Vec<TyAt>, TyAt>,
        taken: Taken,
    ) -> Found<()> {
        let is_rest = |id: &PatId| matches!(self.code[*id], Pat::Rest);
        let rest = parts.iter().position(is_rest);
        for (at, part) in parts.iter().enumerate() {
            let own = match (&types, rest) {
                (_, Some(rest)) if at == rest => continue,
                (Err(hole), _) => Some(*hole),
                // Counted from the end
                (Ok(types), Some(rest)) if at > rest => {
                    let at = (types.len() + at).checked_sub(parts.len());
                    at.and_then(|at| types.get(at).copied())
                }
                (Ok(types), _) => types.get(at).copied(),
            };
            let own = own.unwrap_or_else(|| self.hole(TypeGap::Missed));
            self.pat(*part, own, taken)?;
        }
        Ok(())
    }
}

/// The type of the field with this name or number.
fn field_named(fields: &Fields, name: &str) -> Option<TyAt> {
    let number = name.parse::<usize>().ok();
    let mut fields = fields.iter().enumerate();
    let found = fields.find(|(at, (own, _))| match own {
        Some(own) => own == name,
        None => Some(*at) == number,
    });
    found.map(|(_, (_, ty))| *ty)
}
