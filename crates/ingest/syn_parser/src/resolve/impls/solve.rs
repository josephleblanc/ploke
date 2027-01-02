//! Whether a type has a trait, as rustc decides it (`rustc_trait_selection::traits::select`).
//!
//! A question is a list of goals. Each is answered by a bound in scope, an impl or a rule of the language, which can lead
//! to more goals. Of several impls, those whose own conditions fail do not count. "No" is only said if every place that
//! can have the impl is known. Everything else is not decided, with the reason.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::RwLock;

use itertools::Itertools;

use super::{
    ImplDef, ImplKey, Impls, VarKind, counts,
    lives::Lives,
    ty::{
        Arg, AssocOf, CallKind, CodeOf, CodeTy, Const, Doubt, Goal, Hole, Leaf, OpaqueId, OpenId,
        ParamKey, PutIn, TraitKey, TraitRef, Ty, TypeKey,
    },
};
use crate::{
    error::SynParserError,
    parser::nodes::{AnyTypeId, TypeDefNode},
    resolve::unresolved::BUILTIN_TYPES,
};

/// How far a question may lead to others inside of each other. rustc stops at 128.
const MAX_DEPTH: usize = 127;

/// So many of them fit into the 2 MB that a thread has, also without optimization. All further ones are on another thread
/// with a stack of `MORE_STACK` bytes.
const ON_OWN_STACK: usize = 24;
const MORE_STACK: usize = 16 << 20;

/// How many goals one question may have in all.
const MAX_WORK: usize = 20_000;

/// How often a value is put in for `T::Item` in one type. Each can have the next one in it.
const MAX_ROUNDS: usize = 48;

/// Where a question ends without an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// At most 127.
    pub depth: usize,
    pub work: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            depth: MAX_DEPTH,
            work: MAX_WORK,
        }
    }
}

/// The steps of one question.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Spent {
    pub work: usize,
    /// The most goals inside of each other.
    pub depth: usize,
}

/// How many types can be in a type. What an associated type stands for can have that type in it again.
pub(super) const MAX_SIZE: usize = 400;

/// The longest tuple for which `std` has impls such as that of `Debug`.
const MAX_TUPLE: usize = 12;

const TUPLE_TRAITS: [&str; 7] = [
    "fmt::Debug",
    "cmp::PartialEq",
    "cmp::Eq",
    "cmp::PartialOrd",
    "cmp::Ord",
    "hash::Hash",
    "default::Default",
];

/// What every `fn(u8) -> u8` has besides.
const FUNCTION_TRAITS: [&str; 7] = [
    "fmt::Debug",
    "fmt::Pointer",
    "cmp::PartialEq",
    "cmp::Eq",
    "cmp::PartialOrd",
    "cmp::Ord",
    "hash::Hash",
];

/// What each number has, whichever it is.
const NUMBER_TRAITS: [&str; 6] = [
    "marker::Sized",
    "marker::Copy",
    "marker::Destruct",
    "marker::PointeeSized",
    "marker::MetaSized",
    "clone::Clone",
];

type Solved<T> = Result<T, SynParserError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Eval {
    Yes,
    No,
    Maybe(Vec<Doubt>),
}

/// What answers a goal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum By {
    /// A bound in scope, or one of `dyn Shape`, `impl Shape` or `<T as Shape>::Unit`.
    Bound,
    Impl(ImplKey),
    Language,
}

pub(super) enum Choice {
    /// It holds if `more` does.
    Found {
        by: By,
        values: Values,
        more: Vec<Goal>,
        /// Whether `more` does, if that is settled already, with all that follows for the unknowns.
        eval: Option<Eval>,
    },
    No,
    Maybe(Vec<Doubt>),
}

/// What the parameters of the chosen impl stand for.
/// Unknowns that are numbers, and whether that is one like `1.0`.
pub(super) type Numbers = HashMap<u32, bool>;
pub(super) type Values = HashMap<ParamKey, Arg>;

#[derive(Clone, PartialEq)]
pub(super) enum AssocValue {
    Known(Ty),
    /// It is some type, and nobody knows which: `T::Unit` for `T: Shape`.
    Fixed,
    /// The type does not have the trait.
    None,
    Unknown(Vec<Doubt>),
}

/// What the bounds in scope say to a question.
enum AmongBounds {
    Chosen(Choice),
    /// The impls have to say it. `global` are the bounds without a parameter of the function that fit, each with whether
    /// something would be learned from it.
    Open {
        doubts: Vec<Doubt>,
        global: Vec<(bool, Ty, TraitRef)>,
    },
}

/// An impl that can be the answer, and what follows for the unknowns if it is.
struct Fitting<'i> {
    def: &'i ImplDef,
    values: Values,
    more: Vec<Goal>,
    /// Doubts about the header itself.
    own: Vec<Doubt>,
    eval: Eval,
    changes: Vec<(u32, Arg)>,
}

#[derive(Clone, Copy)]
pub(super) struct Mark {
    changes: usize,
    doubts: usize,
}

/// The open goals that an answer was found with, as it met them again. One bit for each place in `Solver::open`.
#[derive(Clone, Copy, Default)]
struct Circles {
    to: u128,
    /// Those of `to` for which the answer also depends on which unknowns they are about.
    bound: u128,
}

const _: () = assert!(MAX_DEPTH < 128);

impl Circles {
    fn add(&mut self, other: Circles) {
        self.to |= other.to;
        self.bound |= other.bound;
    }

    /// Those to the first `count` open goals.
    fn below(self, count: usize) -> Self {
        let mask = (1 << count) - 1;
        Self {
            to: self.to & mask,
            bound: self.bound & mask,
        }
    }
}

/// The answer to a goal. Its unknowns are numbered in the order in which they stand in the goal, as rustc does it for its
/// `evaluation_cache`, so that the same question about other unknowns finds it.
#[derive(Clone)]
struct Kept {
    eval: Eval,
    /// It only holds as long as these goals are open (`ProvisionalEvaluationCache` of rustc).
    circles: Circles,
    /// As in [`Settled`].
    needs: usize,
    /// What each unknown of the goal turned out to be.
    values: Vec<Option<Arg>>,
    /// The kinds of the unknowns in `values` that are not in the goal.
    made: Vec<Arg>,
}

struct OpenGoal {
    ty: Ty,
    of_trait: TraitRef,
    /// The goal with its unknowns numbered.
    numbered: Goal,
    /// `Send` and the like hold if nothing speaks against them, so a circle is fine.
    is_auto: bool,
}

pub(super) struct Solver<'s, 'a> {
    impls: &'s Impls<'a>,
    /// What is known of the parameters, with all supertraits.
    known: &'s [Goal],
    /// Whether what is known says nothing of types without parameters.
    pub(super) is_general: bool,
    /// The same of unknowns: it counts for these only, and does not say what they are.
    pub(super) of_vars: Vec<Goal>,
    /// Whether an unknown gets a value only if that follows for sure: `design-inference.md`, R4.
    pub(super) is_strict: bool,
    /// Whether code asks, which compiles. A type of which too little is known is `Sized` then.
    pub(super) is_in_code: bool,
    /// Unknowns that are numbers, and whether that is one like `1.0`.
    numbers: Numbers,
    values: Vec<Option<Arg>>,
    changes: Vec<u32>,
    doubts: Vec<Doubt>,
    open: Vec<OpenGoal>,
    /// Goals without unknowns that are settled.
    settled: HashMap<Goal, Settled<Eval>>,
    /// Goals with unknowns, in the form where these are numbered, and what only holds inside of an open goal.
    kept: HashMap<Goal, Kept>,
    /// The goals in `kept` that only hold for now.
    passing: Vec<Goal>,
    /// The same as `settled` for `<Lamp as Shape>::Unit`.
    settled_assoc: HashMap<AssocOf, Settled<AssocValue>>,
    /// The circles met since the innermost open goal was asked. What is inside of a circle is only true there.
    circles: Circles,
    /// The associated types whose value is looked for, with what they are taken for if the way leads to them again.
    open_values: Vec<(AssocOf, AssocValue)>,
    /// Those of `open_values` that were met again, one bit for each. What follows is only true as long as they are open.
    value_circles: u128,
    depth: usize,
    /// Whether this is the thread with more stack.
    has_more_stack: bool,
    /// The depth that was needed since the innermost question that is kept was asked. Above the limit if it was cut off.
    needed: usize,
    pub(super) spent: Spent,
}

/// An answer, and how many goals inside of each other it takes to find it. It is only used where a question may still lead so
/// far, as in the global cache of rustc (`required_depth`, `rustc_type_ir/src/search_graph/global_cache.rs`). Else a
/// question would end too early or not by what was asked before, and bodies are done in parallel. `Limits::work` has the
/// same problem: a question can get to an end with fewer goals if others are answered already. No question in ploke takes
/// so many.
#[derive(Clone)]
struct Settled<T> {
    found: T,
    needs: usize,
}

/// Answers that hold in all code: about types without parameters. Bodies are done in parallel, and ask the same again. An
/// answer also depends on how it is asked ([`Solver::is_strict`], [`Solver::is_in_code`]), so each way has its own. Else
/// it would depend on which body asks first.
#[derive(Default)]
pub(super) struct Shared([Answers; 4]);

#[derive(Default)]
struct Answers {
    settled: RwLock<HashMap<Goal, Settled<Eval>>>,
    assoc: RwLock<HashMap<AssocOf, Settled<AssocValue>>>,
}

/// Whether a number that is written without its type can have this one.
fn can_be_number(ty: &Ty, is_float: bool) -> bool {
    match ty {
        Ty::Builtin("str" | "bool" | "char") => false,
        Ty::Builtin(name) => name.starts_with('f') == is_float,
        // Any of these can have another name for a number.
        Ty::Outside { .. } | Ty::Open(_) | Ty::Assoc(_) | Ty::Var(_) => true,
        _ => false,
    }
}

/// Whether nothing in the type has a meaning only in one place. Each body numbers its own unknowns.
pub(super) fn is_same_everywhere(ty: &Ty) -> bool {
    !ty.any(&mut |part| {
        matches!(
            part,
            Ty::Param(_)
                | Ty::Assoc(_)
                | Ty::Var(_)
                | Ty::Open(Some(OpenId::Code(_) | OpenId::InCode(_)))
        ) || part.consts().iter().any(|value| value.is_in_code())
    })
}

/// Another question can get to an end where this one had to stop.
pub(super) fn has_end(doubts: &[Doubt]) -> bool {
    !doubts.contains(&Doubt::TooDeep)
}

fn add_doubts(all: &mut Vec<Doubt>, more: impl IntoIterator<Item = Doubt>) {
    for doubt in more {
        if !all.contains(&doubt) {
            all.push(doubt);
        }
    }
}

impl<'s, 'a> Solver<'s, 'a> {
    pub(super) fn new(impls: &'s Impls<'a>, known: &'s [Goal]) -> Self {
        Self {
            impls,
            known,
            is_general: known.iter().all(|goal| match goal {
                Goal::Has(ty, _) => !is_same_everywhere(ty),
                Goal::Equal(of, _) => !is_same_everywhere(&of.subject),
                Goal::Unknown(_) => false,
            }),
            of_vars: Vec::new(),
            is_strict: false,
            is_in_code: false,
            numbers: HashMap::new(),
            values: Vec::new(),
            changes: Vec::new(),
            doubts: Vec::new(),
            open: Vec::new(),
            settled: HashMap::new(),
            kept: HashMap::new(),
            passing: Vec::new(),
            settled_assoc: HashMap::new(),
            circles: Circles::default(),
            open_values: Vec::new(),
            value_circles: 0,
            depth: 0,
            has_more_stack: false,
            needed: 0,
            spent: Spent::default(),
        }
    }

    /// An unknown that can be what the parameter `of` can be.
    pub(super) fn new_var_for(&mut self, of: &Arg) -> Arg {
        self.values.push(None);
        let var = self.values.len() as u32 - 1;
        match of {
            // What is open by its kind is no parameter, and never asked for.
            Arg::Type(_) | Arg::Open(_) => Arg::Type(Ty::Var(var)),
            Arg::Const(_) => Arg::Const(Const::Var(var)),
        }
    }

    /// The unknowns of whoever asks, from 0. They have to be the first ones.
    pub(super) fn add_vars(&mut self, vars: &[VarKind]) {
        assert!(
            self.values.is_empty(),
            "the numbers are those of the question"
        );
        self.values = vec![None; vars.len()];
        for (kind, var) in vars.iter().zip(0..) {
            match kind {
                VarKind::Int => self.numbers.insert(var, false),
                VarKind::Float => self.numbers.insert(var, true),
                VarKind::Any | VarKind::Const => None,
            };
        }
    }

    /// `ty` with an unknown for each `_` in it, and for each argument that is not written. Not for `ty` itself.
    pub(super) fn open_as_vars(&mut self, ty: &Ty) -> Ty {
        match ty {
            Ty::Open(_) => ty.clone(),
            ty => self.open_inside(ty),
        }
    }

    /// [`Self::open_as_vars`] for the arguments of a trait.
    pub(super) fn open_trait_as_vars(&mut self, of: &TraitRef) -> TraitRef {
        let args = of.args.iter().map(|arg| match arg {
            Arg::Type(ty) => Arg::Type(self.open_inside(ty)),
            Arg::Const(value) => {
                let var = self.var_for(Hole::Const(value));
                var.unwrap_or_else(|| arg.clone())
            }
            Arg::Open(_) => arg.clone(),
        });
        of.with_args(args.collect())
    }

    fn open_inside(&mut self, ty: &Ty) -> Ty {
        let own = RefCell::new(self);
        ty.put_in(&|hole| own.borrow_mut().var_for(hole))
    }

    fn var_for(&mut self, hole: Hole<'_>) -> Option<Arg> {
        match hole {
            Hole::Type(ty @ Ty::Open(None | Some(OpenId::Written(AnyTypeId::Inferred(_))))) => {
                Some(self.new_var_for(&Arg::Type(ty.clone())))
            }
            Hole::Const(value @ Const::Open(None)) => {
                Some(self.new_var_for(&Arg::Const(value.clone())))
            }
            // `<_ as Shape>::Unit` stays as it is.
            Hole::Type(ty @ Ty::Assoc(_)) => Some(Arg::Type(ty.clone())),
            Hole::Type(_) | Hole::Const(_) => None,
        }
    }

    /// What holds where it is asked.
    pub(super) fn goals(&self) -> &'s [Goal] {
        self.known
    }

    pub(super) fn mark(&self) -> Mark {
        Mark {
            changes: self.changes.len(),
            doubts: self.doubts.len(),
        }
    }

    /// Whether what fits since then does so without a doubt.
    pub(super) fn is_sure_since(&self, mark: Mark) -> bool {
        self.doubts.len() == mark.doubts
    }

    pub(super) fn undo(&mut self, mark: Mark) {
        for var in self.changes.drain(mark.changes..) {
            self.values[var as usize] = None;
        }
        self.doubts.truncate(mark.doubts);
    }

    /// The same as `undo`, and returns what was undone, for `set`.
    fn take_back(&mut self, mark: Mark) -> Vec<(u32, Arg)> {
        let changes = self.changes[mark.changes..].iter();
        let changes = changes.map(|var| {
            let value = self.values[*var as usize].clone();
            (*var, value.expect("a change gave it a value"))
        });
        let changes = changes.collect();
        self.undo(mark);
        changes
    }

    fn set(&mut self, var: u32, value: Arg) {
        self.values[var as usize] = Some(value);
        self.changes.push(var);
    }

    // ---- Types with unknowns ----

    /// `ty`, or what is known of it if it is an unknown.
    fn head(&self, ty: &Ty) -> Ty {
        let mut ty = ty;
        while let Ty::Var(var) = ty
            && let Some(Arg::Type(known)) = &self.values[*var as usize]
        {
            ty = known;
        }
        ty.clone()
    }

    fn head_const(&self, value: &Const) -> Const {
        let mut value = value;
        while let Const::Var(var) = value
            && let Some(Arg::Const(known)) = &self.values[*var as usize]
        {
            value = known;
        }
        value.clone()
    }

    pub(super) fn known_of(&self, leaf: Leaf<'_>) -> Option<Arg> {
        let (Leaf::Var(var) | Leaf::ConstVar(var)) = leaf else {
            return None;
        };
        Some(match self.values[var as usize].as_ref()? {
            Arg::Type(ty) => Arg::Type(self.resolve(ty)),
            Arg::Const(value) => Arg::Const(self.head_const(value)),
            Arg::Open(id) => Arg::Open(*id),
        })
    }

    /// `ty` with everything put in that is known by now.
    pub(super) fn resolve(&self, ty: &Ty) -> Ty {
        ty.replace(&|leaf| self.known_of(leaf))
    }

    pub(super) fn resolve_arg(&self, arg: &Arg) -> Arg {
        arg.replace(&|leaf| self.known_of(leaf))
    }

    pub(super) fn resolve_goal(&self, goal: &Goal) -> Goal {
        goal.replace(&|leaf| self.known_of(leaf))
    }

    /// Makes `a` and `b` equal. `None` if they never are, or else the doubts about it.
    pub(super) fn equate(&mut self, a: &Ty, b: &Ty) -> Solved<Option<Vec<Doubt>>> {
        let before = self.doubts.len();
        let is_same = self.unify(a, b)?;
        let doubts = self.doubts.split_off(before);
        Ok(is_same.then_some(doubts))
    }

    pub(super) fn equate_arg(&mut self, a: &Arg, b: &Arg) -> Solved<Option<Vec<Doubt>>> {
        let before = self.doubts.len();
        let is_same = self.unify_args(std::slice::from_ref(a), std::slice::from_ref(b))?;
        let doubts = self.doubts.split_off(before);
        Ok(is_same.then_some(doubts))
    }

    /// Whether `ty` or what is behind this reference is a number of which only `1` or `1.0` is known.
    pub(super) fn is_open_number(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Reference(_, inner) => self.is_open_number(inner),
            Ty::Var(var) => self.numbers.contains_key(var),
            _ => false,
        }
    }

    fn unify(&mut self, a: &Ty, b: &Ty) -> Solved<bool> {
        let (a, b) = (self.head(a), self.head(b));
        Ok(match (&a, &b) {
            (Ty::Var(a), Ty::Var(b)) => {
                // The newer one is the older one, so that a question keeps its unknowns.
                let (new, old) = (*a.max(b), *a.min(b));
                match (self.numbers.get(&new), self.numbers.get(&old)) {
                    _ if a == b => {}
                    (Some(own), Some(other)) if own != other => return Ok(false),
                    (Some(_), None) => self.set(old, Arg::Type(Ty::Var(new))),
                    _ => self.set(new, Arg::Type(Ty::Var(old))),
                }
                true
            }
            (Ty::Var(var), other) | (other, Ty::Var(var)) => {
                let other = self.resolve(other);
                if self.numbers.contains_key(var)
                    && let Ty::Assoc(of) = &other
                {
                    match self.value_of(of)? {
                        // It can be an unknown number too.
                        AssocValue::Known(ty) => return self.unify(&Ty::Var(*var), &ty),
                        // `T::Item` is a type of its own here, and no number.
                        AssocValue::Fixed | AssocValue::None => return Ok(false),
                        AssocValue::Unknown(_) => {}
                    }
                }
                if let Some(is_float) = self.numbers.get(var)
                    && !can_be_number(&other, *is_float)
                {
                    return Ok(false);
                }
                if other.any(&mut |ty| *ty == Ty::Var(*var)) {
                    return Ok(false);
                }
                self.set(*var, Arg::Type(other));
                true
            }
            (Ty::Assoc(own), Ty::Assoc(other)) if self.is_same_assoc(own, other)? => true,
            (Ty::Assoc(of), other) | (other, Ty::Assoc(of)) => match self.value_of(of)? {
                // The value can have the same associated type in it: `type Out = <T as Shape>::Out`.
                AssocValue::Known(ty) => {
                    self.depth += 1;
                    let is_same = self.with_stack(|solver| solver.unify(&ty, other));
                    self.depth -= 1;
                    is_same?
                }
                AssocValue::None => false,
                AssocValue::Fixed => match other {
                    Ty::Assoc(of) => match self.value_of(of)? {
                        AssocValue::Known(ty) => self.unify(&a, &ty)? || self.unify(&b, &ty)?,
                        AssocValue::Unknown(doubts) => self.doubt_all(doubts),
                        AssocValue::Fixed | AssocValue::None => false,
                    },
                    Ty::Open(id) => self.doubt(Doubt::Type(*id)),
                    _ => false,
                },
                AssocValue::Unknown(doubts) => self.doubt_all(doubts),
            },
            (Ty::Open(Some(a)), Ty::Open(Some(b))) if a == b => true,
            (Ty::Open(id), _) | (_, Ty::Open(id)) => self.doubt(Doubt::Type(*id)),
            (Ty::Param(a), Ty::Param(b)) => a == b,
            (Ty::Opaque(a, _), Ty::Opaque(b, _)) => a == b,
            (Ty::Param(_) | Ty::Opaque(..), _) | (_, Ty::Param(_) | Ty::Opaque(..)) => false,
            (Ty::Item(a, own), Ty::Item(b, other)) => a == b && self.unify_args(own, other)?,
            (Ty::Item(TypeKey::Own(_), _), Ty::Outside { .. })
            | (Ty::Outside { .. }, Ty::Item(TypeKey::Own(_), _)) => false,
            (
                Ty::Outside {
                    path: a, args: own, ..
                },
                Ty::Outside {
                    path: b,
                    args: other,
                    ..
                },
            ) if a == b && own.len() == other.len() => {
                let mark = self.mark();
                self.unify_args(own, other)? || {
                    // `type Any<T> = u8` has the same meaning for all arguments.
                    self.undo(mark);
                    self.doubt(Doubt::Paths(a.clone(), b.clone()))
                }
            }
            (Ty::Outside { path, .. }, other) | (other, Ty::Outside { path, .. }) => {
                let other = match other {
                    Ty::Outside { path, .. } => path.clone(),
                    _ => Vec::new(),
                };
                self.doubt(Doubt::Paths(path.clone(), other))
            }
            (Ty::Builtin(a), Ty::Builtin(b)) => a == b,
            (Ty::Reference(a, own), Ty::Reference(b, other))
            | (Ty::Pointer(a, own), Ty::Pointer(b, other)) => a == b && self.unify(own, other)?,
            (Ty::Slice(a), Ty::Slice(b)) => self.unify(a, b)?,
            (Ty::Array(a, own), Ty::Array(b, other)) => {
                self.unify_consts(own, other) && self.unify(a, b)?
            }
            (Ty::Tuple(a), Ty::Tuple(b)) => self.unify_all(a, b)?,
            (
                Ty::Function {
                    parameters: a,
                    output: own,
                    is_unsafe,
                    is_variadic,
                    abi,
                    lives,
                },
                Ty::Function {
                    parameters: b,
                    output: other,
                    is_unsafe: b_unsafe,
                    is_variadic: b_variadic,
                    abi: b_abi,
                    lives: b_lives,
                },
            ) => {
                is_unsafe == b_unsafe
                    && is_variadic == b_variadic
                    && abi == b_abi
                    && self.unify_all(a, b)?
                    && self.unify(own, other)?
                    && (Lives::are_same(*lives, *b_lives) || self.doubt(Doubt::Lifetimes))
            }
            (Ty::Code(a), Ty::Code(b)) => {
                a.id == b.id
                    && self.unify_args(&a.args, &b.args)?
                    && self.unify(&a.output, &b.output)?
                    && self.unify_all(&a.inputs, &b.inputs)?
            }
            (Ty::Never, Ty::Never) => true,
            (Ty::Object(a), Ty::Object(b)) => self.unify_objects(a, b)?,
            _ => false,
        })
    }

    fn unify_all(&mut self, a: &[Ty], b: &[Ty]) -> Solved<bool> {
        if a.len() != b.len() {
            return Ok(false);
        }
        for (a, b) in a.iter().zip(b) {
            if !self.unify(a, b)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn unify_args(&mut self, a: &[Arg], b: &[Arg]) -> Solved<bool> {
        if a.len() != b.len() {
            return Ok(false);
        }
        for pair in a.iter().zip(b) {
            let is_same = match pair {
                (Arg::Type(a), Arg::Type(b)) => self.unify(a, b)?,
                (Arg::Const(a), Arg::Const(b)) => self.unify_consts(a, b),
                (Arg::Open(Some(a)), Arg::Open(Some(b))) if a == b && *a != OpenId::Unread => true,
                (Arg::Type(Ty::Open(id)) | Arg::Open(id), _)
                | (_, Arg::Type(Ty::Open(id)) | Arg::Open(id)) => self.doubt(Doubt::Type(*id)),
                // The code compiles, so ploke has misread one of them.
                (Arg::Type(_), Arg::Const(_)) | (Arg::Const(_), Arg::Type(_)) => {
                    self.doubt(Doubt::Kinds)
                }
            };
            if !is_same {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn unify_consts(&mut self, a: &Const, b: &Const) -> bool {
        let (a, b) = (self.head_const(a), self.head_const(b));
        match (&a, &b) {
            (Const::Var(a), Const::Var(b)) => {
                if a != b {
                    self.set(*a.max(b), Arg::Const(Const::Var(*a.min(b))));
                }
                true
            }
            (Const::Var(var), other) | (other, Const::Var(var)) => {
                self.set(*var, Arg::Const(other.clone()));
                true
            }
            (Const::Open(Some(a)), Const::Open(Some(b))) if a == b && *a != OpenId::Unread => true,
            // Why a body does not know it is told like that of a type.
            (Const::Open(Some(id @ OpenId::Code(_))), _)
            | (_, Const::Open(Some(id @ OpenId::Code(_)))) => self.doubt(Doubt::Type(Some(*id))),
            (Const::Open(_), _) | (_, Const::Open(_)) => self.doubt(Doubt::Consts(a, b)),
            (Const::Param(a), Const::Param(b)) => a == b,
            (Const::Value(own), Const::Value(other)) => match own.compare(other) {
                Some(is_same) => is_same,
                None => self.doubt(Doubt::Consts(a, b)),
            },
            (Const::Item(own), Const::Item(other)) => {
                own == other || self.doubt(Doubt::Consts(a, b))
            }
            // The code around has to work for each value of its parameter.
            (Const::Param(_), Const::Value(_)) | (Const::Value(_), Const::Param(_)) => false,
            (Const::Item(_), Const::Param(_) | Const::Value(_))
            | (Const::Param(_) | Const::Value(_), Const::Item(_)) => {
                self.doubt(Doubt::Consts(a, b))
            }
        }
    }

    /// `dyn Shape<Unit = u8> + Send`: the same traits with the same arguments, in any order.
    fn unify_objects(&mut self, a: &[Goal], b: &[Goal]) -> Solved<bool> {
        for (own, others) in [(a, b), (b, a)] {
            for goal in own {
                let mut has_same = false;
                for other in others {
                    let is_same = match (goal, other) {
                        (Goal::Has(_, a), Goal::Has(_, b)) => {
                            self.unify_traits(a, b)?
                                && (Lives::are_same(a.lives, b.lives)
                                    || self.doubt(Doubt::Lifetimes))
                        }
                        (Goal::Equal(a, own), Goal::Equal(b, other)) => {
                            a.name == b.name
                                && self.unify_traits(&a.of_trait, &b.of_trait)?
                                && self.unify(own, other)?
                        }
                        (Goal::Unknown(doubt), _) | (_, Goal::Unknown(doubt)) => {
                            self.doubt(doubt.clone())
                        }
                        _ => false,
                    };
                    if is_same {
                        has_same = true;
                        break;
                    }
                }
                if !has_same {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    fn unify_traits(&mut self, a: &TraitRef, b: &TraitRef) -> Solved<bool> {
        let mut args = (&a.args[..], &b.args[..]);
        if a.key.is_unread() || b.key.is_unread() {
            // `impl other::BitOr for Lamp`: only that package knows the defaults.
            let least = args.0.len().min(args.1.len());
            args = (&args.0[..least], &args.1[..least]);
        }
        Ok(self.is_same_trait(&a.key, &b.key) && self.unify_args(args.0, args.1)?)
    }

    /// Whether what is known of `bound` holds for `of_trait` too.
    fn unify_bound(&mut self, bound: &TraitRef, of_trait: &TraitRef) -> Solved<bool> {
        Ok(self.unify_traits(bound, of_trait)?
            && (of_trait.is_met_by(bound.lives) || self.doubt(Doubt::Lifetimes)))
    }

    fn is_same_trait(&mut self, a: &TraitKey, b: &TraitKey) -> bool {
        match (a, b) {
            (TraitKey::Unnamed(id), _) | (_, TraitKey::Unnamed(id)) => {
                self.doubt(Doubt::Type(id.map(OpenId::Written)))
            }
            (TraitKey::Outside { path: a }, TraitKey::Outside { path: b }) => {
                a == b || self.doubt(Doubt::Paths(a.clone(), b.clone()))
            }
            // It can pass on a trait of `std` with another name, or have it above its own. See `Impls::has_items_of`.
            (TraitKey::Outside { path }, TraitKey::Std(id))
            | (TraitKey::Std(id), TraitKey::Outside { path }) => {
                let known = self.impls.links.known.trait_of(*id);
                self.doubt(Doubt::Paths(path.clone(), known.shown_path()))
            }
            _ => a == b,
        }
    }

    fn is_same_assoc(&mut self, a: &AssocOf, b: &AssocOf) -> Solved<bool> {
        if a.name != b.name || a.of_trait.key != b.of_trait.key {
            return Ok(false);
        }
        let mark = self.mark();
        let is_same = self.unify(&a.subject, &b.subject)?
            && self.unify_args(&a.of_trait.args, &b.of_trait.args)?
            && self.changes.len() == mark.changes
            && self.doubts.len() == mark.doubts;
        self.undo(mark);
        Ok(is_same)
    }

    fn doubt(&mut self, doubt: Doubt) -> bool {
        self.doubt_all([doubt])
    }

    /// For now, taken as equal.
    fn doubt_all(&mut self, doubts: impl IntoIterator<Item = Doubt>) -> bool {
        self.doubts.extend(doubts);
        true
    }

    // ---- Goals ----

    /// Works on `goals` until all hold, one fails, or nothing more follows.
    pub(super) fn prove(&mut self, goals: Vec<Goal>) -> Solved<Eval> {
        // Each with what was known of it when it was asked last, and the doubts that it had then.
        let mut waiting: Vec<_> = goals.into_iter().map(|goal| (goal, None)).collect();
        loop {
            let mut has_asked = false;
            let mut left = Vec::new();
            for (goal, last) in waiting {
                // Another name for an unknown is no news.
                let mut vars = Vec::new();
                let now = std::iter::once(&goal).chain(&self.of_vars);
                let now = now.map(|goal| numbered(&self.resolve_goal(goal), &mut vars));
                let now: Vec<_> = now.collect();
                let last = match last {
                    Some((then, doubts)) if then == now => (then, doubts),
                    _ => {
                        has_asked = true;
                        match self.prove_one(&goal)? {
                            Eval::Yes => continue,
                            Eval::No => return Ok(Eval::No),
                            Eval::Maybe(doubts) => (now, doubts),
                        }
                    }
                };
                left.push((goal, Some(last)));
            }
            if left.is_empty() {
                return Ok(Eval::Yes);
            }
            if !has_asked {
                let mut doubts = Vec::new();
                for (_, last) in left {
                    add_doubts(&mut doubts, last.into_iter().flat_map(|(_, doubts)| doubts));
                }
                return Ok(Eval::Maybe(doubts));
            }
            waiting = left;
        }
    }

    fn shared(&self) -> &'s Answers {
        let way = usize::from(self.is_strict) * 2 + usize::from(self.is_in_code);
        &self.impls.shared.0[way]
    }

    /// Counts a step. Whether it may be taken.
    fn has_steps(&mut self) -> bool {
        self.spent.work += 1;
        self.spent.depth = self.spent.depth.max(self.depth);
        let limits = self.impls.limits;
        let may_go_on = self.depth < limits.depth && self.spent.work < limits.work;
        self.needed = self.needed.max(match may_go_on {
            true => self.depth + 1,
            false => limits.depth + 1,
        });
        may_go_on
    }

    /// Whether an answer may be used here that takes so many goals inside of each other.
    fn may_use(&mut self, needs: usize) -> bool {
        let needed = self.depth + needs;
        if needed > self.impls.limits.depth {
            return false;
        }
        self.needed = self.needed.max(needed);
        true
    }

    /// What the question took that is asked at `depth`, if it was not cut off. `outer` was needed before it.
    fn needs_since(&mut self, depth: usize, outer: usize) -> Option<usize> {
        let needed = self.needed;
        self.needed = outer.max(needed);
        (needed <= self.impls.limits.depth).then(|| needed - depth)
    }

    /// What `ask` says, on a larger stack if this one is used up (`ensure_sufficient_stack` of rustc). Few questions go so
    /// deep.
    fn with_stack<T: Send>(
        &mut self,
        ask: impl FnOnce(&mut Self) -> Solved<T> + Send,
    ) -> Solved<T> {
        if self.has_more_stack || self.depth < ON_OWN_STACK {
            return ask(self);
        }
        self.has_more_stack = true;
        let found = std::thread::scope(|scope| {
            let thread = std::thread::Builder::new().stack_size(MORE_STACK);
            let found = thread.spawn_scoped(scope, || ask(self));
            let found = found.expect("the system gives a thread").join();
            found.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        });
        self.has_more_stack = false;
        found
    }

    fn prove_one(&mut self, goal: &Goal) -> Solved<Eval> {
        if !self.has_steps() {
            return Ok(Eval::Maybe(vec![Doubt::TooDeep]));
        }
        self.with_stack(|solver| solver.prove_inside(goal))
    }

    fn prove_inside(&mut self, goal: &Goal) -> Solved<Eval> {
        self.depth += 1;
        let found = match goal {
            Goal::Has(ty, of_trait) => self.prove_trait(ty, of_trait),
            Goal::Equal(of, ty) => self.prove_equal(of, ty),
            Goal::Unknown(doubt) => Ok(Eval::Maybe(vec![doubt.clone()])),
        };
        self.depth -= 1;
        found
    }

    fn prove_equal(&mut self, of: &AssocOf, ty: &Ty) -> Solved<Eval> {
        counts::count(counts::counter(7));
        let whole = Ty::Assoc(Box::new(of.clone()));
        let value = match self.value_of(of)? {
            AssocValue::Known(value) => value,
            AssocValue::Fixed => self.resolve(&whole),
            AssocValue::None => return Ok(Eval::No),
            AssocValue::Unknown(doubts) => return Ok(Eval::Maybe(doubts)),
        };
        let mark = self.mark();
        Ok(match self.equate(&value, ty)? {
            Some(doubts) if doubts.is_empty() => Eval::Yes,
            Some(doubts) => {
                self.undo(mark);
                Eval::Maybe(doubts)
            }
            None => {
                self.undo(mark);
                Eval::No
            }
        })
    }

    fn prove_trait(&mut self, ty: &Ty, of_trait: &TraitRef) -> Solved<Eval> {
        counts::count(counts::counter(1));
        let (ty, of_trait) = self.settled(ty, of_trait)?;
        let goal = ty.clone().has(of_trait.clone());
        if let Some(known) = self.settled.get(&goal).cloned()
            && self.may_use(known.needs)
        {
            counts::count(counts::counter(2));
            return Ok(known.found);
        }
        let is_shared = self.is_general && self.of_vars.is_empty() && {
            !goal.has(&mut |part| !is_same_everywhere(part))
                && !of_trait.args.iter().any(|arg| match arg {
                    Arg::Type(_) => false,
                    Arg::Const(value) => {
                        matches!(value, Const::Param(_) | Const::Var(_)) || value.is_in_code()
                    }
                    Arg::Open(id) => matches!(id, Some(OpenId::Code(_) | OpenId::InCode(_))),
                })
        };
        if is_shared {
            let settled = self.shared().settled.read().expect("no panic");
            let known = settled.get(&goal).cloned();
            drop(settled);
            if let Some(known) = known
                && self.may_use(known.needs)
            {
                counts::count(counts::counter(3));
                return Ok(known.found);
            }
        }
        if ty.size() > MAX_SIZE {
            return Ok(Eval::Maybe(vec![Doubt::TooDeep]));
        }
        let mut circle = self.open.iter();
        let circle = circle.rposition(|goal| goal.ty == ty && goal.of_trait == of_trait);
        if let Some(at) = circle {
            self.circles.add(Circles {
                to: 1 << at,
                bound: (goal.has_vars() as u128) << at,
            });
            counts::count(counts::counter(5));
            // Two types that nobody knows can be different ones.
            if goal.has(&mut |ty| matches!(ty, Ty::Open(None | Some(OpenId::Unread)))) {
                return Ok(Eval::Maybe(vec![Doubt::Type(None)]));
            }
            return Ok(match self.open[at..].iter().all(|goal| goal.is_auto) {
                true => Eval::Yes,
                false => Eval::No,
            });
        }
        let mut vars = Vec::new();
        let numbered = numbered(&goal, &mut vars);
        // The same about other unknowns, which leads to itself without an end.
        let mut circle = self.open.iter();
        if let Some(at) = circle.rposition(|open| open.numbered == numbered) {
            self.circles.add(Circles {
                to: 1 << at,
                bound: 0,
            });
            return Ok(Eval::Maybe(vec![Doubt::Circle]));
        }
        // A number can be less than another unknown can.
        let is_kept = self.of_vars.is_empty() && self.numbers.is_empty();
        if is_kept
            && let Some(kept) = self.kept.get(&numbered).cloned()
            && self.may_use(kept.needs)
        {
            counts::count(counts::counter(4));
            self.circles.add(kept.circles);
            return Ok(self.answer(kept, vars));
        }
        let is_auto = match of_trait.key {
            TraitKey::Std(id) => {
                self.impls.links.known.trait_of(id).is_auto || id == self.impls.links.known.sized()
            }
            _ => false,
        };
        self.open.push(OpenGoal {
            ty: ty.clone(),
            of_trait: of_trait.clone(),
            numbered: numbered.clone(),
            is_auto,
        });
        counts::count(counts::counter(6));
        let outer = std::mem::take(&mut self.circles);
        let outer_values = std::mem::take(&mut self.value_circles);
        let outer_needed = std::mem::replace(&mut self.needed, self.depth);
        let found = match self.choose_among(&ty, &of_trait)? {
            Choice::Found {
                eval: Some(eval), ..
            } => eval,
            Choice::Found { more, .. } => self.prove(more)?,
            Choice::No => Eval::No,
            Choice::Maybe(doubts) => Eval::Maybe(doubts),
        };
        self.open.pop();
        let needs = self.needs_since(self.depth, outer_needed);
        let found = self.without_inner(found, &vars);
        let at = self.open.len();
        let kept = &mut self.kept;
        self.passing.retain(|goal| {
            let is_open = kept[goal].circles.to >> at == 0;
            if !is_open {
                kept.remove(goal);
            }
            is_open
        });
        let circles = self.circles.below(at);
        self.circles = outer;
        self.circles.add(circles);
        let is_passing = self.value_circles != 0;
        self.value_circles |= outer_values;
        let has_end = !matches!(&found, Eval::Maybe(doubts) if !has_end(doubts));
        let Some(needs) = needs else {
            return Ok(found);
        };
        if !is_kept || !has_end || circles.bound != 0 || is_passing {
            return Ok(found);
        }
        if circles.to != 0 || goal.has_vars() {
            let kept = self.keep(&found, vars, (circles, needs));
            let before = self.kept.insert(numbered.clone(), kept);
            // It can be there already, with an answer that goes too deep for here.
            if circles.to != 0 && before.is_none_or(|before| before.circles.to == 0) {
                self.passing.push(numbered);
            }
        } else if is_shared {
            let mut settled = self.shared().settled.write().expect("no panic");
            let found = found.clone();
            settled.insert(goal, Settled { found, needs });
        } else {
            let found = found.clone();
            self.settled.insert(goal, Settled { found, needs });
        }
        Ok(found)
    }

    /// Nobody outside can say more of an unknown that is neither in the goal nor in what its unknowns turned out to be. Without
    /// a name for each, the same reason is there once and not once for each way that led to it.
    fn without_inner(&self, eval: Eval, vars: &[Arg]) -> Eval {
        match eval {
            Eval::Maybe(doubts) => Eval::Maybe(self.doubts_without_inner(&doubts, vars)),
            _ => eval,
        }
    }

    fn doubts_without_inner(&self, doubts: &[Doubt], vars: &[Arg]) -> Vec<Doubt> {
        let mut outer = Vec::new();
        for var in vars {
            numbered(&self.resolve_arg(var), &mut outer);
        }
        let close = |doubt: &Doubt| {
            let doubt = doubt.replace(&|leaf| self.known_of(leaf));
            doubt.replace(&|leaf| {
                let (var, closed) = match leaf {
                    Leaf::Var(var) => (Arg::Type(Ty::Var(var)), Arg::Type(Ty::Open(None))),
                    Leaf::ConstVar(var) => {
                        (Arg::Const(Const::Var(var)), Arg::Const(Const::Open(None)))
                    }
                    Leaf::Param(_) => return None,
                };
                (!outer.contains(&var)).then_some(closed)
            })
        };
        let mut closed = Vec::new();
        add_doubts(&mut closed, doubts.iter().map(close));
        closed
    }

    /// `eval` and what is known by now of the unknowns `vars` of the goal.
    fn keep(&self, eval: &Eval, mut vars: Vec<Arg>, (circles, needs): (Circles, usize)) -> Kept {
        let own = vars.clone();
        let values = own.iter().map(|var| {
            let value = self.resolve_arg(var);
            (value != *var).then(|| numbered(&value, &mut vars))
        });
        let values = values.collect();
        let eval = eval.each_doubt(|doubt| {
            let doubt = doubt.replace(&|leaf| self.known_of(leaf));
            numbered(&doubt, &mut vars)
        });
        let made = vars.split_off(own.len());
        Kept {
            eval,
            circles,
            needs,
            values,
            made,
        }
    }

    /// The answer of an equal goal, put in for the unknowns `vars` of this one.
    fn answer(&mut self, kept: Kept, mut vars: Vec<Arg>) -> Eval {
        for of in &kept.made {
            let var = self.new_var_for(of);
            vars.push(var);
        }
        for (at, value) in kept.values.iter().enumerate() {
            let (Some(value), Arg::Type(Ty::Var(var)) | Arg::Const(Const::Var(var))) =
                (value, &vars[at])
            else {
                continue;
            };
            self.set(*var, value.replace(&|leaf| named_by(&vars, leaf)));
        }
        let named = |doubt: &Doubt| doubt.replace(&|leaf| named_by(&vars, leaf));
        kept.eval.each_doubt(named)
    }

    /// The question with everything put in that is known, also for `<T as Shape>::Unit`.
    fn settled(&mut self, ty: &Ty, of_trait: &TraitRef) -> Solved<(Ty, TraitRef)> {
        let ty = self.normal(ty)?;
        let mut args = Vec::new();
        for arg in &of_trait.args {
            args.push(match arg {
                Arg::Type(ty) => Arg::Type(self.normal(ty)?),
                Arg::Const(value) => Arg::Const(self.head_const(value)),
                Arg::Open(id) => Arg::Open(*id),
            });
        }
        Ok((ty, of_trait.with_args(args)))
    }

    /// `ty` with the value of each associated type in it that has one.
    pub(super) fn normal(&mut self, ty: &Ty) -> Solved<Ty> {
        let mut ty = self.resolve(ty);
        for _ in 0..MAX_ROUNDS {
            let mut found = Vec::new();
            ty.any(&mut |part| {
                if let Ty::Assoc(of) = part
                    && !found.contains(of)
                {
                    found.push(of.clone());
                }
                false
            });
            let mut is_changed = false;
            for of in found {
                if let AssocValue::Known(value) = self.value_of(&of)? {
                    let value = self.resolve(&value);
                    let whole = Ty::Assoc(of);
                    if !value.any(&mut |part| *part == whole) {
                        ty = swap(&ty, &whole, &value);
                        is_changed = true;
                    }
                }
            }
            if !is_changed {
                break;
            }
            ty = self.resolve(&ty);
            if ty.size() > MAX_SIZE {
                break;
            }
        }
        Ok(ty)
    }

    /// What answers `ty: of_trait`. Unknowns get a value only if there is just one way.
    pub(super) fn choose(&mut self, ty: &Ty, of_trait: &TraitRef) -> Solved<Choice> {
        let (ty, of_trait) = self.settled(ty, of_trait)?;
        self.choose_among(&ty, &of_trait)
    }

    fn choose_among(&mut self, ty: &Ty, of_trait: &TraitRef) -> Solved<Choice> {
        match self.choose_from(ty, of_trait)? {
            Choice::No => {
                let own = self.bounds_about(ty)?;
                let above = self.above_outside(ty, &own)?;
                Ok(match above.is_empty() {
                    true => Choice::No,
                    false => Choice::Maybe(above),
                })
            }
            choice => Ok(choice),
        }
    }

    /// The traits outside that can say more of `ty`: those that it is bound by, as nobody knows what stands above them, and
    /// that of `<T as http::Service>::Error`, which can promise something of it.
    fn above_outside(&mut self, ty: &Ty, own: &[Goal]) -> Solved<Vec<Doubt>> {
        let mut doubts = Vec::new();
        let mut inner = ty;
        while let Ty::Assoc(of) = inner {
            if of.of_trait.key.is_unread() {
                add_doubts(&mut doubts, [Doubt::ForeignTrait(of.of_trait.key.clone())]);
            }
            inner = &of.subject;
        }
        for goal in own.iter().chain(self.known) {
            let Goal::Has(subject, bound) = goal else {
                continue;
            };
            if !bound.key.is_unread() {
                continue;
            }
            let mark = self.mark();
            if self.unify(subject, ty)? {
                add_doubts(&mut doubts, [Doubt::ForeignTrait(bound.key.clone())]);
            }
            self.undo(mark);
        }
        Ok(doubts)
    }

    fn choose_from(&mut self, ty: &Ty, of_trait: &TraitRef) -> Solved<Choice> {
        let (doubts, global) = match self.among_bounds(ty, of_trait)? {
            AmongBounds::Chosen(choice) => return Ok(choice),
            AmongBounds::Open { doubts, global } => (doubts, global),
        };
        let choice = self.choose_by_rule(ty, of_trait, doubts)?;
        // Impls go before such a bound (`candidate_from_obligation_no_cache`, `rustc_trait_selection/src/traits/select/mod.rs`),
        // which only says that there is one.
        match (&choice, &global[..]) {
            (Choice::Found { .. }, _) | (_, []) => return Ok(choice),
            _ => {}
        }
        if global.iter().any(|(has_changes, ..)| !has_changes) {
            return Ok(by_language(By::Bound, Vec::new()));
        }
        match (&choice, &global[..]) {
            (Choice::No, [(_, subject, bound)]) => {
                self.unify(subject, ty)?;
                self.unify_traits(bound, of_trait)?;
                Ok(by_language(By::Bound, Vec::new()))
            }
            (Choice::No, _) => Ok(Choice::Maybe(vec![Doubt::Several])),
            _ => Ok(choice),
        }
    }

    /// Compares the question with the bounds in scope. This is a function of its own so that what it needs is gone from the
    /// stack before the impls are asked, which can ask the next question: `ON_OWN_STACK` of them have to fit into 2 MB.
    fn among_bounds(&mut self, ty: &Ty, of_trait: &TraitRef) -> Solved<AmongBounds> {
        let goal = ty.clone().has(of_trait.clone());
        if !self.of_vars.is_empty() && {
            let of_vars = self.of_vars.iter();
            of_vars.map(|own| self.resolve_goal(own)).contains(&goal)
        } {
            return Ok(AmongBounds::Chosen(by_language(By::Bound, Vec::new())));
        }
        let mut doubts = Vec::new();
        // Bounds come first, as in rustc: `T: Shape` counts more than `impl<T> Shape for T`.
        let own = self.bounds_about(ty)?;
        let of_object = match ty {
            Ty::Object(_) => own.len(),
            _ => 0,
        };
        let bounds = own.iter().chain(self.known).enumerate();
        let mut fitting: Vec<(usize, &Ty, &TraitRef)> = Vec::new();
        // Those without a parameter of the function: whether something would be learned from it.
        let mut global: Vec<(bool, Ty, TraitRef)> = Vec::new();
        for (at, goal) in bounds {
            let Goal::Has(subject, bound) = goal else {
                continue;
            };
            let mark = self.mark();
            let is_same = self.unify(subject, ty)? && self.unify_bound(bound, of_trait)?;
            let (is_exact, has_changes) = (
                self.doubts.len() == mark.doubts,
                self.changes.len() != mark.changes,
            );
            let more = self.doubts[mark.doubts..].to_vec();
            self.undo(mark);
            if is_same && is_exact && at >= own.len() && goal.is_global() {
                global.push((has_changes, subject.clone(), bound.clone()));
                continue;
            }
            match (is_same, is_exact) {
                (true, true) if !has_changes => {
                    let more = match at < of_object {
                        true => self.asked_of_object(ty, bound, &own)?,
                        false => Vec::new(),
                    };
                    return Ok(AmongBounds::Chosen(by_language(By::Bound, more)));
                }
                // `x: impl Shape<u8>` says it of its type, and the function says it again.
                (true, true) => {
                    let mut is_known = false;
                    for (_, own, other) in &fitting {
                        is_known |= self.is_same_bound((own, other), (subject, bound))?;
                    }
                    if !is_known {
                        fitting.push((at, subject, bound));
                    }
                }
                (true, false) => add_doubts(&mut doubts, more),
                (false, _) => {}
            }
        }
        // As in rustc, a bound does not say what a type is that nobody knows.
        if let Ty::Var(var) = ty
            && !self.numbers.contains_key(var)
        {
            return Ok(AmongBounds::Chosen(Choice::Maybe(vec![Doubt::If(
                Box::new(goal),
            )])));
        }
        match &fitting[..] {
            [_] if doubts.is_empty() && !global.is_empty() => {
                return Ok(AmongBounds::Chosen(Choice::Maybe(vec![Doubt::Several])));
            }
            [(at, subject, bound)] if doubts.is_empty() => {
                self.unify(subject, ty)?;
                self.unify_traits(bound, of_trait)?;
                let more = match *at < of_object {
                    true => self.asked_of_object(ty, bound, &own)?,
                    false => Vec::new(),
                };
                return Ok(AmongBounds::Chosen(by_language(By::Bound, more)));
            }
            [] => {}
            _ => {
                return Ok(AmongBounds::Chosen(Choice::Maybe(vec![Doubt::Several])));
            }
        }
        Ok(AmongBounds::Open { doubts, global })
    }

    /// The same without the bounds.
    fn choose_by_rule(
        &mut self,
        ty: &Ty,
        of_trait: &TraitRef,
        doubts: Vec<Doubt>,
    ) -> Solved<Choice> {
        // The impls of `<X as Shape>::Unit` are those of its value.
        if let Some(choice) = self.unsettled(ty)? {
            return Ok(choice);
        }
        if let Some(choice) = self.by_rule(ty, of_trait)? {
            return Ok(match choice {
                Choice::No if !doubts.is_empty() => Choice::Maybe(doubts),
                choice => choice,
            });
        }
        self.among_impls(ty, of_trait, doubts)
    }

    /// Whether two bounds say the same: `Fn(<Lamp as Shape>::Unit)` and `Fn(u8)`. rustc puts in what is known of them before
    /// it compares any (`normalize_param_env_or_error`).
    fn is_same_bound(&mut self, a: (&Ty, &TraitRef), b: (&Ty, &TraitRef)) -> Solved<bool> {
        let mark = self.mark();
        let is_same = self.unify(a.0, b.0)?
            && self.unify_traits(a.1, b.1)?
            && self.changes.len() == mark.changes
            && self.doubts.len() == mark.doubts;
        self.undo(mark);
        Ok(is_same)
    }

    /// `dyn Shape<Unit = str>` is no `Shape` if a `Unit` has to be more than a `str` is, or the same is wrong further up
    /// (`confirm_object_candidate` of rustc).
    fn asked_of_object(&self, ty: &Ty, of_trait: &TraitRef, own: &[Goal]) -> Solved<Vec<Goal>> {
        let mut goals = self.impls.links.supertraits(of_trait, ty)?;
        for goal in own {
            if let Goal::Equal(of, value) = goal
                && of.of_trait == *of_trait
            {
                // About the value itself: of `<dyn Shape as Shape>::Unit`, the trait would say it.
                let whole = Ty::Assoc(Box::new(of.clone()));
                let bounds = self.impls.links.assoc_bounds(of)?.into_iter();
                goals.extend(bounds.map(|bound| bound.with_types(&|ty| swap(ty, &whole, value))));
            }
        }
        Ok(goals)
    }

    fn among_impls(
        &mut self,
        ty: &Ty,
        of_trait: &TraitRef,
        mut doubts: Vec<Doubt>,
    ) -> Solved<Choice> {
        let impls = self.impls;
        let asked = self.values.len() as u32;
        // If each header fits only with a doubt, and other places can have the impl too, nothing that these impls ask can
        // decide it. rustc does not look at it either (`SelectionCandidateSet::ambiguous`).
        let mut candidates: Vec<(bool, &ImplDef)> = Vec::new();
        let mut is_sure = false;
        let mut is_denied = false;
        let mut of_headers = Vec::new();
        for def in impls.of_trait(&of_trait.key, ty) {
            let mark = self.mark();
            let fits = self.fit(def, ty, of_trait)?;
            // `impl !Shape for Lamp` never gives the trait. rustc drops it before it looks at what it asks: `filter_impls` in
            // `rustc_trait_selection/src/traits/select/mod.rs`. Where it holds for certain, rustc refuses any other impl
            // (E0751), so places that are not read do not matter.
            if def.is_negative {
                if let Some((_, more)) = fits {
                    let mut changes = self.changes[mark.changes..].iter();
                    let is_certain =
                        self.doubts.len() == mark.doubts && !changes.any(|var| *var < asked);
                    is_denied |= is_certain && self.prove(more)? == Eval::Yes;
                }
            } else if fits.is_some() {
                let has_doubt = self.doubts.len() != mark.doubts;
                candidates.push((has_doubt, def));
                is_sure |= !has_doubt;
                add_doubts(&mut of_headers, self.doubts[mark.doubts..].iter().cloned());
            }
            self.undo(mark);
        }
        if is_denied {
            return Ok(Choice::No);
        }
        if !is_sure
            && !candidates.is_empty()
            && !impls
                .places_unread((ty, of_trait), &self.numbers)
                .is_empty()
        {
            add_doubts(&mut doubts, of_headers);
            return Ok(Choice::Maybe(doubts));
        }
        let is_open = ty.clone().has(of_trait.clone()).has_vars();
        // Those with a header that fits for certain come first: one of them can be chosen, whatever the others ask. If none is,
        // the first other one that can hold leaves it open. `_: Debug` fits the header of each `impl Debug`, and is asked often.
        candidates.sort_by_key(|(has_doubt, _)| *has_doubt);
        let mut fitting: Vec<Fitting<'_>> = Vec::new();
        for (_, def) in candidates {
            let mark = self.mark();
            // More can be known by now than when the headers were compared.
            let Some((values, more)) = self.fit(def, ty, of_trait)? else {
                self.undo(mark);
                continue;
            };
            let own = self.doubts[mark.doubts..].to_vec();
            let eval = self.prove(more.clone())?;
            let changes = self.take_back(mark);
            if eval != Eval::No {
                let is_settled = match own.is_empty() {
                    true => eval == Eval::Yes && !is_open,
                    false => !own.iter().all(Doubt::is_early),
                };
                fitting.push(Fitting {
                    def,
                    values,
                    more,
                    own,
                    eval,
                    changes,
                });
                if is_settled {
                    break;
                }
            }
        }
        // Without unknowns, two impls never fit both: rustc refuses such a crate.
        let sure = fitting
            .iter()
            .position(|one| one.eval == Eval::Yes && one.own.is_empty());
        let chosen = match (&fitting[..], sure) {
            ([_], _) => Some(0),
            (_, Some(at)) if !is_open => Some(at),
            _ => None,
        };
        // An unknown gets no value from the one impl that is known if another can fit too.
        if chosen.is_some() && is_open {
            let hidden = self.impls.hidden_impl((ty, of_trait), &self.numbers);
            if hidden.is_some() {
                add_doubts(&mut doubts, hidden);
                return Ok(Choice::Maybe(doubts));
            }
        }
        if let Some(at) = chosen {
            let one = fitting.swap_remove(at);
            if !one.own.is_empty() {
                add_doubts(&mut doubts, one.own);
                return Ok(Choice::Maybe(doubts));
            }
            // As rustc, this takes the only impl before it is known whether what it asks holds
            // (`candidate_from_obligation_no_cache` in `rustc_trait_selection`). In rustc no impl can be missing.
            let is_proven = match &one.eval {
                Eval::Maybe(doubts) => doubts.iter().all(Doubt::is_early),
                Eval::Yes | Eval::No => true,
            };
            let gives_value = one.changes.iter().any(|(var, _)| *var < asked);
            if !is_proven || (self.is_strict && gives_value) {
                add_doubts(
                    &mut doubts,
                    self.impls.places_unlisted((ty, of_trait), &self.numbers),
                );
                if !doubts.is_empty() {
                    return Ok(Choice::Maybe(doubts));
                }
            }
            for (var, value) in one.changes {
                self.set(var, value);
            }
            return Ok(Choice::Found {
                by: By::Impl(one.def.key),
                values: one.values,
                more: one.more,
                eval: Some(one.eval),
            });
        }
        if fitting.is_empty() {
            add_doubts(
                &mut doubts,
                self.impls.places_unread((ty, of_trait), &self.numbers),
            );
            return Ok(match doubts.is_empty() {
                true => Choice::No,
                false => Choice::Maybe(doubts),
            });
        }
        for one in fitting {
            match one.eval_with_own() {
                Eval::Maybe(more) => add_doubts(&mut doubts, more),
                _ => add_doubts(&mut doubts, [Doubt::Several]),
            }
        }
        Ok(Choice::Maybe(doubts))
    }

    /// The header of `def` made equal to the question. Returns what its parameters are and what it asks.
    pub(super) fn fit(
        &mut self,
        def: &ImplDef,
        ty: &Ty,
        of_trait: &TraitRef,
    ) -> Solved<Option<(Values, Vec<Goal>)>> {
        let args = of_trait.args.iter().filter_map(|arg| match arg {
            Arg::Type(ty) => Some(ty),
            Arg::Const(_) | Arg::Open(_) => None,
        });
        let asked = std::iter::once(ty).chain(args).map(|ty| self.resolve(ty));
        let def = &*def.opened(&self.impls.not_there(def, asked));
        let values = self.with_vars(def);
        let put = |leaf: Leaf<'_>| match leaf {
            Leaf::Param(key) => values.get(key).cloned(),
            Leaf::Var(_) | Leaf::ConstVar(_) => None,
        };
        let header = def.of_trait.as_ref().map(|header| header.replace(&put));
        let is_same = self.unify(&def.self_type.replace(&put), ty)?
            && match header {
                Some(header) => self.unify_traits(&header, of_trait)?,
                None => false,
            }
            && (of_trait.is_met_by_impl(ty, def) || self.doubt(Doubt::Lifetimes));
        let more = def.asks.iter().map(|written| {
            let goal = self.resolve_goal(&written.replace(&put));
            of_trait.asked_further(written, goal, def)
        });
        let more = more.collect();
        Ok(is_same.then_some((values, more)))
    }

    /// An unknown for each parameter of `def`.
    pub(super) fn with_vars(&mut self, def: &ImplDef) -> Values {
        let mut values = Values::new();
        for param in &def.params {
            if let Arg::Type(Ty::Param(key)) | Arg::Const(Const::Param(key)) = param {
                values.insert(key.clone(), self.new_var_for(param));
            }
        }
        values
    }

    /// What the type itself promises: `dyn Shape`, `impl Shape`, and `T::Unit` by the bounds in the trait.
    pub(super) fn bounds_about(&mut self, ty: &Ty) -> Solved<Vec<Goal>> {
        let goals = match ty {
            Ty::Object(bounds) => {
                let put = |leaf: Leaf<'_>| match leaf {
                    Leaf::Param(ParamKey::Object) => Some(Arg::Type(ty.clone())),
                    _ => None,
                };
                bounds.iter().map(|goal| goal.replace(&put)).collect()
            }
            Ty::Opaque(..) => goals_of_opaque(ty),
            Ty::Assoc(of) => {
                let mut goals = self.impls.links.assoc_bounds(of)?;
                // `type Inner: Iterator<Item: Shape>` says something of `<T::Inner as Iterator>::Item`
                // (`for_each_item_bound` of rustc).
                let mut inner = &of.subject;
                while let Ty::Assoc(of) = inner {
                    goals.extend(self.impls.links.assoc_bounds(of)?);
                    inner = &of.subject;
                }
                goals.extend(goals_of_opaque(inner));
                goals
            }
            _ => return Ok(Vec::new()),
        };
        self.impls.with_supertraits(goals)
    }

    // ---- Rules of the language ----

    /// `None` if the trait has impls like any other.
    fn by_rule(&mut self, ty: &Ty, of_trait: &TraitRef) -> Solved<Option<Choice>> {
        let TraitKey::Std(id) = of_trait.key else {
            return Ok(None);
        };
        let of = self.impls.links.known.trait_of(id);
        let all_have = |parts: &[Ty]| {
            let goals = parts.iter().map(|part| part.clone().has(of_trait.clone()));
            Some(by_language(By::Language, goals.collect()))
        };
        if let Ty::Var(_) = ty
            && (of.is_auto || NUMBER_TRAITS.contains(&of.std_path()))
        {
            return Ok(all_have(&[]));
        }
        if of.is_auto {
            return self.by_parts(ty, of_trait).map(Some);
        }
        Ok(match (of.std_path(), ty) {
            ("marker::Sized", _) => Some(self.sized(ty, of_trait)?),
            // All types have these but one that is declared in `extern`, which has no node.
            ("marker::Destruct" | "marker::PointeeSized" | "marker::MetaSized", _) => all_have(&[]),
            ("ptr::Pointee" | "marker::DiscriminantKind", _) => all_have(&[]),
            ("marker::Tuple", Ty::Tuple(_)) | ("ops::FnPtr", Ty::Function { .. }) => all_have(&[]),
            ("marker::Tuple" | "ops::FnPtr", _) => match ty {
                Ty::Open(_) | Ty::Outside { .. } | Ty::Assoc(_) => None,
                _ => Some(Choice::No),
            },
            ("clone::Clone" | "marker::Copy", Ty::Tuple(parts)) => all_have(parts),
            ("clone::Clone" | "marker::Copy", Ty::Function { .. }) => all_have(&[]),
            ("clone::Clone" | "marker::Copy", Ty::Code(own)) => match own.id.of {
                CodeOf::Async { .. } => Some(Choice::No),
                _ => all_have(own.held().map_or(&[], std::slice::from_ref)),
            },
            ("future::Future", Ty::Code(own)) if own.id.is_async() => all_have(&[]),
            (path, Ty::Code(own)) if let Some(asked) = CallKind::of_path(path) => {
                Some(self.code_has(own, of_trait, asked)?)
            }
            ("clone::Clone" | "marker::Copy", Ty::Builtin(name)) if *name != "str" => all_have(&[]),
            (path, Ty::Function { .. }) if FUNCTION_TRAITS.contains(&path) => {
                self.of_own_kind(ty, of_trait, &[])?
            }
            (path, Ty::Tuple(parts)) if TUPLE_TRAITS.contains(&path) => {
                match parts.len() <= MAX_TUPLE {
                    true => self.of_own_kind(ty, of_trait, parts)?,
                    false => Some(Choice::No),
                }
            }
            (
                "ops::Fn" | "ops::FnMut" | "ops::FnOnce",
                Ty::Function {
                    parameters,
                    is_unsafe,
                    is_variadic,
                    lives,
                    ..
                },
            ) => {
                let [Arg::Type(args)] = &of_trait.args[..] else {
                    return Ok(Some(Choice::No));
                };
                let own = Ty::Tuple(parameters.clone());
                let mark = self.mark();
                Some(match self.equate(&own, args)? {
                    _ if *is_unsafe || *is_variadic => Choice::No,
                    Some(doubts) if doubts.is_empty() && !of_trait.is_met_by(*lives) => {
                        self.undo(mark);
                        Choice::Maybe(vec![Doubt::Lifetimes])
                    }
                    Some(doubts) if doubts.is_empty() => by_language(By::Language, Vec::new()),
                    Some(doubts) => {
                        self.undo(mark);
                        Choice::Maybe(doubts)
                    }
                    None => Choice::No,
                })
            }
            _ => None,
        })
    }

    /// Whether a closure or function can be called like this (`assemble_closure_candidates` and `assemble_fn_pointer_candidates`
    /// of rustc). `FnOnce` holds for each closure, so what it takes and returns is known before it is known how it can be called.
    fn code_has(&mut self, own: &CodeTy, of_trait: &TraitRef, asked: CallKind) -> Solved<Choice> {
        let [Arg::Type(args)] = &of_trait.args[..] else {
            return Ok(Choice::No);
        };
        let Some(kind) = own.kind() else {
            return Ok(Choice::No);
        };
        let kind = self.resolve(&kind);
        let has_kind = match (CallKind::of(&kind), &kind) {
            (_, _) if asked == CallKind::FnOnce => Ok(()),
            (Some(kind), _) if kind <= asked => Ok(()),
            (Some(_), _) => return Ok(Choice::No),
            (None, Ty::Open(id)) => Err(Doubt::Type(*id)),
            (None, _) => {
                let goal = Ty::Code(Box::new(own.clone())).has(of_trait.clone());
                Err(Doubt::If(Box::new(goal)))
            }
        };
        let mark = self.mark();
        let doubts = match self.equate(&Ty::Tuple(own.inputs.clone()), args)? {
            None => return Ok(Choice::No),
            Some(doubts) if !doubts.is_empty() => doubts,
            Some(_) if !of_trait.is_met_by_code(own.id) => vec![Doubt::Lifetimes],
            Some(_) => match has_kind {
                Ok(()) => return Ok(by_language(By::Language, Vec::new())),
                Err(doubt) => vec![doubt],
            },
        };
        self.undo(mark);
        Ok(Choice::Maybe(doubts))
    }

    /// `(A, B): PartialEq<(A, B)>`, which asks `A: PartialEq<A>` of the parts, and the same for traits without arguments.
    fn of_own_kind(
        &mut self,
        ty: &Ty,
        of_trait: &TraitRef,
        parts: &[Ty],
    ) -> Solved<Option<Choice>> {
        let has_other = !of_trait.args.is_empty();
        if let [Arg::Type(other)] = &of_trait.args[..] {
            let mark = self.mark();
            match self.equate(ty, other)? {
                None => return Ok(Some(Choice::No)),
                Some(doubts) if !doubts.is_empty() => {
                    self.undo(mark);
                    return Ok(Some(Choice::Maybe(doubts)));
                }
                Some(_) => {}
            }
        }
        let goals = parts.iter().map(|part| {
            let args = has_other.then(|| Arg::Type(part.clone()));
            part.clone().has(TraitRef {
                key: of_trait.key.clone(),
                args: args.into_iter().collect(),
                lives: of_trait.lives,
            })
        });
        let sized = TraitRef::plain(TraitKey::Std(self.impls.links.known.sized()));
        let sized = parts.iter().map(|part| part.clone().has(sized.clone()));
        Ok(Some(by_language(
            By::Language,
            goals.chain(sized).collect(),
        )))
    }

    fn sized(&mut self, ty: &Ty, of_trait: &TraitRef) -> Solved<Choice> {
        let yes = by_language(By::Language, Vec::new());
        let if_last = |parts: Vec<Ty>| {
            let last = parts.last().map(|last| last.clone().has(of_trait.clone()));
            by_language(By::Language, last.into_iter().collect())
        };
        Ok(match ty {
            Ty::Builtin("str") | Ty::Slice(_) | Ty::Object(_) => Choice::No,
            Ty::Tuple(parts) => if_last(parts.clone()),
            Ty::Item(TypeKey::Own(id), args) => match self.impls.links.def(*id)? {
                TypeDefNode::Struct(_) => if_last(self.impls.parts_of(*id, args)?),
                _ => yes,
            },
            Ty::Item(TypeKey::Std(id), args) => {
                if_last(self.impls.links.known.type_of(*id).parts_with(args))
            }
            // The code compiles, so it is, where only one impl is left that asks it.
            Ty::Outside { .. } | Ty::Open(_) if self.is_in_code => yes,
            Ty::Outside { path, .. } => Choice::Maybe(vec![Doubt::ForeignType(path.clone())]),
            Ty::Open(id) => Choice::Maybe(vec![Doubt::Type(*id)]),
            // Only a bound says it, and that was looked at before.
            Ty::Param(_) | Ty::Opaque(..) | Ty::Assoc(_) | Ty::Var(_) => {
                self.unsettled(ty)?.unwrap_or(Choice::No)
            }
            Ty::Builtin(_)
            | Ty::Reference(..)
            | Ty::Pointer(..)
            | Ty::Array(..)
            | Ty::Function { .. }
            | Ty::Code(_)
            | Ty::Never => yes,
        })
    }

    /// Why `<X as Shape>::Unit` has no value yet, if that can change.
    fn unsettled(&mut self, ty: &Ty) -> Solved<Option<Choice>> {
        let Ty::Assoc(of) = ty else {
            return Ok(None);
        };
        Ok(match self.value_of(of)? {
            AssocValue::Unknown(doubts) => Some(Choice::Maybe(doubts)),
            _ => None,
        })
    }

    /// `Send`, `Sync`, `Unpin`: an impl decides if the type has one, or else what is in it.
    fn by_parts(&mut self, ty: &Ty, of_trait: &TraitRef) -> Solved<Choice> {
        let impls = self.impls;
        let is_about = |def: &ImplDef| {
            let is_same = def
                .of_trait
                .as_ref()
                .is_some_and(|of| of.key == of_trait.key);
            is_same && is_same_head(&def.self_type, ty)
        };
        if impls.of_trait(&of_trait.key, ty).any(is_about) {
            return self.among_impls(ty, of_trait, Vec::new());
        }
        let mut doubts = Vec::new();
        for def in impls.of_trait(&of_trait.key, ty) {
            if !impls.may_replace_parts(def, ty, of_trait) {
                continue;
            }
            let mark = self.mark();
            if self.fit(def, ty, of_trait)?.is_some() {
                add_doubts(&mut doubts, self.doubts[mark.doubts..].iter().cloned());
            }
            self.undo(mark);
        }
        if !doubts.is_empty() {
            return Ok(Choice::Maybe(doubts));
        }
        if let Some(doubt) = impls.hidden_impl((ty, of_trait), &self.numbers) {
            return Ok(Choice::Maybe(vec![doubt]));
        }
        // For a type of another package, as for one of ours below: a macro call or a file that is not read beside it can
        // write the impl, which only its package may (E0321), with `unsafe` for `Send` and `Sync` and without for the others.
        if let Ty::Item(TypeKey::Std(id), _) = ty
            && let Some(unread) = impls.links.known.unread_on(*id)
        {
            return Ok(Choice::Maybe(vec![Doubt::Unread(unread)]));
        }
        let parts = match ty {
            Ty::Item(TypeKey::Own(id), args) => {
                let unread: Vec<_> = impls
                    .macros_on(*id, &of_trait.key)
                    .map(Doubt::Macro)
                    .collect();
                if !unread.is_empty() {
                    return Ok(Choice::Maybe(unread));
                }
                impls.parts_of(*id, args)?
            }
            Ty::Item(TypeKey::Std(id), args) => match impls.links.known.type_of(*id) {
                // It has no field, but counts as one of its parameter.
                of if of.std_path() == "marker::PhantomData" => {
                    let types = args.iter().filter_map(|arg| match arg {
                        Arg::Type(ty) => Some(ty.clone()),
                        Arg::Open(id) => Some(Ty::Open(*id)),
                        Arg::Const(_) => None,
                    });
                    types.collect()
                }
                of => of.parts_with(args),
            },
            Ty::Reference(_, inner)
            | Ty::Pointer(_, inner)
            | Ty::Slice(inner)
            | Ty::Array(inner, _) => vec![(**inner).clone()],
            Ty::Tuple(parts) => parts.clone(),
            Ty::Code(own) => {
                let held = own.held().into_iter().cloned().collect();
                match own.id.of {
                    CodeOf::Async { .. } if impls.links.known.is_unpin(&of_trait.key) => {
                        return Ok(Choice::No);
                    }
                    CodeOf::Async { waits: true } => return self.kept(held, of_trait),
                    _ => held,
                }
            }
            Ty::Builtin(_) | Ty::Function { .. } | Ty::Never => Vec::new(),
            Ty::Outside { path, .. } => {
                return Ok(Choice::Maybe(vec![Doubt::ForeignType(path.clone())]));
            }
            Ty::Open(id) => return Ok(Choice::Maybe(vec![Doubt::Type(*id)])),
            Ty::Opaque(id, _) => return Ok(Choice::Maybe(vec![Doubt::Hidden(*id)])),
            Ty::Param(_) | Ty::Object(_) | Ty::Var(_) => return Ok(Choice::No),
            Ty::Assoc(_) => return Ok(self.unsettled(ty)?.unwrap_or(Choice::No)),
        };
        let goals = parts.into_iter().map(|part| part.has(of_trait.clone()));
        Ok(by_language(By::Language, goals.collect()))
    }

    /// The same for what waits in the middle. It also keeps what its code still needs then, and nobody has looked at that.
    fn kept(&mut self, held: Vec<Ty>, of_trait: &TraitRef) -> Solved<Choice> {
        for part in held {
            if let Choice::No = self.choose(&part, of_trait)? {
                return Ok(Choice::No);
            }
        }
        Ok(Choice::Maybe(vec![Doubt::Kept]))
    }

    // ---- Associated types ----

    /// What `<X as Shape>::Unit` is.
    pub(super) fn value_of(&mut self, of: &AssocOf) -> Solved<AssocValue> {
        if !self.has_steps() {
            return Ok(AssocValue::Unknown(vec![Doubt::TooDeep]));
        }
        self.with_stack(|solver| solver.value_on_stack(of))
    }

    fn value_on_stack(&mut self, of: &AssocOf) -> Solved<AssocValue> {
        let Ty::Assoc(whole) = self.resolve(&Ty::Assoc(Box::new(of.clone()))) else {
            unreachable!("an associated type stays one");
        };
        let is_closed = self.of_vars.is_empty() && !Ty::Assoc(whole.clone()).any(&mut is_var);
        let of = &*whole;
        if is_closed
            && let Some(known) = self.settled_assoc.get(of).cloned()
            && self.may_use(known.needs)
        {
            counts::count(counts::counter(8));
            return Ok(known.found);
        }
        // `<T::Out as Shape>::Unit = u8` in scope: to know whether that is about a `T`, `T::Out` has to be known.
        let mut open = self.open_values.iter();
        if is_closed && let Some(at) = open.position(|(own, _)| own == of) {
            self.value_circles |= 1 << at;
            return Ok(self.open_values[at].1.clone());
        }
        let is_shared = is_closed && self.is_general && {
            let consts = of.of_trait.args.iter();
            let mut consts = consts.filter(|arg| matches!(arg, Arg::Const(_)));
            is_same_everywhere(&of.subject)
                && consts.next().is_none()
                && of.of_trait.args.iter().all(|arg| match arg {
                    Arg::Type(ty) => is_same_everywhere(ty),
                    Arg::Const(_) | Arg::Open(_) => false,
                })
        };
        if is_shared {
            let assoc = self.shared().assoc.read().expect("no panic");
            let known = assoc.get(of).cloned();
            drop(assoc);
            if let Some(known) = known
                && self.may_use(known.needs)
            {
                counts::count(counts::counter(8));
                return Ok(known.found);
            }
        }
        let outer_needed = std::mem::replace(&mut self.needed, self.depth);
        self.depth += 1;
        let outer = std::mem::take(&mut self.circles);
        let outer_values = std::mem::take(&mut self.value_circles);
        let at = self.open_values.len();
        if is_closed {
            // First as a type of its own. If that is wrong, what came out instead has to lead to itself.
            self.open_values.push((of.clone(), AssocValue::Fixed));
        }
        let mut found = self.value_inside(of)?;
        if is_closed {
            for round in 0.. {
                let is_met = self.value_circles >> at & 1 == 1;
                if !is_met || found == self.open_values[at].1 {
                    break;
                }
                if round == 2 {
                    found = AssocValue::Unknown(vec![Doubt::Circle]);
                    break;
                }
                self.open_values[at].1 = found;
                found = self.value_inside(of)?;
            }
            self.open_values.pop();
            self.value_circles &= !(1 << at);
        }
        self.depth -= 1;
        let needs = self.needs_since(self.depth, outer_needed);
        let is_whole = self.circles.to == 0 && self.value_circles == 0;
        self.circles.add(outer);
        self.value_circles |= outer_values;
        // As for a goal: the next question that gets this reason has other unknowns.
        let found = match found {
            AssocValue::Unknown(doubts) if is_closed => {
                AssocValue::Unknown(self.doubts_without_inner(&doubts, &[]))
            }
            found => found,
        };
        let has_vars = matches!(&found, AssocValue::Known(ty) if ty.any(&mut is_var));
        let is_final = !matches!(&found, AssocValue::Unknown(doubts) if !has_end(doubts));
        if let Some(needs) = needs
            && is_closed
            && !has_vars
            && is_whole
            && is_final
        {
            let settled = Settled {
                found: found.clone(),
                needs,
            };
            if is_shared {
                let mut assoc = self.shared().assoc.write().expect("no panic");
                assoc.insert(of.clone(), settled);
            } else {
                self.settled_assoc.insert(of.clone(), settled);
            }
        }
        Ok(found)
    }

    fn value_inside(&mut self, of: &AssocOf) -> Solved<AssocValue> {
        let (mut subject, mut of_trait) = self.settled(&of.subject, &of.of_trait)?;
        // As in `choose_among`: a bound does not say it.
        if let Ty::Var(var) = subject
            && !self.numbers.contains_key(&var)
        {
            let goal = subject.has(of_trait);
            return Ok(AssocValue::Unknown(vec![Doubt::If(Box::new(goal))]));
        }
        let bounds = self.bounds_about(&subject)?;
        let mut doubts = Vec::new();
        let is_closed = !subject.clone().has(of_trait.clone()).has_vars();
        // As in rustc, what the trait is asked of comes first, whether or not a bound also says the value
        // (`assemble_candidates_from_impls`): with `T: Give<u8, Out = u8> + Give<u16>`, nobody knows `<T as Give<_>>::Out`.
        let is_named = |goal: &Goal| matches!(goal, Goal::Equal(known, _) if known.name == of.name);
        if !is_closed && bounds.iter().chain(self.known).any(is_named) {
            if let Choice::Maybe(doubts) = self.choose_among(&subject, &of_trait)? {
                return Ok(AssocValue::Unknown(doubts));
            }
            (subject, of_trait) = self.settled(&subject, &of_trait)?;
        }
        let mut first: Option<&Ty> = None;
        for goal in bounds.iter().chain(self.known) {
            let Goal::Equal(known, value) = goal else {
                continue;
            };
            if known.name != of.name {
                continue;
            }
            let mark = self.mark();
            let is_same = self.unify(&known.subject, &subject)?
                && self.unify_bound(&known.of_trait, &of_trait)?
                && (of_trait.can_give(known.of_trait.lives) || self.doubt(Doubt::Lifetimes));
            let more = self.doubts.split_off(mark.doubts);
            // A bound does not say what a type is that nobody knows, as in `choose_among`.
            let is_guess = matches!(subject, Ty::Var(_)) && self.changes.len() != mark.changes;
            self.undo(mark);
            if is_same && more.is_empty() && !is_guess {
                // `T: Shape<Unit = u8> + Shape<Unit = u16>`: no type is like that, and rustc takes both as given
                // (`ProjectionCandidateSet::push_candidate`).
                let Some(first) = first else {
                    first = Some(value);
                    continue;
                };
                let mark = self.mark();
                let can_be_same = self.unify(first, value)?;
                self.undo(mark);
                if !can_be_same {
                    return Ok(AssocValue::Unknown(vec![Doubt::Several]));
                }
                continue;
            }
            if is_same {
                add_doubts(&mut doubts, more);
            }
        }
        if let Some(value) = first {
            return Ok(AssocValue::Known(value.clone()));
        }
        if !doubts.is_empty() {
            return Ok(AssocValue::Unknown(doubts));
        }
        let called = match &subject {
            Ty::Function { output, lives, .. } => Some((&**output, of_trait.can_give(*lives))),
            Ty::Code(own) => Some((&own.output, of_trait.can_give_as_code(own.id))),
            _ => None,
        };
        if let (Some((output, can_give)), "Output") = (called, of.name.as_str())
            && self.impls.links.known.is_called_by(&of_trait.key, &subject)
        {
            return Ok(match self.choose_among(&subject, &of_trait)? {
                Choice::Found { .. } if !can_give => AssocValue::Unknown(vec![Doubt::Lifetimes]),
                Choice::Found { .. } => AssocValue::Known(output.clone()),
                Choice::No => AssocValue::None,
                Choice::Maybe(doubts) => AssocValue::Unknown(doubts),
            });
        }
        let (by, values, more, eval) = match self.choose_among(&subject, &of_trait)? {
            Choice::Found {
                by,
                values,
                more,
                eval,
            } => (by, values, more, eval),
            Choice::No => return Ok(AssocValue::None),
            Choice::Maybe(doubts) => return Ok(AssocValue::Unknown(doubts)),
        };
        // `trait Far: Iterator<Item = u8>` outside would say the value, also where an impl fits.
        // What the trait itself says of it is no value.
        let mut above = self.above_outside(&subject, &bounds)?;
        above.retain(|doubt| *doubt != Doubt::ForeignTrait(of_trait.key.clone()));
        if !above.is_empty() {
            return Ok(AssocValue::Unknown(above));
        }
        let By::Impl(key) = by else {
            if let (By::Language, TraitKey::Std(id)) = (&by, &of_trait.key) {
                match self.impls.links.known.trait_of(*id).std_path() {
                    "ptr::Pointee" => return self.metadata_of(&subject),
                    "marker::DiscriminantKind" => return self.discriminant_of(&subject),
                    _ => {}
                }
            }
            return Ok(match &subject {
                Ty::Object(_) => AssocValue::Unknown(vec![Doubt::Several]),
                _ => AssocValue::Fixed,
            });
        };
        // `impl<I: Iterator<Item = T>, T> Shape for I`: only what it asks says what `T` is.
        let eval = match eval {
            Some(eval) => eval,
            None => self.prove(more)?,
        };
        let doubts = match eval {
            Eval::Yes => Vec::new(),
            Eval::No => return Ok(AssocValue::None),
            Eval::Maybe(doubts) => doubts,
        };
        let def = self.impls.def(key);
        let Some(value) = def.assoc.get(&of.name) else {
            let default = self.impls.default_of(&of.name, &subject, &of_trait)?;
            return Ok(match default {
                Some(value) => AssocValue::Known(value),
                None => AssocValue::Unknown(vec![Doubt::ForeignTrait(of_trait.key)]),
            });
        };
        let written = value;
        let value = written.replace(&|leaf| match leaf {
            Leaf::Param(key) => values.get(key).cloned(),
            Leaf::Var(_) | Leaf::ConstVar(_) => None,
        });
        let value = of_trait.given_further(written, self.resolve(&value), def);
        // Of a function in a `Box`, only the function says whether it returns the same type for every lifetime.
        if let Ty::Assoc(inner) = &value
            && of_trait.is_for_all()
            && let AssocValue::Unknown(doubts) = self.value_of(inner)?
        {
            return Ok(AssocValue::Unknown(doubts));
        }
        let made: Vec<_> = values.values().cloned().collect();
        let is_open =
            value.any(&mut |ty| matches!(ty, Ty::Var(_)) && made.contains(&Arg::Type(ty.clone())));
        // With an unknown in the question, the doubts are about that, and it is asked again when more is known.
        let is_doubted = !doubts.is_empty() && (is_open || is_closed);
        Ok(match is_doubted {
            true => AssocValue::Unknown(doubts),
            false => AssocValue::Known(value),
        })
    }
}

/// Types that only the compiler knows, without an impl that says them.
impl Solver<'_, '_> {
    /// What a pointer to `ty` holds besides the address (`ptr_metadata_ty_or_tail` of rustc).
    fn metadata_of(&mut self, ty: &Ty) -> Solved<AssocValue> {
        let known = self.impls.links.known;
        let none = || AssocValue::Known(Ty::Tuple(Vec::new()));
        let mut tail = ty.clone();
        for _ in 0..MAX_DEPTH {
            let parts = match &tail {
                Ty::Tuple(parts) => parts.clone(),
                Ty::Item(TypeKey::Own(id), args) => match self.impls.links.def(*id)? {
                    TypeDefNode::Struct(_) => self.impls.parts_of(*id, args)?,
                    _ => return Ok(none()),
                },
                Ty::Item(TypeKey::Std(id), args) => match known.type_of(*id) {
                    of if of.is_struct() => of.parts_with(args),
                    _ => return Ok(none()),
                },
                Ty::Builtin("str") | Ty::Slice(_) => {
                    return Ok(AssocValue::Known(Ty::Builtin("usize")));
                }
                Ty::Object(_) => {
                    let of = TypeKey::Std(known.type_named("ptr::DynMetadata"));
                    return Ok(AssocValue::Known(Ty::Item(of, vec![Arg::Type(tail)])));
                }
                Ty::Param(_) | Ty::Assoc(_) | Ty::Opaque(..) => {
                    let sized = TraitRef::plain(TraitKey::Std(known.sized()));
                    return Ok(match self.choose(&tail, &sized)? {
                        Choice::Found { .. } => none(),
                        Choice::Maybe(doubts) => AssocValue::Unknown(doubts),
                        Choice::No if tail == *ty => AssocValue::Fixed,
                        Choice::No => AssocValue::Known(Ty::Assoc(Box::new(AssocOf {
                            subject: tail,
                            of_trait: TraitRef::plain(TraitKey::Std(
                                known.trait_named("ptr::Pointee"),
                            )),
                            name: "Metadata".to_string(),
                        }))),
                    });
                }
                Ty::Open(id) => return Ok(AssocValue::Unknown(vec![Doubt::Type(*id)])),
                Ty::Outside { path, .. } => {
                    return Ok(AssocValue::Unknown(vec![Doubt::ForeignType(path.clone())]));
                }
                Ty::Var(_) => {
                    let sized = TraitRef::plain(TraitKey::Std(known.sized()));
                    let goal = tail.has(sized);
                    return Ok(AssocValue::Unknown(vec![Doubt::If(Box::new(goal))]));
                }
                Ty::Builtin(_)
                | Ty::Reference(..)
                | Ty::Pointer(..)
                | Ty::Array(..)
                | Ty::Function { .. }
                | Ty::Code(_)
                | Ty::Never => return Ok(none()),
            };
            let Some(last) = parts.last() else {
                return Ok(none());
            };
            tail = self.normal(last)?;
        }
        Ok(AssocValue::Unknown(vec![Doubt::TooDeep]))
    }

    /// The type of the number that says which variant a value has (`discriminant_ty` of rustc).
    fn discriminant_of(&mut self, ty: &Ty) -> Solved<AssocValue> {
        let number = match ty {
            Ty::Item(TypeKey::Own(id), _) => match self.impls.links.def(*id)? {
                TypeDefNode::Enum(node) => super::places::discriminant_of(&node.attributes),
                _ => "u8",
            },
            Ty::Item(TypeKey::Std(id), _) => {
                let of = self.impls.links.known.type_of(*id);
                let number = of.discriminant.as_deref().unwrap_or("u8");
                let mut names = BUILTIN_TYPES.into_iter();
                names.find(|name| *name == number).expect("a number")
            }
            Ty::Code(own) if matches!(own.id.of, CodeOf::Async { .. }) => "u32",
            Ty::Param(_) | Ty::Assoc(_) | Ty::Opaque(..) => return Ok(AssocValue::Fixed),
            Ty::Open(id) => return Ok(AssocValue::Unknown(vec![Doubt::Type(*id)])),
            Ty::Outside { path, .. } => {
                return Ok(AssocValue::Unknown(vec![Doubt::ForeignType(path.clone())]));
            }
            _ => "u8",
        };
        Ok(AssocValue::Known(Ty::Builtin(number)))
    }
}

/// `of` with its unknowns numbered in the order in which they come, going on from those in `vars`.
fn numbered<T: WithLeaves>(of: &T, vars: &mut Vec<Arg>) -> T {
    let vars = RefCell::new(vars);
    let number = |var: Arg| {
        let mut vars = vars.borrow_mut();
        let known = vars.iter().position(|own| *own == var);
        known.unwrap_or_else(|| {
            vars.push(var);
            vars.len() - 1
        }) as u32
    };
    of.put(&|leaf| match leaf {
        Leaf::Var(var) => Some(Arg::Type(Ty::Var(number(Arg::Type(Ty::Var(var)))))),
        Leaf::ConstVar(var) => Some(Arg::Const(Const::Var(number(Arg::Const(Const::Var(var)))))),
        Leaf::Param(_) => None,
    })
}

/// The unknown that has this number.
fn named_by(vars: &[Arg], leaf: Leaf<'_>) -> Option<Arg> {
    match leaf {
        Leaf::Var(number) | Leaf::ConstVar(number) => Some(vars[number as usize].clone()),
        Leaf::Param(_) => None,
    }
}

impl Fitting<'_> {
    fn eval_with_own(&self) -> Eval {
        match &self.eval {
            Eval::Yes if self.own.is_empty() => Eval::Yes,
            Eval::Maybe(more) => {
                let mut more = more.clone();
                add_doubts(&mut more, self.own.iter().cloned());
                Eval::Maybe(more)
            }
            Eval::Yes => Eval::Maybe(self.own.clone()),
            Eval::No => Eval::No,
        }
    }
}

impl Eval {
    fn each_doubt(&self, change: impl FnMut(&Doubt) -> Doubt) -> Eval {
        match self {
            Eval::Maybe(doubts) => Eval::Maybe(doubts.iter().map(change).collect()),
            Eval::Yes | Eval::No => self.clone(),
        }
    }
}

trait WithLeaves {
    fn put(&self, put: PutIn<'_>) -> Self;
}

impl WithLeaves for Goal {
    fn put(&self, put: PutIn<'_>) -> Self {
        self.replace(put)
    }
}

impl WithLeaves for Doubt {
    fn put(&self, put: PutIn<'_>) -> Self {
        self.replace(put)
    }
}

impl WithLeaves for Arg {
    fn put(&self, put: PutIn<'_>) -> Self {
        self.replace(put)
    }
}

fn is_var(ty: &Ty) -> bool {
    matches!(ty, Ty::Var(_) | Ty::Array(_, Const::Var(_)))
        || matches!(ty, Ty::Item(_, args) | Ty::Outside { args, .. } if args.iter().any(is_const_var))
}

impl Ty {
    /// Whether an unknown of the question is in it.
    pub(in crate::resolve) fn has_vars(&self) -> bool {
        self.any(&mut |part| {
            let args = match part {
                Ty::Assoc(of) => &of.of_trait.args[..],
                _ => &[],
            };
            is_var(part) || args.iter().any(is_const_var)
        })
    }
}

pub(super) fn is_const_var(arg: &Arg) -> bool {
    matches!(arg, Arg::Const(Const::Var(_)))
}

impl TraitRef {
    pub(super) fn with_types(&self, change: &dyn Fn(&Ty) -> Ty) -> TraitRef {
        let args = self.args.iter().map(|arg| match arg {
            Arg::Type(ty) => Arg::Type(change(ty)),
            Arg::Const(_) | Arg::Open(_) => arg.clone(),
        });
        self.with_args(args.collect())
    }
}

impl Goal {
    pub(super) fn with_types(&self, change: &dyn Fn(&Ty) -> Ty) -> Goal {
        match self {
            Goal::Has(ty, of) => change(ty).has(of.with_types(change)),
            Goal::Equal(of, ty) => Goal::Equal(
                AssocOf {
                    subject: change(&of.subject),
                    of_trait: of.of_trait.with_types(change),
                    name: of.name.clone(),
                },
                change(ty),
            ),
            Goal::Unknown(_) => self.clone(),
        }
    }

    fn has_vars(&self) -> bool {
        let of_trait = match self {
            Goal::Has(_, of_trait) => of_trait,
            Goal::Equal(of, _) => &of.of_trait,
            Goal::Unknown(_) => return false,
        };
        of_trait.args.iter().any(is_const_var) || self.has(&mut is_var)
    }

    /// Whether a type in it is such a one.
    pub(super) fn has(&self, is: &mut dyn FnMut(&Ty) -> bool) -> bool {
        let in_trait = |of: &TraitRef, is: &mut dyn FnMut(&Ty) -> bool| of.any(is);
        match self {
            Goal::Has(ty, of) => ty.any(is) || in_trait(of, is),
            Goal::Equal(of, ty) => ty.any(is) || of.subject.any(is) || in_trait(&of.of_trait, is),
            Goal::Unknown(_) => false,
        }
    }
}

fn by_language(by: By, more: Vec<Goal>) -> Choice {
    Choice::Found {
        by,
        values: Values::new(),
        more,
        eval: None,
    }
}

/// What `impl Shape` promises, about the type with its bounds. In these it stands without them, and nothing is known of that:
/// an unknown must not become it.
fn goals_of_opaque(ty: &Ty) -> Vec<Goal> {
    let Ty::Opaque(id, bounds) = ty else {
        return Vec::new();
    };
    let whole = |part: &Ty| swap_hidden(part, *id, ty);
    let goals = bounds.iter().cloned();
    goals.map(|goal| goal.with_types(&whole)).collect()
}

/// `ty` with `new` in every place of `old`.
pub(super) fn swap(ty: &Ty, old: &Ty, new: &Ty) -> Ty {
    if ty == old {
        return new.clone();
    }
    ty.each(&|part| swap(part, old, new))
}

/// `ty` with `new` in every place of the `impl Shape` that is `old`. In what this asks for, it stands without that.
pub(super) fn swap_hidden(ty: &Ty, old: OpaqueId, new: &Ty) -> Ty {
    match ty {
        Ty::Opaque(id, _) if *id == old => new.clone(),
        _ => ty.each(&|part| swap_hidden(part, old, new)),
    }
}

/// Whether both have the same outermost layer. An impl for `Lamp<u8>` decides about every `Lamp<_>` whether it can be
/// `Send` by what is in it.
pub(super) fn is_same_head(a: &Ty, b: &Ty) -> bool {
    match (a, b) {
        (Ty::Item(a, _), Ty::Item(b, _)) => a == b,
        (Ty::Reference(a, _), Ty::Reference(b, _)) | (Ty::Pointer(a, _), Ty::Pointer(b, _)) => {
            a == b
        }
        (Ty::Outside { path: a, .. }, Ty::Outside { path: b, .. }) => a == b,
        (Ty::Object(_), Ty::Object(_)) => true,
        _ => false,
    }
}
