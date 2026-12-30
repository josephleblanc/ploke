//! Whether a type has a trait, as rustc decides it (`rustc_trait_selection::traits::select`).
//!
//! A question is a list of goals. Each is answered by a bound in scope, an impl or a rule of the language, which can lead
//! to more goals. Of several impls, those whose own conditions fail do not count. "No" is only said if every place that
//! can have the impl is known. Everything else is not decided, with the reason.

use std::collections::HashMap;
use std::sync::RwLock;

use itertools::Itertools;

use super::{
    ImplDef, ImplKey, Impls,
    ty::{Arg, AssocOf, Const, Doubt, Goal, Leaf, ParamKey, TraitKey, TraitRef, Ty, TypeKey},
};
use crate::{error::SynParserError, parser::nodes::TypeDefNode};

/// How far a question may lead to others inside of each other. rustc stops at 128.
const MAX_DEPTH: usize = 48;

/// How many goals one question may have in all.
const MAX_WORK: usize = 20_000;

/// How many types can be in a type. What an associated type stands for can have that type in it again.
const MAX_SIZE: usize = 400;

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
    },
    No,
    Maybe(Vec<Doubt>),
}

/// What the parameters of the chosen impl stand for.
pub(super) type Values = HashMap<ParamKey, Arg>;

#[derive(Clone)]
pub(super) enum AssocValue {
    Known(Ty),
    /// It is some type, and nobody knows which: `T::Unit` for `T: Shape`.
    Fixed,
    /// The type does not have the trait.
    None,
    Unknown(Vec<Doubt>),
}

#[derive(Clone, Copy)]
pub(super) struct Mark {
    changes: usize,
    doubts: usize,
}

struct OpenGoal {
    ty: Ty,
    of_trait: TraitRef,
    /// `Send` and the like hold if nothing speaks against them, so a circle is fine.
    is_auto: bool,
}

pub(super) struct Solver<'s, 'a> {
    impls: &'s Impls<'a>,
    /// What is known of the parameters, with all supertraits.
    known: &'s [Goal],
    /// Whether what is known says nothing of types without parameters.
    is_general: bool,
    /// The same of unknowns: it counts for these only, and does not say what they are.
    pub(super) of_vars: Vec<Goal>,
    values: Vec<Option<Arg>>,
    changes: Vec<u32>,
    doubts: Vec<Doubt>,
    open: Vec<OpenGoal>,
    /// Goals without unknowns that are settled.
    settled: HashMap<Goal, Eval>,
    /// The same for `<Lamp as Shape>::Unit`.
    settled_assoc: HashMap<AssocOf, AssocValue>,
    /// The outermost open goal that a circle led to. What is inside of that circle is only true there.
    circle: usize,
    depth: usize,
    work: usize,
}

/// Answers that hold in all code: about types without parameters. Bodies are done in parallel, and ask the same again.
#[derive(Default)]
pub(super) struct Shared {
    settled: RwLock<HashMap<Goal, Eval>>,
    assoc: RwLock<HashMap<AssocOf, AssocValue>>,
}

/// Whether nothing in the type has a meaning only in one place.
fn is_same_everywhere(ty: &Ty) -> bool {
    !ty.any(&mut |part| matches!(part, Ty::Param(_) | Ty::Assoc(_) | Ty::Var(_)))
}

/// Another question can get to an end where this one had to stop.
fn has_end(doubts: &[Doubt]) -> bool {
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
            values: Vec::new(),
            changes: Vec::new(),
            doubts: Vec::new(),
            open: Vec::new(),
            settled: HashMap::new(),
            settled_assoc: HashMap::new(),
            circle: usize::MAX,
            depth: 0,
            work: 0,
        }
    }

    /// An unknown that can be what the parameter `of` can be.
    pub(super) fn new_var_for(&mut self, of: &Arg) -> Arg {
        self.values.push(None);
        let var = self.values.len() as u32 - 1;
        match of {
            Arg::Type(_) => Arg::Type(Ty::Var(var)),
            Arg::Const(_) => Arg::Const(Const::Var(var)),
        }
    }

    /// `ty` with an unknown for each argument in it that is open.
    pub(super) fn open_as_vars(&mut self, ty: &Ty) -> Ty {
        let mut ty = ty.clone();
        if let Ty::Item(_, args) | Ty::Outside { args, .. } = &mut ty {
            let new = args.iter().map(|arg| match arg {
                Arg::Type(Ty::Open(_)) => self.new_var_for(arg),
                Arg::Const(Const::Written(text)) if text == "_" => self.new_var_for(arg),
                Arg::Type(ty) => Arg::Type(self.open_as_vars(ty)),
                Arg::Const(_) => arg.clone(),
            });
            *args = new.collect();
        }
        ty
    }

    pub(super) fn mark(&self) -> Mark {
        Mark {
            changes: self.changes.len(),
            doubts: self.doubts.len(),
        }
    }

    pub(super) fn undo(&mut self, mark: Mark) {
        for var in self.changes.drain(mark.changes..) {
            self.values[var as usize] = None;
        }
        self.doubts.truncate(mark.doubts);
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

    fn known_of(&self, leaf: Leaf<'_>) -> Option<Arg> {
        let Leaf::Var(var) = leaf else {
            return None;
        };
        Some(match self.values[var as usize].as_ref()? {
            Arg::Type(ty) => Arg::Type(self.resolve(ty)),
            Arg::Const(value) => Arg::Const(self.head_const(value)),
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

    fn unify(&mut self, a: &Ty, b: &Ty) -> Solved<bool> {
        let (a, b) = (self.head(a), self.head(b));
        Ok(match (&a, &b) {
            (Ty::Var(a), Ty::Var(b)) if a == b => true,
            (Ty::Var(var), other) | (other, Ty::Var(var)) => {
                let other = self.resolve(other);
                if other.any(&mut |ty| *ty == Ty::Var(*var)) {
                    return Ok(false);
                }
                self.set(*var, Arg::Type(other));
                true
            }
            (Ty::Assoc(own), Ty::Assoc(other)) if self.is_same_assoc(own, other)? => true,
            (Ty::Assoc(of), other) | (other, Ty::Assoc(of)) => match self.value_of(of)? {
                AssocValue::Known(ty) => self.unify(&ty, other)?,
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
                },
                Ty::Function {
                    parameters: b,
                    output: other,
                    is_unsafe: b_unsafe,
                    is_variadic: b_variadic,
                    abi: b_abi,
                },
            ) => {
                is_unsafe == b_unsafe
                    && is_variadic == b_variadic
                    && abi == b_abi
                    && self.unify_all(a, b)?
                    && self.unify(own, other)?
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
                (Arg::Type(Ty::Open(id)), _) | (_, Arg::Type(Ty::Open(id))) => {
                    self.doubt(Doubt::Type(*id))
                }
                _ => false,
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
            (Const::Var(a), Const::Var(b)) if a == b => true,
            (Const::Var(var), other) | (other, Const::Var(var)) => {
                self.set(*var, Arg::Const(other.clone()));
                true
            }
            (Const::Param(a), Const::Param(b)) => a == b,
            (Const::Written(_), Const::Written(_)) => match (a.value(), b.value()) {
                (Some(own), Some(other)) => own == other,
                _ => self.doubt(Doubt::Consts(a, b)),
            },
            (Const::Param(_), other) | (other, Const::Param(_)) => match other.value() {
                Some(_) => false,
                None => self.doubt(Doubt::Consts(a, b)),
            },
        }
    }

    /// `dyn Shape<Unit = u8> + Send`: the same traits with the same arguments, in any order.
    fn unify_objects(&mut self, a: &[Goal], b: &[Goal]) -> Solved<bool> {
        for (own, others) in [(a, b), (b, a)] {
            for goal in own {
                let mut has_same = false;
                for other in others {
                    let is_same = match (goal, other) {
                        (Goal::Has(_, a), Goal::Has(_, b)) => self.unify_traits(a, b)?,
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
        if let (TraitKey::Outside { .. }, _) | (_, TraitKey::Outside { .. }) = (&a.key, &b.key) {
            // `impl other::BitOr for Lamp`: only that package knows the defaults.
            let least = args.0.len().min(args.1.len());
            args = (&args.0[..least], &args.1[..least]);
        }
        Ok(self.is_same_trait(&a.key, &b.key) && self.unify_args(args.0, args.1)?)
    }

    fn is_same_trait(&mut self, a: &TraitKey, b: &TraitKey) -> bool {
        match (a, b) {
            (TraitKey::Outside { path: a, .. }, TraitKey::Outside { path: b, .. }) => {
                a == b && !a.is_empty() || self.doubt(Doubt::Paths(a.clone(), b.clone()))
            }
            // A package that passes on a trait of `std` keeps its name. There are no aliases of traits.
            (TraitKey::Outside { path, .. }, TraitKey::Std(id))
            | (TraitKey::Std(id), TraitKey::Outside { path, .. }) => {
                let known = self.impls.links.known.trait_of(*id);
                let known: Vec<_> = known.path.split("::").map(str::to_string).collect();
                (path.is_empty() || path.last() == known.last())
                    && self.doubt(Doubt::Paths(path.clone(), known))
            }
            (TraitKey::Outside { path, .. }, TraitKey::Own(_))
            | (TraitKey::Own(_), TraitKey::Outside { path, .. }) => {
                path.is_empty() && self.doubt(Doubt::Paths(Vec::new(), Vec::new()))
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
        let mut waiting = goals;
        loop {
            let before = waiting.iter().map(|goal| self.resolve_goal(goal));
            let before: Vec<_> = before.collect();
            let mut doubts = Vec::new();
            let mut left = Vec::new();
            for goal in waiting {
                match self.prove_one(&goal)? {
                    Eval::Yes => {}
                    Eval::No => return Ok(Eval::No),
                    Eval::Maybe(more) => {
                        add_doubts(&mut doubts, more);
                        left.push(goal);
                    }
                }
            }
            if left.is_empty() {
                return Ok(Eval::Yes);
            }
            if left.len() == before.len() {
                let now = left.iter().map(|goal| self.resolve_goal(goal));
                if now.eq(before) {
                    return Ok(Eval::Maybe(doubts));
                }
            }
            waiting = left;
        }
    }

    fn prove_one(&mut self, goal: &Goal) -> Solved<Eval> {
        self.work += 1;
        if self.depth >= MAX_DEPTH || self.work >= MAX_WORK {
            return Ok(Eval::Maybe(vec![Doubt::TooDeep]));
        }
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
        let (ty, of_trait) = self.settled(ty, of_trait)?;
        let goal = ty.clone().has(of_trait.clone());
        if let Some(known) = self.settled.get(&goal) {
            return Ok(known.clone());
        }
        let is_shared = self.is_general && self.of_vars.is_empty() && {
            !goal.has(&mut |part| !is_same_everywhere(part))
                && !of_trait
                    .args
                    .iter()
                    .any(|arg| matches!(arg, Arg::Const(Const::Param(_) | Const::Var(_))))
        };
        if is_shared {
            let settled = self.impls.shared.settled.read().expect("no panic");
            if let Some(known) = settled.get(&goal) {
                return Ok(known.clone());
            }
        }
        if ty.size() > MAX_SIZE {
            return Ok(Eval::Maybe(vec![Doubt::TooDeep]));
        }
        let mut circle = self.open.iter();
        let circle = circle.rposition(|goal| goal.ty == ty && goal.of_trait == of_trait);
        if let Some(at) = circle {
            self.circle = self.circle.min(at);
            // Two types that nobody knows can be different ones.
            if goal.has(&mut |ty| *ty == Ty::Open(None)) {
                return Ok(Eval::Maybe(vec![Doubt::Type(None)]));
            }
            return Ok(match self.open[at..].iter().all(|goal| goal.is_auto) {
                true => Eval::Yes,
                false => Eval::No,
            });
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
            is_auto,
        });
        let found = match self.choose_among(&ty, &of_trait)? {
            Choice::Found { more, .. } => self.prove(more)?,
            Choice::No => Eval::No,
            Choice::Maybe(doubts) => Eval::Maybe(doubts),
        };
        self.open.pop();
        if self.leaves_circle() && self.of_vars.is_empty() && !goal.has_vars() {
            if is_shared && !matches!(&found, Eval::Maybe(doubts) if !has_end(doubts)) {
                let mut settled = self.impls.shared.settled.write().expect("no panic");
                settled.insert(goal, found.clone());
            } else {
                self.settled.insert(goal, found.clone());
            }
        }
        Ok(found)
    }

    /// Whether what was just found holds everywhere, and not only inside of the goals that are still open.
    fn leaves_circle(&mut self) -> bool {
        if self.circle >= self.open.len() {
            self.circle = usize::MAX;
        }
        self.circle == usize::MAX
    }

    /// The question with everything put in that is known, also for `<T as Shape>::Unit`.
    fn settled(&mut self, ty: &Ty, of_trait: &TraitRef) -> Solved<(Ty, TraitRef)> {
        let ty = self.normal(ty)?;
        let mut args = Vec::new();
        for arg in &of_trait.args {
            args.push(match arg {
                Arg::Type(ty) => Arg::Type(self.normal(ty)?),
                Arg::Const(value) => Arg::Const(self.head_const(value)),
            });
        }
        let of_trait = TraitRef {
            key: of_trait.key.clone(),
            args,
        };
        Ok((ty, of_trait))
    }

    /// `ty` with the value of each associated type in it that has one.
    pub(super) fn normal(&mut self, ty: &Ty) -> Solved<Ty> {
        let mut ty = self.resolve(ty);
        for _ in 0..MAX_DEPTH {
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
        let goal = ty.clone().has(of_trait.clone());
        if !self.of_vars.is_empty() && {
            let of_vars = self.of_vars.iter();
            of_vars.map(|own| self.resolve_goal(own)).contains(&goal)
        } {
            return Ok(by_language(By::Bound, Vec::new()));
        }
        let mut doubts = Vec::new();
        // Bounds come first, as in rustc: `T: Shape` counts more than `impl<T> Shape for T`.
        let bounds = self.bounds_about(ty)?;
        let bounds = bounds.iter().chain(self.known);
        let mut fitting = Vec::new();
        for goal in bounds {
            let Goal::Has(subject, bound) = goal else {
                continue;
            };
            let mark = self.mark();
            let is_same = self.unify(subject, ty)? && self.unify_traits(bound, of_trait)?;
            let (is_exact, has_changes) = (
                self.doubts.len() == mark.doubts,
                self.changes.len() != mark.changes,
            );
            let more = self.doubts[mark.doubts..].to_vec();
            self.undo(mark);
            match (is_same, is_exact) {
                (true, true) if !has_changes => return Ok(by_language(By::Bound, Vec::new())),
                (true, true) => fitting.push((subject, bound)),
                (true, false) => add_doubts(&mut doubts, more),
                (false, _) => {}
            }
        }
        // As in rustc, a bound does not say what a type is that nobody knows.
        if let Ty::Var(_) = ty {
            return Ok(Choice::Maybe(vec![Doubt::If(Box::new(goal))]));
        }
        match &fitting[..] {
            [(subject, bound)] if doubts.is_empty() => {
                self.unify(subject, ty)?;
                self.unify_traits(bound, of_trait)?;
                return Ok(by_language(By::Bound, Vec::new()));
            }
            [] => {}
            _ => return Ok(Choice::Maybe(vec![Doubt::Several])),
        }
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

    fn among_impls(
        &mut self,
        ty: &Ty,
        of_trait: &TraitRef,
        mut doubts: Vec<Doubt>,
    ) -> Solved<Choice> {
        let impls = self.impls;
        let mut fitting: Vec<(&ImplDef, Eval)> = Vec::new();
        let candidates: Vec<_> = impls.of_trait(&of_trait.key, ty).collect();
        for def in candidates {
            let mark = self.mark();
            if let Some((_, more)) = self.fit(def, ty, of_trait)? {
                let own = self.doubts[mark.doubts..].to_vec();
                match self.prove(more)? {
                    Eval::No => {}
                    Eval::Yes if own.is_empty() => fitting.push((def, Eval::Yes)),
                    Eval::Yes => fitting.push((def, Eval::Maybe(own))),
                    Eval::Maybe(mut more) => {
                        add_doubts(&mut more, own);
                        fitting.push((def, Eval::Maybe(more)));
                    }
                }
            }
            self.undo(mark);
        }
        let is_open = ty.clone().has(of_trait.clone()).has_vars();
        // Without unknowns, two impls never fit both: rustc refuses such a crate.
        let sure = fitting.iter().position(|(_, eval)| *eval == Eval::Yes);
        let chosen = match (&fitting[..], sure) {
            ([_], _) => Some(0),
            (_, Some(at)) if !is_open => Some(at),
            _ => None,
        };
        if let Some(at) = chosen {
            let (def, eval) = &fitting[at];
            if def.is_negative {
                return Ok(match eval {
                    Eval::Yes => Choice::No,
                    Eval::Maybe(more) => Choice::Maybe(more.clone()),
                    Eval::No => unreachable!("such an impl is left out"),
                });
            }
            let mark = self.mark();
            let (values, more) = self.fit(def, ty, of_trait)?.expect("it fitted before");
            let own = self.doubts.split_off(mark.doubts);
            if !own.is_empty() {
                self.undo(mark);
                add_doubts(&mut doubts, own);
                return Ok(Choice::Maybe(doubts));
            }
            return Ok(Choice::Found {
                by: By::Impl(def.key),
                values,
                more,
            });
        }
        if fitting.is_empty() {
            add_doubts(&mut doubts, self.impls.places_unread(ty, of_trait));
            return Ok(match doubts.is_empty() {
                true => Choice::No,
                false => Choice::Maybe(doubts),
            });
        }
        for (_, eval) in fitting {
            match eval {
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
        let values = self.with_vars(def);
        let put = |leaf: Leaf<'_>| match leaf {
            Leaf::Param(key) => values.get(key).cloned(),
            Leaf::Var(_) => None,
        };
        let header = def.of_trait.as_ref().map(|header| header.replace(&put));
        let is_same = self.unify(&def.self_type.replace(&put), ty)?
            && match header {
                Some(header) => self.unify_traits(&header, of_trait)?,
                None => false,
            };
        let more = def.asks.iter().map(|goal| goal.replace(&put)).collect();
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
            Ty::Opaque(_, bounds) => bounds.clone(),
            Ty::Assoc(of) => self.impls.links.assoc_bounds(of)?,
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
        if of.is_auto {
            return self.by_parts(ty, of_trait).map(Some);
        }
        Ok(match (of.path.as_str(), ty) {
            ("marker::Sized", _) => Some(self.sized(ty, of_trait)?),
            // All types have these but one that is declared in `extern`, which has no node.
            ("marker::Destruct" | "marker::PointeeSized" | "marker::MetaSized", _) => all_have(&[]),
            ("marker::Tuple", Ty::Tuple(_)) | ("ops::FnPtr", Ty::Function { .. }) => all_have(&[]),
            ("marker::Tuple" | "ops::FnPtr", _) => match ty {
                Ty::Open(_) | Ty::Outside { .. } | Ty::Assoc(_) => None,
                _ => Some(Choice::No),
            },
            ("clone::Clone" | "marker::Copy", Ty::Tuple(parts)) => all_have(parts),
            ("clone::Clone" | "marker::Copy", Ty::Function { .. }) => all_have(&[]),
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
        let parts = match ty {
            Ty::Item(TypeKey::Own(id), args) => {
                let unread: Vec<_> = impls.macros_on(*id).map(Doubt::Macro).collect();
                if !unread.is_empty() {
                    return Ok(Choice::Maybe(unread));
                }
                impls.parts_of(*id, args)?
            }
            Ty::Item(TypeKey::Std(id), args) => match impls.links.known.type_of(*id) {
                // It has no field, but counts as one of its parameter.
                of if of.path == "marker::PhantomData" => {
                    let types = args.iter().filter_map(|arg| match arg {
                        Arg::Type(ty) => Some(ty.clone()),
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

    // ---- Associated types ----

    /// What `<X as Shape>::Unit` is.
    pub(super) fn value_of(&mut self, of: &AssocOf) -> Solved<AssocValue> {
        self.work += 1;
        if self.depth >= MAX_DEPTH || self.work >= MAX_WORK {
            return Ok(AssocValue::Unknown(vec![Doubt::TooDeep]));
        }
        let whole = Ty::Assoc(Box::new(of.clone()));
        let is_closed = self.of_vars.is_empty() && !self.resolve(&whole).any(&mut is_var);
        if is_closed && let Some(known) = self.settled_assoc.get(of) {
            return Ok(known.clone());
        }
        let is_shared = is_closed && self.is_general && {
            let consts = of.of_trait.args.iter();
            let mut consts = consts.filter(|arg| matches!(arg, Arg::Const(_)));
            is_same_everywhere(&of.subject)
                && consts.next().is_none()
                && of.of_trait.args.iter().all(|arg| match arg {
                    Arg::Type(ty) => is_same_everywhere(ty),
                    Arg::Const(_) => false,
                })
        };
        if is_shared {
            let assoc = self.impls.shared.assoc.read().expect("no panic");
            if let Some(known) = assoc.get(of) {
                return Ok(known.clone());
            }
        }
        self.depth += 1;
        let found = self.value_inside(of);
        self.depth -= 1;
        let found = found?;
        let has_vars = matches!(&found, AssocValue::Known(ty) if ty.any(&mut is_var));
        if is_closed && !has_vars && self.leaves_circle() {
            if is_shared && !matches!(&found, AssocValue::Unknown(doubts) if !has_end(doubts)) {
                let mut assoc = self.impls.shared.assoc.write().expect("no panic");
                assoc.insert(of.clone(), found.clone());
            } else {
                self.settled_assoc.insert(of.clone(), found.clone());
            }
        }
        Ok(found)
    }

    fn value_inside(&mut self, of: &AssocOf) -> Solved<AssocValue> {
        let (subject, of_trait) = self.settled(&of.subject, &of.of_trait)?;
        let bounds = self.bounds_about(&subject)?;
        let mut doubts = Vec::new();
        for goal in bounds.iter().chain(self.known) {
            let Goal::Equal(known, value) = goal else {
                continue;
            };
            if known.name != of.name {
                continue;
            }
            let mark = self.mark();
            let is_same = self.unify(&known.subject, &subject)?
                && self.unify_traits(&known.of_trait, &of_trait)?;
            let more = self.doubts.split_off(mark.doubts);
            if is_same && more.is_empty() {
                return Ok(AssocValue::Known(value.clone()));
            }
            self.undo(mark);
            if is_same {
                add_doubts(&mut doubts, more);
            }
        }
        if !doubts.is_empty() {
            return Ok(AssocValue::Unknown(doubts));
        }
        if let (Ty::Function { output, .. }, "Output") = (&subject, of.name.as_str())
            && matches!(of_trait.key, TraitKey::Std(_))
        {
            return Ok(match self.choose_among(&subject, &of_trait)? {
                Choice::Found { .. } => AssocValue::Known((**output).clone()),
                Choice::No => AssocValue::None,
                Choice::Maybe(doubts) => AssocValue::Unknown(doubts),
            });
        }
        let (by, values, more) = match self.choose_among(&subject, &of_trait)? {
            Choice::Found { by, values, more } => (by, values, more),
            Choice::No => return Ok(AssocValue::None),
            Choice::Maybe(doubts) => return Ok(AssocValue::Unknown(doubts)),
        };
        let By::Impl(key) = by else {
            return Ok(match &subject {
                Ty::Object(_) => AssocValue::Unknown(vec![Doubt::Several]),
                _ => AssocValue::Fixed,
            });
        };
        // `impl<I: Iterator<Item = T>, T> Shape for I`: only what it asks says what `T` is.
        let doubts = match self.prove(more)? {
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
        let value = value.replace(&|leaf| match leaf {
            Leaf::Param(key) => values.get(key).cloned(),
            Leaf::Var(_) => None,
        });
        let value = self.resolve(&value);
        let made: Vec<_> = values.values().cloned().collect();
        let is_open =
            value.any(&mut |ty| matches!(ty, Ty::Var(_)) && made.contains(&Arg::Type(ty.clone())));
        Ok(match is_open && !doubts.is_empty() {
            true => AssocValue::Unknown(doubts),
            false => AssocValue::Known(value),
        })
    }
}

fn is_var(ty: &Ty) -> bool {
    matches!(ty, Ty::Var(_) | Ty::Array(_, Const::Var(_)))
        || matches!(ty, Ty::Item(_, args) | Ty::Outside { args, .. } if args.iter().any(is_const_var))
}

fn is_const_var(arg: &Arg) -> bool {
    matches!(arg, Arg::Const(Const::Var(_)))
}

impl Goal {
    fn has_vars(&self) -> bool {
        let of_trait = match self {
            Goal::Has(_, of_trait) => of_trait,
            Goal::Equal(of, _) => &of.of_trait,
            Goal::Unknown(_) => return false,
        };
        of_trait.args.iter().any(is_const_var) || self.has(&mut is_var)
    }

    /// Whether a type in it is such a one.
    fn has(&self, is: &mut dyn FnMut(&Ty) -> bool) -> bool {
        let in_trait = |of: &TraitRef, is: &mut dyn FnMut(&Ty) -> bool| {
            let mut args = of.args.iter();
            args.any(|arg| matches!(arg, Arg::Type(ty) if ty.any(is)))
        };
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
    }
}

/// `ty` with `new` in every place of `old`.
pub(super) fn swap(ty: &Ty, old: &Ty, new: &Ty) -> Ty {
    if ty == old {
        return new.clone();
    }
    ty.each(&|part| swap(part, old, new))
}

/// Whether both have the same outermost layer. An impl for `Lamp<u8>` decides about every `Lamp<_>` whether it can be
/// `Send` by what is in it.
fn is_same_head(a: &Ty, b: &Ty) -> bool {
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
