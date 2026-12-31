//! The type of each expression in the code of an owner: `design-types-in-code.md`.
//!
//! So far these are the types that follow from the parts of an expression and from what is written. What only other
//! expressions say, such as the `T` of `Vec::new()`, is a hole. No hole is filled with a guess: rustc knows its type, and may
//! convert a value because of it. So a type with a hole decides nothing, and each hole has its cause ([`TypeGap`]).

use std::collections::HashMap;
use std::rc::Rc;

use ploke_core::Answer;
use ploke_mbe::BuiltValue;

use super::super::super::impls::{
    Arg, Called, Candidates, CodeSite, Const, Doubt, FieldLookup, FieldTypes, Impls, OpenId,
    Operation, Outcome, Ty, TypeKey, ValueType,
};
use super::names::Constructor;
use super::*;
use crate::parser::code::{
    self, Args, Block, BlockId, BlockKind, CallId, Closure, Code, Expanded, Expr, ExprId, Literal,
    LocalId, MacroCallId, MathOp, MethodCallId, Name, NotExpanded, OperatorId, OperatorKind, Param,
    Pat, PatId, PathId, Statement, StatementEnd, TypeRef, TypeRefId,
};

type Found<T> = Result<T, SynParserError>;

/// Why the type of an expression, or a part of it, is not known.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum TypeGap {
    /// What the name leads to is not known.
    Name(Box<BodyCause>),
    /// The value never comes, so it is of any type that is needed there: `{ return 1 }`. Other expressions say which.
    Never,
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
            Self::Never => "value that never comes",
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
                // `str` and `slice` have no path. A trait that several names can mean has not even one name.
                let is_library = |name: &String| matches!(&name[..], "std" | "core" | "alloc");
                let is_std = path.first().is_some_and(is_library) || path.len() == 1;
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

/// The types in the code of one owner. Equal ones are kept once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodeTypes {
    all: Vec<Ty>,
    /// By the number of the expression.
    exprs: Box<[u32]>,
    locals: Box<[u32]>,
    /// The cause of each hole.
    gaps: Vec<TypeGap>,
}

impl CodeTypes {
    pub fn expr(&self, code: &Code, id: ExprId) -> Answer<&Ty, &TypeGap> {
        self.answer(self.exprs[code.number_of(id)])
    }

    pub fn local(&self, code: &Code, id: LocalId) -> Answer<&Ty, &TypeGap> {
        self.answer(self.locals[code.number_of(id)])
    }

    /// The causes of the holes, by their numbers.
    pub(super) fn gaps(&self) -> &[TypeGap] {
        &self.gaps
    }

    /// The number of different types.
    pub fn len(&self) -> usize {
        self.all.len()
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    fn answer(&self, at: u32) -> Answer<&Ty, &TypeGap> {
        let ty = &self.all[at as usize];
        let mut gaps = Vec::new();
        ty.each_hole(&mut |hole| {
            let gap = match hole {
                Some(OpenId::Code(at)) => &self.gaps[at as usize],
                Some(OpenId::Std(_)) => &TypeGap::Std,
                Some(OpenId::Written(_)) | None => &TypeGap::Written,
            };
            if !gaps.contains(&gap) {
                gaps.push(gap);
            }
        });
        Answer::new(ty, gaps)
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
#[derive(Clone)]
enum Expected {
    Nothing,
    /// The type can be this one.
    Hint(Ty),
    /// The value is converted to this type.
    Is(Ty),
}

impl Expected {
    fn is(&self) -> Option<&Ty> {
        match self {
            Self::Is(ty) => Some(ty),
            Self::Nothing | Self::Hint(_) => None,
        }
    }

    fn any(&self) -> Option<&Ty> {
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
    values: Vec<Ty>,
    /// A macro call in it can have a `break`.
    has_macro: bool,
}

struct Typing<'w, 'a, 'g> {
    impls: &'w Impls<'a>,
    code: &'g Code,
    meant: &'w Meant<'a>,
    site: Rc<CodeSite<'a>>,
    /// What `return` gives.
    given: Ty,
    loops: Vec<Loop>,
    ends: Ends,
    exprs: Vec<Option<Ty>>,
    locals: Vec<Option<Ty>>,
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
    let mut typing = Typing {
        impls,
        code,
        meant,
        site: first.site.clone(),
        given: Ty::unit(),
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

fn is_hole(ty: &Ty) -> bool {
    matches!(ty, Ty::Open(_))
}

fn has_hole(ty: &Ty) -> bool {
    let mut found = false;
    ty.each_hole(&mut |_| found = true);
    found
}

fn is_int(ty: &Ty) -> bool {
    let Ty::Builtin(name) = ty else { return false };
    let mut letters = name.chars();
    let is_first = letters.next().is_some_and(|own| matches!(own, 'i' | 'u'));
    let rest = letters.as_str();
    is_first && (rest == "size" || rest.parse::<u32>().is_ok())
}

fn is_float(ty: &Ty) -> bool {
    matches!(ty, Ty::Builtin("f16" | "f32" | "f64" | "f128"))
}

impl<'a, 'g> Typing<'_, 'a, 'g> {
    fn finish(self) -> Typed {
        let mut numbers: HashMap<Ty, u32> = HashMap::new();
        let mut all = Vec::new();
        let mut gaps = self.gaps;
        let missed = Ty::Open(Some(OpenId::Code(gaps.len() as u32)));
        gaps.push(TypeGap::Missed);
        let mut number = |ty: Option<Ty>| {
            let ty = ty.unwrap_or_else(|| missed.clone());
            *numbers.entry(ty).or_insert_with_key(|ty| {
                all.push(ty.clone());
                all.len() as u32 - 1
            })
        };
        let exprs = self.exprs.into_iter().map(&mut number).collect();
        let locals = self.locals.into_iter().map(&mut number).collect();
        Typed {
            types: CodeTypes {
                all,
                exprs,
                locals,
                gaps,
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
        // Its own code gives the real type behind `-> impl Shape`
        self.given = self.filled(output, TypeGap::Written);
        self.given = self.filled(&self.given.without_hidden(), TypeGap::Later);
        for (pat, ty) in params {
            let ty = self.filled(ty, TypeGap::Written);
            self.pat(*pat, &ty, Taken::Moved)?;
        }
        let given = Expected::Is(self.given.clone());
        self.expr(*body, &given)?;
        Ok(())
    }

    // ---- Holes ----

    fn hole(&mut self, gap: TypeGap) -> Ty {
        self.gaps.push(gap);
        Ty::Open(Some(OpenId::Code(self.gaps.len() as u32 - 1)))
    }

    /// `ty` with `gap` as the cause of each hole that has none.
    fn filled(&mut self, ty: &Ty, gap: TypeGap) -> Ty {
        let mut has_open = false;
        ty.each_hole(&mut |hole| has_open |= hole.is_none());
        let hole = match has_open {
            true => self.hole(gap),
            false => Ty::Open(None),
        };
        ty.with_holes(hole)
    }

    /// The hole that these doubts are about, or a new one.
    fn doubted(&mut self, doubts: &[Doubt]) -> Ty {
        let of_code = doubts.iter().find_map(|doubt| match doubt {
            Doubt::Type(Some(id @ OpenId::Code(_))) => Some(Ty::Open(Some(*id))),
            _ => None,
        });
        of_code.unwrap_or_else(|| self.hole(TypeGap::doubted(self.impls, doubts)))
    }

    fn is_never(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Never => true,
            Ty::Open(Some(OpenId::Code(at))) => self.gaps[*at as usize] == TypeGap::Never,
            _ => false,
        }
    }

    fn number(&self, ty: &Ty) -> Option<bool> {
        let Ty::Open(Some(OpenId::Code(at))) = ty else {
            return None;
        };
        match self.gaps[*at as usize] {
            TypeGap::Number { is_float } => Some(is_float),
            _ => None,
        }
    }

    /// The type of two numbers that have the same one, if one of them says it.
    fn same_number(&self, one: &Ty, other: &Ty) -> Option<Ty> {
        let fits = |number: &Ty, ty: &Ty| match self.number(number) {
            Some(false) => is_int(ty),
            Some(true) => is_float(ty),
            None => false,
        };
        match (fits(one, other), fits(other, one)) {
            (true, _) => Some(other.clone()),
            (_, true) => Some(one.clone()),
            _ if self.number(one).is_some() && self.number(one) == self.number(other) => {
                Some(one.clone())
            }
            _ => None,
        }
    }

    /// The type of a value that comes from one of several places.
    fn joined(&mut self, types: Vec<Ty>, expected: &Expected) -> Ty {
        if let Some(ty) = expected.is() {
            return ty.clone();
        }
        let (never, types): (Vec<_>, Vec<_>) = types.into_iter().partition(|ty| self.is_never(ty));
        let mut types = types.into_iter();
        let Some(mut found) = types.next() else {
            let known = never.into_iter().find(is_hole);
            return known.unwrap_or_else(|| self.hole(TypeGap::Never));
        };
        for ty in types {
            if let Some(number) = self.same_number(&found, &ty) {
                found = number;
            } else if is_hole(&found) {
                break;
            } else if is_hole(&ty) {
                found = ty;
                break;
            } else if found != ty || has_hole(&found) {
                found = self.hole(TypeGap::Join);
                break;
            }
        }
        found
    }

    // ---- Expressions ----

    fn expr(&mut self, id: ExprId, expected: &Expected) -> Found<Ty> {
        // What came before says nothing about the end of this one (`rustc_hir_typeck::expr`).
        let before = std::mem::replace(&mut self.ends, Ends::No);
        let ty = self.type_of(id, expected)?;
        let own = match ty {
            Ty::Never => Ends::Yes,
            Ty::Open(_) if self.number(&ty).is_none() => Ends::Maybe,
            _ => Ends::No,
        };
        self.ends = self.ends.max(own).max(before);
        self.exprs[self.code.number_of(id)] = Some(ty.clone());
        Ok(ty)
    }

    fn expr_as(&mut self, id: ExprId, ty: Ty) -> Found<Ty> {
        self.expr(id, &Expected::Is(ty))
    }

    fn free(&mut self, id: ExprId) -> Found<Ty> {
        self.expr(id, &Expected::Nothing)
    }

    fn type_of(&mut self, id: ExprId, expected: &Expected) -> Found<Ty> {
        let code = self.code;
        Ok(match &code[id] {
            Expr::Path(path) => match self.meant.locals.get(path) {
                Some(local) => self.local(*local),
                None => match self.value(*path) {
                    Ok(ValueType::Is(ty)) => ty,
                    Ok(ValueType::Called(_)) => self.hole(TypeGap::Function),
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
                self.expr_as(*condition, Ty::Builtin("bool"))?;
                let before = self.ends;
                let Some(other) = other else {
                    self.expr_as(*then, Ty::unit())?;
                    self.ends = before;
                    return Ok(Ty::unit());
                };
                self.arms(&[*then, *other], expected, before)?
            }
            Expr::Let { pat, value } => {
                let ty = self.free(*value)?;
                self.pat(*pat, &ty, Taken::Moved)?;
                Ty::Builtin("bool")
            }
            Expr::Loop { label, body } => {
                let own = self.in_loop(*label, *body, expected.clone(), true)?;
                match own.has_macro {
                    true => self.hole(TypeGap::End),
                    // Without a `break` it does not end.
                    false if own.values.is_empty() => Ty::Never,
                    false => self.joined(own.values, expected),
                }
            }
            Expr::While {
                label,
                condition,
                body,
            } => {
                self.expr_as(*condition, Ty::Builtin("bool"))?;
                self.in_loop(*label, *body, Expected::Is(Ty::unit()), false)?;
                Ty::unit()
            }
            Expr::For(own) => {
                let own = &code[*own];
                let over = self.free(own.over)?;
                let ty = self.operation(&over, Operation::Each)?;
                let before = self.ends;
                self.pat(own.pat, &ty, Taken::Moved)?;
                self.in_loop(own.label, own.body, Expected::Is(Ty::unit()), false)?;
                self.ends = before;
                Ty::unit()
            }
            Expr::Match { of, arms } => {
                let of = self.free(*of)?;
                let before = self.ends;
                let mut bodies = Vec::new();
                for arm in arms {
                    self.pat(arm.pat, &of, Taken::Moved)?;
                    if let Some(guard) = arm.guard {
                        self.expr_as(guard, Ty::Builtin("bool"))?;
                    }
                    bodies.push(arm.body);
                }
                self.arms(&bodies, expected, before)?
            }
            Expr::Call(call) => self.call(*call)?,
            Expr::MethodCall(call) => self.method_call(*call)?,
            Expr::Operator(own) => self.operator(*own)?,
            Expr::Lazy(_, left, right) => {
                self.expr_as(*left, Ty::Builtin("bool"))?;
                let before = self.ends;
                self.expr_as(*right, Ty::Builtin("bool"))?;
                self.ends = before;
                Ty::Builtin("bool")
            }
            Expr::Struct { path, fields, rest } => self.literal_of(*path, fields, *rest)?,
            Expr::Field { of, name } => {
                let of = self.free(*of)?;
                match self.impls.field(&self.site, &of, code.text(*name))? {
                    FieldLookup::One { ty, .. } => self.filled(&ty, TypeGap::Later),
                    FieldLookup::Unknown(doubts) => self.doubted(&doubts),
                }
            }
            Expr::Assign { to, value } => {
                let to = self.free(*to)?;
                self.expr_as(*value, to)?;
                Ty::unit()
            }
            Expr::Ref { is_mut, is_raw, of } => {
                let inner = match expected.any() {
                    Some(Ty::Reference(_, inner) | Ty::Pointer(_, inner)) => match **inner {
                        Ty::Slice(_) | Ty::Object(_) | Ty::Builtin("str")
                            if !self.is_place(*of) =>
                        {
                            Expected::Hint((**inner).clone())
                        }
                        _ => Expected::Is((**inner).clone()),
                    },
                    Some(hole @ Ty::Open(_)) => Expected::Is(hole.clone()),
                    _ => Expected::Nothing,
                };
                let of = Box::new(self.expr(*of, &inner)?);
                match is_raw {
                    true => Ty::Pointer(*is_mut, of),
                    false => Ty::Reference(*is_mut, of),
                }
            }
            Expr::Cast { of, to } => {
                let to = self.written(*to);
                self.expr(*of, &Expected::Hint(to.clone()))?;
                to
            }
            Expr::Closure(own) => {
                self.closure(own)?;
                self.hole(TypeGap::Closure)
            }
            Expr::Tuple(parts) => {
                let types = match expected.is() {
                    Some(Ty::Tuple(types)) if types.len() == parts.len() => Some(&types[..]),
                    _ => None,
                };
                let mut found = Vec::new();
                for (at, part) in parts.iter().enumerate() {
                    found.push(match (types, expected.is()) {
                        // The part is converted before the tuple is made.
                        (Some(types), _) => {
                            self.expr_as(*part, types[at].clone())?;
                            types[at].clone()
                        }
                        (None, Some(hole @ Ty::Open(_))) => {
                            self.expr_as(*part, hole.clone())?;
                            hole.clone()
                        }
                        (None, _) => self.free(*part)?,
                    });
                }
                Ty::Tuple(found)
            }
            Expr::Array(parts) => {
                let part = self.part_of_array(expected);
                let mut types = Vec::new();
                for id in parts {
                    types.push(self.expr(*id, &part)?);
                }
                let ty = match types.is_empty() && part.is().is_none() {
                    true => self.hole(TypeGap::Later),
                    false => self.joined(types, &part),
                };
                Ty::Array(ty.into(), Const::Written(parts.len().to_string()))
            }
            Expr::Repeat { value, len } => {
                let part = self.part_of_array(expected);
                let ty = self.expr(*value, &part)?;
                self.expr_as(*len, Ty::Builtin("usize"))?;
                let len = match &code[*len] {
                    Expr::Literal(Literal::Int { digits, .. }) => code.text(*digits).to_string(),
                    _ => format!("{len:?}"),
                };
                let ty = part.is().cloned().unwrap_or(ty);
                Ty::Array(ty.into(), Const::Written(len))
            }
            Expr::Range {
                start,
                end,
                has_end,
            } => self.range((*start, *end), *has_end, expected)?,
            Expr::Return(value) => {
                let given = self.given.clone();
                if let Some(value) = value {
                    self.expr_as(*value, given)?;
                }
                Ty::Never
            }
            Expr::Break { label, value } => {
                let label = label.map(|label| code.text(label));
                let own = self.loops.iter().rposition(|own| match label {
                    Some(label) => own.label.as_deref() == Some(label),
                    None => own.is_loop,
                });
                let expected = own.map_or(Expected::Nothing, |at| self.loops[at].expected.clone());
                let ty = match value {
                    Some(value) => self.expr(*value, &expected)?,
                    None => Ty::unit(),
                };
                if let Some(at) = own {
                    self.loops[at].values.push(ty);
                }
                Ty::Never
            }
            Expr::Continue { .. } => Ty::Never,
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
                Expanded::Statements => Ty::unit(),
                made => self.not_made(*call, made),
            },
            // The place of a value that is dropped: `_ = f();`
            Expr::Underscore => self.hole(TypeGap::Later),
            Expr::Unread => self.hole(TypeGap::Unread),
        })
    }

    /// What a macro call in the place of a value is that makes none.
    fn not_made(&mut self, _: MacroCallId, made: Expanded) -> Ty {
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

    fn local(&mut self, id: LocalId) -> Ty {
        match &self.locals[self.code.number_of(id)] {
            Some(ty) => ty.clone(),
            None => self.hole(TypeGap::Missed),
        }
    }

    fn value(&mut self, path: PathId) -> Result<ValueType, Ty> {
        match self.meant.values.get(&path) {
            Some(Ok(ValueType::Is(ty))) => Ok(ValueType::Is(self.filled(ty, TypeGap::Later))),
            Some(Ok(ValueType::Called(called))) => {
                let Called { inputs, output } = called;
                let inputs = inputs.iter().map(|ty| self.filled(ty, TypeGap::Later));
                let inputs = inputs.collect();
                let output = self.filled(output, TypeGap::Later);
                Ok(ValueType::Called(Called { inputs, output }))
            }
            Some(Err(gap)) => Err(self.hole(gap.clone())),
            None => Err(self.hole(TypeGap::Missed)),
        }
    }

    fn written(&mut self, id: TypeRefId) -> Ty {
        let ty = self.meant.types.get(&id).cloned();
        let gap = match self.has_blank(id) {
            true => TypeGap::Later,
            false => TypeGap::Written,
        };
        match ty {
            Some(ty) => self.filled(&ty, gap),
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

    fn literal(&mut self, literal: Literal, expected: &Expected) -> Ty {
        let reference = |ty: Ty| Ty::Reference(false, ty.into());
        let text = || reference(Ty::Builtin("str"));
        let named = |suffix| {
            let own = self.code.text(suffix);
            let mut names = BUILTIN_TYPES.into_iter();
            names.find(|name| *name == own).map(Ty::Builtin)
        };
        let bytes = || {
            let len = Const::Written("_".to_string());
            reference(Ty::Array(Ty::Builtin("u8").into(), len))
        };
        match literal {
            Literal::Text(_) => text(),
            Literal::Bytes | Literal::Built(BuiltValue::Bytes) => bytes(),
            Literal::CText => reference(self.impls.type_of_std("ffi::CStr", Vec::new())),
            Literal::Byte(_) => Ty::Builtin("u8"),
            Literal::Char(_) => Ty::Builtin("char"),
            Literal::Int {
                suffix: Some(own), ..
            }
            | Literal::Float {
                suffix: Some(own), ..
            } => match named(own) {
                Some(ty) => ty,
                None => self.hole(TypeGap::Unread),
            },
            Literal::Int { suffix: None, .. } => match expected.any() {
                Some(ty) if is_int(ty) => ty.clone(),
                Some(Ty::Builtin("char")) => Ty::Builtin("u8"),
                Some(Ty::Pointer(..) | Ty::Function { .. }) => Ty::Builtin("usize"),
                _ => self.hole(TypeGap::Number { is_float: false }),
            },
            Literal::Float { suffix: None, .. } => match expected.any() {
                Some(ty) if is_float(ty) => ty.clone(),
                _ => self.hole(TypeGap::Number { is_float: true }),
            },
            Literal::Bool(_) | Literal::Built(BuiltValue::Flag) => Ty::Builtin("bool"),
            Literal::Built(BuiltValue::Number) => Ty::Builtin("u32"),
            Literal::Built(BuiltValue::Text) => text(),
            Literal::Built(BuiltValue::MaybeText) => {
                let args = vec![Arg::Type(text())];
                self.impls.type_of_std("option::Option", args)
            }
            Literal::Unread => self.hole(TypeGap::Unread),
        }
    }

    /// Of several expressions, one runs.
    fn arms(&mut self, arms: &[ExprId], expected: &Expected, before: Ends) -> Found<Ty> {
        let mut types = Vec::new();
        let mut ends = Ends::Yes;
        for arm in arms {
            self.ends = before;
            types.push(self.expr(*arm, expected)?);
            ends = ends.min(self.ends);
        }
        self.ends = before.max(ends);
        Ok(match arms.is_empty() {
            true => Ty::Never,
            false => self.joined(types, expected),
        })
    }

    fn in_loop(
        &mut self,
        label: Option<Name>,
        body: ExprId,
        expected: Expected,
        is_value: bool,
    ) -> Found<Loop> {
        let before = self.ends;
        self.loops.push(Loop {
            label: label.map(|label| self.code.text(label).to_string()),
            is_loop: true,
            expected: match is_value {
                true => expected,
                false => Expected::Nothing,
            },
            values: Vec::new(),
            has_macro: false,
        });
        self.expr_as(body, Ty::unit())?;
        self.ends = before;
        Ok(self.loops.pop().expect("it was put there above"))
    }

    fn part_of_array(&self, expected: &Expected) -> Expected {
        match expected.any() {
            Some(Ty::Array(part, _) | Ty::Slice(part)) => Expected::Is((**part).clone()),
            Some(hole @ Ty::Open(_)) => Expected::Is(hole.clone()),
            _ => Expected::Nothing,
        }
    }

    fn range(
        &mut self,
        (start, end): (Option<ExprId>, Option<ExprId>),
        has_end: bool,
        expected: &Expected,
    ) -> Found<Ty> {
        let name = match (start, end, has_end) {
            (None, None, _) => return Ok(self.impls.type_of_std("ops::RangeFull", Vec::new())),
            (Some(_), None, _) => "ops::RangeFrom",
            (None, Some(_), false) => "ops::RangeTo",
            (None, Some(_), true) => "ops::RangeToInclusive",
            (Some(_), Some(_), false) => "ops::Range",
            (Some(_), Some(_), true) => "ops::RangeInclusive",
        };
        let of = |ty: Ty| self.impls.type_of_std(name, vec![Arg::Type(ty)]);
        let part = match expected.is() {
            Some(ty @ Ty::Item(_, args)) => match &args[..] {
                [Arg::Type(part)] if *ty == of(part.clone()) => Some(part.clone()),
                _ => None,
            },
            Some(hole @ Ty::Open(_)) => Some(hole.clone()),
            _ => None,
        };
        let mut types = Vec::new();
        for id in start.into_iter().chain(end) {
            types.push(match &part {
                Some(part) => self.expr_as(id, part.clone())?,
                None => self.free(id)?,
            });
        }
        let ty = match part {
            Some(part) => part,
            None => self.joined(types, &Expected::Nothing),
        };
        Ok(self.impls.type_of_std(name, vec![Arg::Type(ty)]))
    }

    // ---- Calls ----

    /// Arguments are converted to `inputs`. What these are is not known for each function.
    fn args(&mut self, args: &[ExprId], inputs: Vec<Ty>) -> Found<()> {
        let is_known = inputs.len() == args.len();
        for (at, arg) in args.iter().enumerate() {
            let input = match is_known {
                true => inputs[at].clone(),
                false => self.hole(TypeGap::Later),
            };
            self.expr_as(*arg, input)?;
        }
        Ok(())
    }

    fn call(&mut self, id: CallId) -> Found<Ty> {
        let call = &self.code[id];
        let (inputs, output) = match &self.code[call.callee] {
            Expr::Path(path) if !self.meant.locals.contains_key(path) => {
                let ty = self.hole(TypeGap::Callee);
                self.exprs[self.code.number_of(call.callee)] = Some(ty);
                match self.value(*path) {
                    Ok(ValueType::Called(Called { inputs, output })) => (inputs, output),
                    Ok(ValueType::Is(ty)) => self.called(&ty),
                    Err(hole) => (Vec::new(), hole),
                }
            }
            _ => {
                let ty = self.free(call.callee)?;
                self.called(&ty)
            }
        };
        self.args(&call.args, inputs)?;
        Ok(output)
    }

    /// What the call of a value gives.
    fn called(&mut self, ty: &Ty) -> (Vec<Ty>, Ty) {
        let mut ty = ty;
        while let Ty::Reference(_, inner) = ty {
            ty = &**inner;
        }
        match ty {
            Ty::Function {
                parameters, output, ..
            } => (parameters.clone(), (**output).clone()),
            Ty::Open(_) => (Vec::new(), ty.clone()),
            _ => (Vec::new(), self.hole(TypeGap::Value)),
        }
    }

    fn method_call(&mut self, id: MethodCallId) -> Found<Ty> {
        let call = &self.code[id];
        let of = self.free(call.of)?;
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
    fn operation(&mut self, of: &Ty, operation: Operation<'_>) -> Found<Ty> {
        if is_hole(of) {
            return Ok(of.clone());
        }
        let Outcome { ty, .. } = self.impls.operation(&self.site, of, operation)?;

        Ok(match ty {
            Answer::All(ty) => self.filled(&ty, TypeGap::Later),
            Answer::AtLeast(some) => match is_hole(&some.found) {
                true => self.doubted(some.gaps()),
                false => {
                    let hole = self.doubted(some.gaps());
                    some.found.with_holes(hole)
                }
            },
        })
    }

    fn operator(&mut self, id: OperatorId) -> Found<Ty> {
        let own = &self.code[id];
        let of = self.free(own.of)?;
        // A shift takes any other number
        let is_same = !matches!(
            own.kind,
            OperatorKind::Math(MathOp::Shl | MathOp::Shr)
                | OperatorKind::MathAssign(MathOp::Shl | MathOp::Shr)
        );
        // The types of both sides come before the operator is looked up.
        let other = match own.other {
            Some(other) => {
                let expected = match own.kind {
                    OperatorKind::Index => Expected::Nothing,
                    _ if !is_same => Expected::Nothing,
                    // As in rustc, only a number says what the other side has to be.
                    _ if is_int(&of) || is_float(&of) => Expected::Hint(of.clone()),
                    _ => Expected::Nothing,
                };
                match self.is_number(other) {
                    true => self.expr(other, &expected)?,
                    false => self.free(other)?,
                }
            }
            None => Ty::unit(),
        };
        match own.kind {
            OperatorKind::Deref => self.operation(&of, Operation::Deref { is_written: false }),
            OperatorKind::Not => self.operation(&of, Operation::Not),
            OperatorKind::Neg => self.operation(&of, Operation::Neg),
            OperatorKind::Index => {
                let at = match self.number(&other) {
                    // Only `usize` is an index that a number can be, for all but maps.
                    Some(false) if self.is_list(&of) => Ty::Builtin("usize"),
                    _ => other,
                };
                self.operation(
                    &of,
                    Operation::Index {
                        at: &at,
                        is_written: false,
                    },
                )
            }
            OperatorKind::Try => {
                let given = Ty::Open(None);
                self.operation(&of, Operation::Try { given: &given })
            }
            OperatorKind::Await => self.operation(&of, Operation::Await),
            OperatorKind::Math(op) => match self.same_number(&of, &other).filter(|_| is_same) {
                Some(ty) => Ok(ty),
                // `level << 1`, with any number behind it
                None if !is_same && is_int(&of) && self.number(&other) == Some(false) => Ok(of),
                None => self.operation(&of, Operation::Math(op, &other)),
            },
            OperatorKind::MathAssign(_) => Ok(Ty::unit()),
            OperatorKind::Equal(_) | OperatorKind::Order(_) => Ok(Ty::Builtin("bool")),
        }
    }

    /// Whether the expression is a number that is written there.
    fn is_number(&self, id: ExprId) -> bool {
        matches!(
            self.code[id],
            Expr::Literal(Literal::Int { .. } | Literal::Float { .. })
        )
    }

    fn is_list(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Slice(_) | Ty::Array(..) => true,
            Ty::Reference(_, inner) => self.is_list(inner),
            _ => false,
        }
    }

    fn literal_of(
        &mut self,
        path: PathId,
        fields: &[(Name, ExprId)],
        rest: Option<ExprId>,
    ) -> Found<Ty> {
        let meant = self.meant;
        let ty = match meant.constructor(path) {
            Ok(own) => self.filled(&own.of, TypeGap::Later),
            Err(gap) => self.hole(gap),
        };
        let types = self.fields_in(path, &ty)?;
        for (name, value) in fields {
            let ty = match &types {
                Ok(types) => field_named(types, self.code.text(*name)),
                Err(hole) => Some(hole.clone()),
            };
            let ty = ty.unwrap_or_else(|| self.hole(TypeGap::Missed));
            self.expr_as(*value, ty)?;
        }
        if let Some(rest) = rest {
            self.expr_as(rest, ty.clone())?;
        }
        Ok(ty)
    }

    // ---- Blocks ----

    fn block_as(&mut self, kind: BlockKind, id: BlockId, expected: &Expected) -> Found<Ty> {
        Ok(match kind {
            BlockKind::Plain | BlockKind::Unsafe | BlockKind::Const => self.block(id, expected)?,
            BlockKind::Labeled(label) => {
                self.loops.push(Loop {
                    label: Some(self.code.text(label).to_string()),
                    is_loop: false,
                    expected: expected.clone(),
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
                self.apart(given.clone(), |typing| {
                    typing.block(id, &Expected::Is(given))
                })?;
                self.hole(TypeGap::Async)
            }
        })
    }

    /// For code with a `return` of its own.
    fn apart<T>(&mut self, given: Ty, run: impl FnOnce(&mut Self) -> Found<T>) -> Found<T> {
        let given = std::mem::replace(&mut self.given, given);
        let loops = std::mem::take(&mut self.loops);
        let ends = std::mem::replace(&mut self.ends, Ends::No);
        let found = run(self)?;
        (self.given, self.loops, self.ends) = (given, loops, ends);
        Ok(found)
    }

    fn block(&mut self, id: BlockId, expected: &Expected) -> Found<Ty> {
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
                    let found = match (value, &written) {
                        (Some(value), Some(ty)) => Some(self.expr_as(*value, ty.clone())?),
                        (Some(value), None) => Some(self.free(*value)?),
                        (None, _) => None,
                    };
                    if let Some(other) = other {
                        let before = self.ends;
                        self.expr_as(*other, Ty::Never)?;
                        self.ends = before;
                    }
                    let ty = match (written, found) {
                        (Some(ty), _) => ty,
                        (None, Some(Ty::Never)) => self.hole(TypeGap::Never),
                        (None, Some(ty)) => ty,
                        (None, None) => self.hole(TypeGap::Later),
                    };
                    self.pat(*pat, &ty, Taken::Moved)?;
                }
                Statement::Expr { code, end } => match end {
                    StatementEnd::Value => tail = Some(self.expr(*code, expected)?),
                    StatementEnd::Block => {
                        self.expr_as(*code, Ty::unit())?;
                    }
                    StatementEnd::Semicolon => {
                        self.free(*code)?;
                    }
                },
                // `macro_rules!`
                Statement::Macro(_) => {}
            }
        }
        self.site = site;
        Ok(match (tail, expected.is(), self.ends) {
            (Some(_), Some(ty), _) => ty.clone(),
            (Some(ty), ..) => self.joined(vec![ty], expected),
            (None, _, Ends::No) => Ty::unit(),
            (None, _, Ends::Yes) => Ty::Never,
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
            self.pat(*pat, &ty, Taken::Moved)?;
        }
        let given = match output {
            Some(ty) => self.written(*ty),
            None => self.hole(TypeGap::Closure),
        };
        let expected = Expected::Is(given.clone());
        self.apart(given, |typing| typing.expr(*body, &expected))?;
        Ok(())
    }

    // ---- Patterns ----

    /// Gives a type to each name in the pattern (`rustc_hir_typeck::pat`).
    fn pat(&mut self, id: PatId, ty: &Ty, taken: Taken) -> Found<()> {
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
                    _ if own.is_ref => Ty::Reference(own.is_mut, ty.clone().into()),
                    // `mut x` takes the value as it is, also behind a `&`.
                    Taken::Borrowed { is_mut } if !own.is_mut => {
                        Ty::Reference(is_mut, ty.clone().into())
                    }
                    Taken::Borrowed { .. } | Taken::Moved => ty.clone(),
                };
                self.locals[code.number_of(*local)] = Some(ty_of_name);
                match inner {
                    Some(inner) => self.pat(*inner, ty, taken),
                    None => Ok(()),
                }
            }
            Pat::TupleStruct(path, parts) => {
                let (ty, taken) = through(ty, taken);
                let fields = self.fields_in(*path, &ty)?;
                let types = fields.map(|fields| fields.into_iter().map(|(_, ty)| ty).collect());
                self.parts(parts, types, taken)
            }
            Pat::Struct(path, parts) => {
                let (ty, taken) = through(ty, taken);
                let fields = self.fields_in(*path, &ty)?;
                for (name, part) in parts {
                    let own = match &fields {
                        Ok(fields) => field_named(fields, code.text(*name)),
                        Err(hole) => Some(hole.clone()),
                    };
                    let own = own.unwrap_or_else(|| self.hole(TypeGap::Missed));
                    self.pat(*part, &own, taken)?;
                }
                Ok(())
            }
            Pat::Tuple(parts) => {
                let (ty, taken) = through(ty, taken);
                let types = match &ty {
                    Ty::Tuple(types) => Ok(types.clone()),
                    _ => Err(self.unknown_part(&ty)),
                };
                self.parts(parts, types, taken)
            }
            Pat::Slice(parts) => {
                let (ty, taken) = through(ty, taken);
                let (part, rest) = match &ty {
                    Ty::Slice(part) => ((**part).clone(), ty.clone()),
                    // The length of the rest is not written anywhere.
                    Ty::Array(part, _) => {
                        let len = Const::Written(format!("{id:?}"));
                        ((**part).clone(), Ty::Array(part.clone(), len))
                    }
                    _ => {
                        let hole = self.unknown_part(&ty);
                        (hole.clone(), hole)
                    }
                };
                for own in parts {
                    let is_rest = match &code[*own] {
                        Pat::Bind { inner, .. } => {
                            inner.is_some_and(|inner| matches!(code[inner], Pat::Rest))
                        }
                        _ => false,
                    };
                    self.pat(*own, if is_rest { &rest } else { &part }, taken)?;
                }
                Ok(())
            }
            Pat::Or(parts) => parts.iter().try_for_each(|part| self.pat(*part, ty, taken)),
            Pat::Ref(inner) => {
                let ty = match ty {
                    Ty::Reference(_, ty) => (**ty).clone(),
                    ty => self.unknown_part(ty),
                };
                self.pat(*inner, &ty, Taken::Moved)
            }
            Pat::Value(value) => self.constant(*value, ty),
            Pat::Range { start, end, .. } => {
                let mut ends = start.iter().chain(end);
                ends.try_for_each(|value| self.constant(*value, ty))
            }
            Pat::Typed(inner, own) => {
                let own = self.written(*own);
                self.pat(*inner, &own, taken)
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
    fn constant(&mut self, id: ExprId, ty: &Ty) -> Found<()> {
        let (ty, _) = through(ty, Taken::Moved);
        match &self.code[id] {
            Expr::Path(path) if !self.meant.values.contains_key(path) => {
                self.exprs[self.code.number_of(id)] = Some(ty);
            }
            _ => {
                self.expr(id, &Expected::Hint(ty))?;
            }
        }
        Ok(())
    }

    /// The hole that a part of a `ty` has.
    fn unknown_part(&mut self, ty: &Ty) -> Ty {
        match ty {
            Ty::Open(_) => ty.clone(),
            // Such as the enum of another package
            Ty::Outside { .. } => self.hole(TypeGap::Package),
            _ => self.hole(TypeGap::Missed),
        }
    }

    /// The fields of `ty` that `path` takes apart, or the hole that each of them has.
    fn fields_in(&mut self, path: PathId, ty: &Ty) -> Found<Result<FieldTypes, Ty>> {
        if is_hole(ty) {
            return Ok(Err(ty.clone()));
        }
        let meant = self.meant;
        let own = match meant.constructor(path) {
            Ok(own) => own,
            Err(gap) => return Ok(Err(self.hole(gap))),
        };
        let Some(fields) = self.impls.fields_of(ty, own.variant.as_deref())? else {
            return Ok(Err(match ty {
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
    fn parts(&mut self, parts: &[PatId], types: Result<Vec<Ty>, Ty>, taken: Taken) -> Found<()> {
        let is_rest = |id: &PatId| matches!(self.code[*id], Pat::Rest);
        let rest = parts.iter().position(is_rest);
        for (at, part) in parts.iter().enumerate() {
            let own = match (&types, rest) {
                (_, Some(rest)) if at == rest => continue,
                (Err(hole), _) => Some(hole.clone()),
                // Counted from the end
                (Ok(types), Some(rest)) if at > rest => {
                    let at = (types.len() + at).checked_sub(parts.len());
                    at.and_then(|at| types.get(at).cloned())
                }
                (Ok(types), _) => types.get(at).cloned(),
            };
            let own = own.unwrap_or_else(|| self.hole(TypeGap::Missed));
            self.pat(*part, &own, taken)?;
        }
        Ok(())
    }
}

/// `ty` without its `&`, as a pattern that is none looks through them.
fn through(ty: &Ty, taken: Taken) -> (Ty, Taken) {
    let (mut ty, mut taken) = (ty, taken);
    while let Ty::Reference(is_mut, inner) = ty {
        let was_mut = match taken {
            Taken::Moved => true,
            Taken::Borrowed { is_mut } => is_mut,
        };
        taken = Taken::Borrowed {
            is_mut: *is_mut && was_mut,
        };
        ty = &**inner;
    }
    (ty.clone(), taken)
}

/// The type of the field with this name or number.
fn field_named(fields: &FieldTypes, name: &str) -> Option<Ty> {
    let number = name.parse::<usize>().ok();
    let mut fields = fields.iter().enumerate();
    let found = fields.find(|(at, (own, _))| match own {
        Some(own) => own == name,
        None => Some(*at) == number,
    });
    found.map(|(_, (_, ty))| ty.clone())
}
