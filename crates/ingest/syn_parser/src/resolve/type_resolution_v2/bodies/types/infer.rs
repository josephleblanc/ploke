//! What a body says about the types that are not written: `design-inference.md`. The rules are named as there (R1 to R14).
//!
//! An unknown is *open* as long as rustc does not know it either, and *withheld* if rustc may know it and ploke does not.
//! What follows from two types being equal, or from a goal, is true whenever it is found. What rustc chooses by what it
//! knows at one place, ploke may choose only if nothing that counts there is withheld.

use std::cell::RefCell;

use super::*;
use crate::resolve::impls::{Adjust, CallAsked, Declares, Goal, Holds, Hole, Scheme, VarKind};

/// How often one goal is asked. Each time one more of its unknowns is known, and there can always be new ones.
const MAX_ASKED: usize = 64;
/// How deep the last field of a struct is looked for in its last field.
const MAX_INSIDE: usize = 32;

/// What said the type of an unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// R2
    Equal,
    /// R3
    Converted,
    /// R4 and R5
    Goal,
    /// R6
    Number,
}

impl Rule {
    pub fn label(self) -> &'static str {
        match self {
            Self::Equal => "equal",
            Self::Converted => "converted",
            Self::Goal => "goal",
            Self::Number => "number",
        }
    }
}

/// The rules that a type comes from, besides what is written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rules(u8);

impl Rules {
    fn add(&mut self, other: Rules) {
        self.0 |= other.0;
    }

    pub fn list(self) -> impl Iterator<Item = Rule> {
        let all = [Rule::Equal, Rule::Converted, Rule::Goal, Rule::Number];
        all.into_iter()
            .filter(move |rule| self.0 & Rules::from(*rule).0 != 0)
    }
}

impl From<Rule> for Rules {
    fn from(rule: Rule) -> Self {
        Self(1 << rule as u8)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Open,
    Withheld,
    Is(Part, Rule),
}

#[derive(Debug, Clone)]
struct Unknown {
    state: State,
    kind: VarKind,
    /// Why it is not known, if it stays so.
    gap: TypeGap,
}

/// A goal that has to hold and can still say something.
struct Waiting<'a> {
    site: Rc<CodeSite<'a>>,
    /// Its unknowns are [`OpenId::Code`] and [`Const::Var`], with the numbers of the body.
    goal: Goal,
    /// Those in it that were not known when it was asked last, and what they were then.
    about: Vec<(u32, (State, VarKind))>,
    asked: usize,
    /// Whether it has to hold. If not, only a whole answer counts.
    is_sure: bool,
}

enum Asks<'a> {
    Holds,
    /// More of its unknowns have to be known.
    Again(Waiting<'a>),
    /// Nothing more can be learned from it.
    Nothing,
}

#[derive(Default)]
pub(super) struct Unknowns<'a> {
    all: Vec<Unknown>,
    waiting: Vec<Waiting<'a>>,
    /// Whether something was learned since the goals were asked.
    has_news: bool,
    /// While something is only tried: what was there before.
    before: Option<Vec<(u32, Unknown)>>,
    /// Those that a value was converted to which never comes.
    never: Vec<u32>,
    /// Two types that have to be equal and are not (R13).
    pub(super) fault: Option<String>,
    /// The first one of the code that is read now. The earlier ones are done.
    first: usize,
}

impl Unknowns<'_> {
    /// What can be learned of an unknown. That it is a number can decide which impl fits.
    fn known_of(&self, number: u32) -> (State, VarKind) {
        let own = &self.all[number as usize];
        (own.state, own.kind)
    }
}

/// Whether two types are the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Same {
    Yes,
    /// Nobody can tell from what ploke knows.
    Maybe,
    No,
}

/// The unknowns of one question to the solver.
#[derive(Default)]
pub(super) struct Question {
    pub(super) vars: Vec<VarKind>,
    /// By the number in the question, that in the body.
    numbers: Vec<Option<u32>>,
}

/// The type of a value that comes from one of several places (`CoerceMany` in `rustc_hir_typeck/src/coercion.rs`).
#[derive(Clone)]
pub(super) struct Joined {
    /// What the first one is converted to.
    place: TyAt,
    /// Whether the code around says what the place is. Then each of them is converted to that.
    is_given: bool,
    /// What all of them are so far.
    found: Option<TyAt>,
    count: usize,
    /// The expressions whose values they are.
    values: Vec<ExprId>,
}

impl Joined {
    pub(super) fn place(&self) -> TyAt {
        self.place
    }

    pub(super) fn count(&self) -> usize {
        self.count
    }

    /// What the next one is converted to. `None` for the first one, if nobody says what the place is.
    pub(super) fn target(&self) -> Option<TyAt> {
        match self.is_given {
            true => Some(self.place),
            false => self.found,
        }
    }
}

fn doubt_if_same() -> TypeGap {
    TypeGap::Doubt("whether two types are the same".to_string())
}

fn number_of(ty: &Ty) -> Option<u32> {
    match ty {
        Ty::Open(Some(OpenId::Code(number))) => Some(*number),
        _ => None,
    }
}

impl<'a> Typing<'_, 'a, '_> {
    // ---- Unknowns ----

    fn add_unknown(&mut self, state: State, kind: VarKind, gap: TypeGap) -> u32 {
        self.unknowns.all.push(Unknown { state, kind, gap });
        self.unknowns.all.len() as u32 - 1
    }

    /// A type that other expressions say.
    pub(super) fn open(&mut self) -> TyAt {
        self.open_until(TypeGap::Later)
    }

    /// The same with the cause that it has if nothing says it.
    pub(super) fn open_until(&mut self, gap: TypeGap) -> TyAt {
        let number = self.add_unknown(State::Open, VarKind::Any, gap);
        self.table.unknown(number)
    }

    /// Fills an unknown from which nothing else was chosen, also if it was withheld.
    pub(super) fn decide(&mut self, ty: TyAt, value: TyAt) {
        if let Kind::Unknown(number) = self.kind(ty) {
            self.rule = Rule::Equal;
            self.set(number, Part::Type(value));
        }
    }

    pub(super) fn open_number(&mut self, is_float: bool) -> TyAt {
        let kind = match is_float {
            true => VarKind::Float,
            false => VarKind::Int,
        };
        let number = self.add_unknown(State::Open, kind, TypeGap::Number { is_float });
        self.table.unknown(number)
    }

    /// A type that rustc may know, and ploke does not because of `gap`.
    pub(super) fn hole(&mut self, gap: TypeGap) -> TyAt {
        let number = self.add_unknown(State::Withheld, VarKind::Any, gap);
        self.table.unknown(number)
    }

    /// Another type that is not known because `ty` is not.
    pub(super) fn hole_like(&mut self, ty: TyAt) -> TyAt {
        let gap = self.gap_of(ty);
        self.hole(gap)
    }

    /// Why `ty` is not known.
    pub(super) fn gap_of(&self, ty: TyAt) -> TypeGap {
        match self.table.kind(self.head(ty)) {
            Kind::Unknown(number) => self.unknowns.all[number as usize].gap.clone(),
            _ => TypeGap::Missed,
        }
    }

    /// `ty`, or what it is if it is an unknown.
    pub(super) fn head(&self, ty: TyAt) -> TyAt {
        let mut ty = ty;
        while let Kind::Unknown(number) = self.table.kind(ty)
            && let State::Is(Part::Type(known), _) = self.unknowns.all[number as usize].state
        {
            ty = known;
        }
        ty
    }

    pub(super) fn kind(&self, ty: TyAt) -> Kind {
        self.table.kind(self.head(ty))
    }

    fn state(&self, ty: TyAt) -> Option<State> {
        match self.kind(ty) {
            Kind::Unknown(number) => Some(self.unknowns.all[number as usize].state),
            _ => None,
        }
    }

    /// Whether all that is known of it is a name in a package that nobody has read. It can be an alias for a reference.
    pub(super) fn is_outside(&self, ty: TyAt) -> bool {
        match self.kind(ty) {
            Kind::Other(rest) => matches!(self.table.rest(rest), Ty::Outside { .. }),
            _ => false,
        }
    }

    /// Whether a `from` that becomes a `to` can be one reference that becomes another, where a name does not say it.
    pub(super) fn can_be_alias(&mut self, from: TyAt, to: TyAt) -> bool {
        let can_be_reference = |ty| {
            matches!(self.kind(ty), Kind::Reference(_) | Kind::Unknown(_)) || self.is_outside(ty)
        };
        let is_any = self.is_outside(from) || self.is_outside(to);
        let are_references = can_be_reference(from) && can_be_reference(to);
        is_any && are_references && self.tree(from) != self.tree(to)
    }

    pub(super) fn is_unknown(&self, ty: TyAt) -> bool {
        self.state(ty).is_some()
    }

    pub(super) fn is_open(&self, ty: TyAt) -> bool {
        self.state(ty) == Some(State::Open)
    }

    pub(super) fn is_withheld(&self, ty: TyAt) -> bool {
        self.state(ty) == Some(State::Withheld)
    }

    /// Whether it is a number of which only `1` or `1.0` is known.
    pub(super) fn open_kind(&self, ty: TyAt) -> Option<VarKind> {
        match self.kind(ty) {
            Kind::Unknown(number) => Some(self.unknowns.all[number as usize].kind),
            _ => None,
        }
    }

    fn head_const(&self, at: ConstAt) -> ConstAt {
        let mut at = at;
        while let Const::Var(number) = self.table.length(at)
            && let State::Is(Part::Const(known), _) = self.unknowns.all[*number as usize].state
        {
            at = known;
        }
        at
    }

    /// `ty` with everything put in that is known by now.
    pub(super) fn deep(&mut self, ty: TyAt) -> TyAt {
        let ty = self.head(ty);
        let parts = self.table.parts(ty).clone();
        if parts.is_empty() {
            return ty;
        }
        let new = parts.iter().map(|part| match part {
            Part::Type(ty) => Part::Type(self.deep(*ty)),
            Part::Const(at) => Part::Const(self.head_const(*at)),
        });
        let new: Vec<_> = new.collect();
        match new[..] == parts[..] {
            true => ty,
            false => self.table.with_parts(ty, &new),
        }
    }

    /// The type for questions that take the unknowns as they are.
    pub(super) fn tree(&mut self, ty: TyAt) -> Ty {
        let ty = self.deep(ty);
        self.table.tree(ty)
    }

    /// The same with the numbers of unknown constants. Only goals and the types of this module have these.
    fn whole_tree(&mut self, ty: TyAt) -> Ty {
        let ty = self.deep(ty);
        let all = &self.unknowns.all;
        self.table.tree_with(ty, &|number| {
            (all[number as usize].kind == VarKind::Const).then_some(Arg::Const(Const::Var(number)))
        })
    }

    /// `None` if it is not known by now.
    pub(super) fn const_of(&self, at: ConstAt) -> Option<Const> {
        match self.table.length(self.head_const(at)) {
            Const::Var(_) => None,
            value => Some(value.clone()),
        }
    }

    /// The unknowns in `ty` that are not known by now.
    pub(super) fn unknowns_in(&mut self, ty: TyAt) -> Vec<u32> {
        let ty = self.deep(ty);
        let mut found = Vec::new();
        self.table.each_unknown(ty, &mut |number| {
            if let Some(number) = number
                && !found.contains(&number)
            {
                found.push(number);
            }
        });
        found
    }

    fn change(&mut self, number: u32, change: impl FnOnce(&mut Unknown)) {
        let own = &mut self.unknowns.all[number as usize];
        if let Some(before) = &mut self.unknowns.before {
            before.push((number, own.clone()));
        }
        change(own);
    }

    fn set(&mut self, number: u32, value: Part) {
        let rule = self.rule;
        self.change(number, |own| own.state = State::Is(value, rule));
        self.unknowns.has_news = true;
    }

    /// R1: what is open in `ty` can have been decided where `gap` is.
    pub(super) fn withhold(&mut self, ty: TyAt, gap: &TypeGap) {
        for number in self.unknowns_in(ty) {
            self.withhold_one(number, gap);
        }
    }

    fn withhold_one(&mut self, number: u32, gap: &TypeGap) {
        if self.unknowns.all[number as usize].state == State::Open {
            self.change(number, |own| {
                own.state = State::Withheld;
                own.gap = gap.clone();
            });
            self.unknowns.has_news = true;
        }
    }

    // ---- Types from outside ----

    /// `ty` as a key. What is open in it without a cause is another unknown at each place: one that the rest of the code
    /// says for [`TypeGap::Later`], and one that is withheld for every other cause.
    pub(super) fn take(&mut self, ty: &Ty, gap: &TypeGap) -> TyAt {
        let ty = self.fresh(ty, gap);
        self.keyed(&ty)
    }

    /// `ty`, whose unknowns have the numbers of the body.
    pub(super) fn keyed(&mut self, ty: &Ty) -> TyAt {
        self.table.add(ty, &mut |table, id| match id {
            Some(OpenId::Code(number)) => table.unknown(number),
            _ => unreachable!("`fresh` gives each hole a number"),
        })
    }

    /// `ty` with a number for each hole, and with an unknown for each `T::Item` that a goal says.
    fn fresh(&mut self, ty: &Ty, gap: &TypeGap) -> Ty {
        let own = RefCell::new(self);
        ty.put_in(&|hole| own.borrow_mut().fresh_part(hole, gap))
    }

    pub(super) fn fresh_goal(&mut self, goal: &Goal, gap: &TypeGap) -> Goal {
        let own = RefCell::new(self);
        goal.put_in(&|hole| own.borrow_mut().fresh_part(hole, gap))
    }

    fn fresh_arg(&mut self, arg: &Arg, gap: &TypeGap) -> Arg {
        match arg {
            Arg::Type(ty) => Arg::Type(self.fresh(ty, gap)),
            Arg::Const(value) => {
                let new = self.fresh_part(Hole::Const(value), gap);
                new.unwrap_or_else(|| arg.clone())
            }
        }
    }

    fn fresh_part(&mut self, hole: Hole<'_>, gap: &TypeGap) -> Option<Arg> {
        let state = match gap {
            TypeGap::Later => State::Open,
            _ => State::Withheld,
        };
        let numbered = |number| Some(Arg::Type(Ty::Open(Some(OpenId::Code(number)))));
        match hole {
            Hole::Type(Ty::Open(None)) => {
                numbered(self.add_unknown(state, VarKind::Any, gap.clone()))
            }
            Hole::Type(Ty::Open(Some(OpenId::Code(_)))) => None,
            Hole::Type(Ty::Open(id)) => {
                let gap = match id {
                    Some(OpenId::Written(_) | OpenId::Std(_) | OpenId::Macro(_)) => {
                        TypeGap::doubted(self.impls, &[Doubt::Type(*id)])
                    }
                    _ => TypeGap::Written,
                };
                numbered(self.add_unknown(State::Withheld, VarKind::Any, gap))
            }
            Hole::Type(Ty::Assoc(of)) => {
                let of = AssocOf {
                    subject: self.fresh(&of.subject, gap),
                    of_trait: {
                        let args = of.of_trait.args.iter();
                        let args = args.map(|arg| self.fresh_arg(arg, gap));
                        of.of_trait.with_args(args.collect())
                    },
                    name: of.name.clone(),
                };
                let value = self.add_unknown(State::Open, VarKind::Any, TypeGap::Later);
                let ty = Ty::Open(Some(OpenId::Code(value)));
                self.add_goal(Goal::Equal(of, ty.clone()));
                Some(Arg::Type(ty))
            }
            Hole::Const(Const::Written(text)) if text == "_" => {
                let number = self.add_unknown(state, VarKind::Const, gap.clone());
                Some(Arg::Const(Const::Var(number)))
            }
            Hole::Type(_) | Hole::Const(_) => None,
        }
    }

    /// What a function declares, with an unknown for each parameter that `written` does not say.
    /// What `scheme` declares with new unknowns for its parameters, and these.
    pub(super) fn declared(&mut self, scheme: &Scheme, written: &[Arg]) -> (Declares, Vec<Arg>) {
        let values = scheme.params.iter().map(|param| match param {
            Arg::Type(_) => {
                let number = self.add_unknown(State::Open, VarKind::Any, TypeGap::Later);
                Arg::Type(Ty::Open(Some(OpenId::Code(number))))
            }
            Arg::Const(_) => {
                let number = self.add_unknown(State::Open, VarKind::Const, TypeGap::Later);
                Arg::Const(Const::Var(number))
            }
        });
        let mut values: Vec<_> = values.collect();
        for (at, arg) in scheme.own.clone().zip(written) {
            values[at] = self.fresh_arg(arg, &TypeGap::Later);
        }
        let mut found = scheme.with(&values);
        for goal in &found.asks {
            // It can say anything of the parameters.
            if let Goal::Unknown(doubt) = goal {
                let gap = self.gap_from(std::slice::from_ref(doubt));
                for value in &values {
                    match value {
                        Arg::Type(ty) => {
                            let ty = self.keyed(ty);
                            self.withhold(ty, &gap);
                        }
                        Arg::Const(Const::Var(number)) => self.withhold_one(*number, &gap),
                        Arg::Const(_) => {}
                    }
                }
            }
        }
        let gap = TypeGap::declared(scheme);
        for goal in std::mem::take(&mut found.asks) {
            if !self.impls.says_nothing(&goal) {
                let goal = self.fresh_goal(&goal, &gap);
                self.add_goal(goal);
            }
        }
        (found, values)
    }

    // ---- Equal types ----

    /// Two types that rustc makes equal (R2).
    pub(super) fn equal(&mut self, a: TyAt, b: TyAt) {
        self.rule = Rule::Equal;
        self.same_or_fault(a, b);
    }

    fn same_or_fault(&mut self, a: TyAt, b: TyAt) {
        match self.unify(a, b) {
            Same::Yes => {}
            Same::Maybe => self.withhold_both(a, b),
            Same::No => self.fault(a, b),
        }
    }

    fn withhold_both(&mut self, a: TyAt, b: TyAt) {
        let gap = doubt_if_same();
        self.withhold(a, &gap);
        self.withhold(b, &gap);
    }

    /// The code compiles, so ploke did something wrong before (R13).
    fn fault(&mut self, a: TyAt, b: TyAt) {
        if self.unknowns.fault.is_none() {
            let (a, b) = (self.tree(a), self.tree(b));
            let text = format!("{} and {}", self.impls.text(&a), self.impls.text(&b));
            self.unknowns.fault = Some(text);
        }
    }

    /// What `types` are if `ty` is an `around`. Nothing is learned from it. `None` if it cannot be that. If nobody can tell,
    /// rustc can have chosen by it, so what is open in `ty` is withheld.
    pub(super) fn tried(&mut self, ty: TyAt, around: TyAt, types: &[TyAt]) -> Option<Vec<TyAt>> {
        assert!(
            self.unknowns.before.is_none(),
            "one thing is tried at a time"
        );
        self.unknowns.before = Some(Vec::new());
        let same = self.unify(ty, around);
        let types = types.iter().map(|ty| self.deep(*ty)).collect();
        self.go_back();
        if same == Same::Maybe {
            self.withhold(ty, &doubt_if_same());
        }
        (same == Same::Yes).then_some(types)
    }

    /// `found`, but with the unknowns of `ty` where it has only other ones for them (`only_keep_structural_changes`,
    /// `rustc_hir_typeck/src/fn_ctxt/checks.rs`). A withheld one stays, since rustc can have a type there.
    pub(super) fn changed(&mut self, ty: TyAt, found: TyAt) -> TyAt {
        let ty = self.head(ty);
        if ty == found || self.is_withheld(found) {
            return found;
        }
        if let (Some(own), Some(other)) = (self.open_kind(ty), self.open_kind(found)) {
            return match own == other {
                true => ty,
                false => found,
            };
        }
        let (own, other) = (
            self.table.parts(ty).clone(),
            self.table.parts(found).clone(),
        );
        if self.table.kind(ty) != self.table.kind(found) || own.len() != other.len() {
            return found;
        }
        let parts = own.iter().zip(other.iter()).map(|pair| match pair {
            (Part::Type(own), Part::Type(other)) => Part::Type(self.changed(*own, *other)),
            (_, other) => *other,
        });
        let parts: Vec<_> = parts.collect();
        self.table.make(self.table.kind(found), &parts)
    }

    fn go_back(&mut self) {
        let before = self.unknowns.before.take().unwrap_or_default();
        for (number, own) in before.into_iter().rev() {
            self.unknowns.all[number as usize] = own;
        }
    }

    /// The same without a trace if they are not.
    fn try_unify(&mut self, a: TyAt, b: TyAt) -> Same {
        assert!(
            self.unknowns.before.is_none(),
            "one thing is tried at a time"
        );
        self.unknowns.before = Some(Vec::new());
        let same = self.unify(a, b);
        match same {
            Same::Yes => self.unknowns.before = None,
            Same::Maybe | Same::No => self.go_back(),
        }
        same
    }

    fn unify(&mut self, a: TyAt, b: TyAt) -> Same {
        let (a, b) = (self.head(a), self.head(b));
        if a == b {
            return Same::Yes;
        }
        let is_alias = |key| matches!(key, TypeKey::Own(OrdinaryTypeDefId::TypeAlias(_)));
        match (self.table.kind(a), self.table.kind(b)) {
            (Kind::Unknown(own), Kind::Unknown(other)) => self.link(own, other),
            (Kind::Unknown(number), _) => self.fill(number, b),
            (_, Kind::Unknown(number)) => self.fill(number, a),
            (own, other) if own == other => self.unify_parts(a, b),
            (Kind::Item(own), Kind::Item(other)) if is_alias(own) || is_alias(other) => Same::Maybe,
            (Kind::Other(own), other) | (other, Kind::Other(own)) => {
                let is_vague =
                    |ty: &Ty| matches!(ty, Ty::Outside { .. } | Ty::Assoc(_) | Ty::Open(_));
                let own = self.table.rest(own);
                let is_maybe = is_vague(own)
                    || match other {
                        Kind::Other(other) => match (own, self.table.rest(other)) {
                            (Ty::Param(_), Ty::Param(_)) => false,
                            (own, other) => {
                                is_vague(other)
                                    || std::mem::discriminant(own) == std::mem::discriminant(other)
                            }
                        },
                        _ => false,
                    };
                match is_maybe {
                    true => Same::Maybe,
                    false => Same::No,
                }
            }
            _ => Same::No,
        }
    }

    fn unify_parts(&mut self, a: TyAt, b: TyAt) -> Same {
        let (own, other) = (self.table.parts(a).clone(), self.table.parts(b).clone());
        // `T::Item` of two types can be the same type.
        let is_vague = match self.table.kind(a) {
            Kind::Other(rest) => {
                matches!(self.table.rest(rest), Ty::Outside { .. } | Ty::Assoc(_))
            }
            _ => false,
        };
        let mut same = match (own.len() == other.len(), self.table.kind(a)) {
            (true, _) => Same::Yes,
            (false, Kind::Tuple) => return Same::No,
            (false, _) => Same::Maybe,
        };
        for pair in own.iter().zip(other.iter()) {
            same = same.max(match pair {
                (Part::Type(a), Part::Type(b)) => self.unify(*a, *b),
                (Part::Const(a), Part::Const(b)) => self.unify_consts(*a, *b),
                _ => Same::Maybe,
            });
            if same == Same::No {
                break;
            }
        }
        match (same, is_vague) {
            (Same::No, true) => Same::Maybe,
            _ => same,
        }
    }

    fn unify_consts(&mut self, a: ConstAt, b: ConstAt) -> Same {
        let (a, b) = (self.head_const(a), self.head_const(b));
        if a == b {
            return Same::Yes;
        }
        match (self.table.length(a).clone(), self.table.length(b).clone()) {
            (Const::Var(own), Const::Var(_)) => {
                let is_withheld = self.unknowns.all[own as usize].state == State::Withheld;
                match (is_withheld, self.table.length(b)) {
                    (true, Const::Var(other)) => self.set(*other, Part::Const(a)),
                    _ => self.set(own, Part::Const(b)),
                }
                Same::Yes
            }
            (Const::Var(number), _) => {
                self.set(number, Part::Const(b));
                Same::Yes
            }
            (_, Const::Var(number)) => {
                self.set(number, Part::Const(a));
                Same::Yes
            }
            // Of an expression nobody knows the value, and these are equal for rustc.
            (own, other) => match (own.value(), other.value()) {
                (Some(own), Some(other)) if own != other => Same::No,
                _ => Same::Yes,
            },
        }
    }

    fn link(&mut self, a: u32, b: u32) -> Same {
        let (own, other) = (
            self.unknowns.all[a as usize].clone(),
            self.unknowns.all[b as usize].clone(),
        );
        let kind = match (own.kind, other.kind) {
            (VarKind::Any, kind) | (kind, VarKind::Any) => kind,
            (own, other) if own == other => own,
            _ => return Same::No,
        };
        // The cause of one that is withheld stays.
        let (left, gone) = match own.state {
            State::Withheld => (a, b),
            _ => (b, a),
        };
        if self.unknowns.all[left as usize].kind != kind {
            self.change(left, |own| own.kind = kind);
        }
        let left = self.table.unknown(left);
        self.set(gone, Part::Type(left));
        Same::Yes
    }

    fn fill(&mut self, number: u32, ty: TyAt) -> Same {
        if self.unknowns_in(ty).contains(&number) {
            return Same::No;
        }
        let is_float = match self.unknowns.all[number as usize].kind {
            VarKind::Int => Some(false),
            VarKind::Float => Some(true),
            VarKind::Any | VarKind::Const => None,
        };
        if let Some(is_float) = is_float {
            let fits = match self.table.kind(ty) {
                Kind::Builtin(_) => match is_float {
                    true => self.is_float(ty),
                    false => self.is_int(ty),
                },
                Kind::Other(rest) => match self.table.rest(rest) {
                    Ty::Outside { .. } | Ty::Assoc(_) => return Same::Maybe,
                    _ => false,
                },
                _ => false,
            };
            if !fits {
                return Same::No;
            }
        }
        // What can say the one that is withheld can say each part of it (R1).
        if self.unknowns.all[number as usize].state == State::Withheld {
            let gap = self.unknowns.all[number as usize].gap.clone();
            self.withhold(ty, &gap);
        }
        self.set(number, Part::Type(ty));
        Same::Yes
    }

    // ---- Conversions (R3) ----

    /// A value of type `from` stands where one of type `to` is needed.
    pub(super) fn coerce(&mut self, from: TyAt, to: TyAt) -> Found<()> {
        if self.kind(from) == Kind::Never
            && let Kind::Unknown(number) = self.kind(to)
        {
            self.unknowns.never.push(number);
        }
        if self.convert(from, to)? == Same::No {
            self.not_converted(from, to);
        }
        Ok(())
    }

    /// No conversion makes a `to` of a `from`, and the code compiles (R13).
    fn not_converted(&mut self, from: TyAt, to: TyAt) {
        let is_read = match (self.kind(from), self.kind(to)) {
            // `Rc<Lamp>` to `Rc<dyn Shape>`, if nobody has read what `std` says of an `Rc`.
            (Kind::Item(own), Kind::Item(other)) if own == other => {
                let from = self.tree(from);
                self.impls.knows_conversions(&from)
            }
            _ => true,
        };
        match is_read {
            true => self.fault(from, to),
            false => self.withhold_both(from, to),
        }
    }

    /// Whether what the type is itself allows a conversion to another one.
    pub(super) fn is_convertible(&mut self, ty: TyAt) -> bool {
        match self.kind(ty) {
            Kind::Reference(_) | Kind::Pointer(_) | Kind::Never | Kind::Unknown(_) => true,
            Kind::Code(_) => true,
            Kind::Item(_) | Kind::Other(_) => {
                let ty = self.tree(ty);
                self.impls.can_be_converted(&ty)
            }
            Kind::Builtin(_) | Kind::Tuple | Kind::Array | Kind::Slice => false,
        }
    }

    /// `No` leaves both as they are.
    fn convert(&mut self, from: TyAt, to: TyAt) -> Found<Same> {
        let (from, to) = (self.known(from)?, self.known(to)?);
        if from == to || from == self.basic.never {
            return Ok(Same::Yes);
        }
        match (self.state(from), self.state(to)) {
            (Some(State::Withheld), _) => return Ok(self.unclear(from, to)),
            (None, Some(State::Withheld)) if self.is_convertible(from) => {
                return Ok(self.unclear(to, from));
            }
            _ => {}
        }
        match (self.table.kind(from), self.table.kind(to)) {
            // `&mut` to `&` and `*mut` to `*const`, and never the other way (`coerce_mutbls`).
            (
                Kind::Reference(false) | Kind::Pointer(false),
                Kind::Reference(true) | Kind::Pointer(true),
            ) => Ok(Same::No),
            (Kind::Reference(_), Kind::Reference(_)) => self.convert_inner(from, to, true),
            (Kind::Reference(_) | Kind::Pointer(_), Kind::Pointer(_)) => {
                self.convert_inner(from, to, false)
            }
            (Kind::Item(own), Kind::Item(other)) if own == other && self.is_convertible(from) => {
                match self.convert_item(from, to)? {
                    Some(same) => Ok(same),
                    None => Ok(self.converted_as(from, to)),
                }
            }
            (Kind::Code(_), Kind::Other(rest))
                if matches!(self.table.rest(rest), Ty::Function { .. }) =>
            {
                Ok(self.as_pointer(from, to))
            }
            _ => Ok(self.converted_as(from, to)),
        }
    }

    /// The code compiles, so a closure takes nothing from around it (`coerce_closure_to_fn`, `coerce_from_fn_item`).
    fn as_pointer(&mut self, from: TyAt, to: TyAt) -> Same {
        let own = self.signature(from);
        let mut wanted: Vec<_> = self.table.types(to).collect();
        let output = wanted.pop().expect("a function gives something");
        if own.0.len() != wanted.len() {
            return Same::No;
        }
        let pairs = own.0.into_iter().zip(wanted).chain([(own.1, output)]);
        let mut same = Same::Yes;
        for (own, wanted) in pairs {
            same = same.max(self.converted_as(own, wanted));
        }
        same
    }

    /// What a closure or function takes and returns.
    pub(super) fn signature(&self, ty: TyAt) -> (Vec<TyAt>, TyAt) {
        let Kind::Code(id) = self.table.kind(ty) else {
            unreachable!("it is one of the two");
        };
        let mut types = self.table.parts(ty)[id.first_type()..]
            .iter()
            .map(|part| match part {
                Part::Type(ty) => *ty,
                Part::Const(_) => unreachable!("only an argument is a value"),
            });
        let output = types.next().expect("it gives something");
        (types.collect(), output)
    }

    /// `Box<Lamp>` to `Box<dyn Shape>`, and `Pin<Box<Lamp>>` to `Pin<Box<dyn Shape>>`: an impl of `CoerceUnsized` asks this of
    /// the first argument, and the others are the same. `None` if it is not such a conversion.
    fn convert_item(&mut self, from: TyAt, to: TyAt) -> Found<Option<Same>> {
        let types = |ty| self.table.types(ty).collect::<Vec<_>>();
        let (own, wanted) = (types(from), types(to));
        let ([own, more @ ..], [wanted, others @ ..]) = (&own[..], &wanted[..]) else {
            return Ok(None);
        };
        if self.head(*own) == self.head(*wanted) {
            return Ok(None);
        }
        let tree = self.tree(from);
        let same = match self.impls.is_around_pointer(&tree) {
            true => self.convert_pointer(*own, *wanted)?,
            false => self.unsize(*own, *wanted)?,
        };
        let Some(mut same) = same else {
            return Ok(None);
        };
        for (own, wanted) in more.iter().zip(others) {
            same = same.max(self.converted_as(*own, *wanted));
        }
        Ok(Some(same))
    }

    /// The same for the pointer in a `Pin`.
    fn convert_pointer(&mut self, own: TyAt, wanted: TyAt) -> Found<Option<Same>> {
        let (own, wanted) = (self.known(own)?, self.known(wanted)?);
        if self.is_withheld(own) {
            return Ok(Some(self.unclear(own, wanted)));
        }
        if self.is_withheld(wanted) && self.is_convertible(own) {
            return Ok(Some(self.unclear(wanted, own)));
        }
        match (self.table.kind(own), self.table.kind(wanted)) {
            (
                Kind::Reference(false) | Kind::Pointer(false),
                Kind::Reference(true) | Kind::Pointer(true),
            ) => Ok(Some(Same::No)),
            (Kind::Reference(_) | Kind::Pointer(_), Kind::Reference(_) | Kind::Pointer(_)) => {
                self.unsize(self.inner(own), self.inner(wanted))
            }
            (Kind::Item(a), Kind::Item(b)) if a == b && self.is_convertible(own) => {
                self.convert_item(own, wanted)
            }
            _ => Ok(None),
        }
    }

    /// What `withheld` is decides what happens, and `other` can have learned from it.
    fn unclear(&mut self, withheld: TyAt, other: TyAt) -> Same {
        let gap = self.gap_of(withheld);
        self.withhold(other, &gap);
        Same::Maybe
    }

    /// Nothing is converted, if both can be the same.
    fn converted_as(&mut self, from: TyAt, to: TyAt) -> Same {
        self.rule = Rule::Converted;
        let same = self.try_unify(from, to);
        if same == Same::Maybe {
            self.withhold_both(from, to);
        }
        same
    }

    /// The types behind two pointers. `has_steps`: `&String` becomes `&str` by its `Deref`.
    fn convert_inner(&mut self, from: TyAt, to: TyAt, has_steps: bool) -> Found<Same> {
        let (own, wanted) = (self.inner(from), self.inner(to));
        let (own, wanted) = (self.known(own)?, self.known(wanted)?);
        if let Some(same) = self.unsize(own, wanted)? {
            return Ok(same);
        }
        let same = self.converted_as(own, wanted);
        if same != Same::No || !has_steps {
            return Ok(same);
        }
        let tree = self.tree(own);
        let (steps, is_whole) = match self.impls.steps(&self.site, &tree)? {
            Answer::All(steps) => (steps, true),
            Answer::AtLeast(some) => (some.found, false),
        };
        for step in steps.iter().skip(1) {
            let step = self.take(step, &TypeGap::Written);
            let same = match self.unsize(step, wanted)? {
                Some(same) => same,
                None => self.converted_as(step, wanted),
            };
            if same != Same::No {
                return Ok(same);
            }
        }
        if is_whole {
            return Ok(Same::No);
        }
        self.withhold_both(own, wanted);
        Ok(Same::Maybe)
    }

    /// `[T; 3]` to `[T]` and `Lamp` to `dyn Shape`, behind a pointer. `None` if it is not such a conversion.
    fn unsize(&mut self, own: TyAt, wanted: TyAt) -> Found<Option<Same>> {
        let (own, wanted) = (self.known(own)?, self.known(wanted)?);
        if own == wanted {
            return Ok(Some(Same::Yes));
        }
        if self.is_withheld(own) {
            return Ok(Some(self.unclear(own, wanted)));
        }
        if self.is_withheld(wanted) {
            return Ok(Some(self.unclear(wanted, own)));
        }
        if let (Kind::Array, Kind::Slice) = (self.table.kind(own), self.table.kind(wanted)) {
            let (own, wanted) = (self.inner(own), self.inner(wanted));
            return Ok(Some(self.converted_as(own, wanted)));
        }
        if self.is_object(wanted) {
            if self.is_object(own) {
                return Ok(None);
            }
            // `async { 1 }` as a `dyn Future<Output = u8>` (`coerce_unsized`)
            if !self.unknowns_in(own).is_empty() || !self.unknowns_in(wanted).is_empty() {
                let (own, wanted) = (self.tree(own), self.tree(wanted));
                let goals = self.impls.goals_as_object(&wanted, &own);
                goals.into_iter().for_each(|goal| self.add_goal(goal));
            }
            return Ok(Some(Same::Yes));
        }
        match (self.table.kind(own), self.table.kind(wanted)) {
            (Kind::Item(a), Kind::Item(b)) if a == b => self.unsize_struct(own, wanted),
            _ => Ok(None),
        }
    }

    /// `RefCell<Lamp>` to `RefCell<dyn Shape>`: the last field is converted, and the arguments that are not in it are the same
    /// (`consider_builtin_struct_unsize`, `rustc_next_trait_solver/src/solve/trait_goals.rs`).
    fn unsize_struct(&mut self, own: TyAt, wanted: TyAt) -> Found<Option<Same>> {
        let trees = (self.tree(own), self.tree(wanted));
        let (Some(last), Some(other)) = (
            self.impls.last_field(&trees.0)?,
            self.impls.last_field(&trees.1)?,
        ) else {
            return Ok(None);
        };
        // `Some(x)`: what is in an `Option` always has a size.
        let takes = self.impls.takes_unsized(&trees.0)?;
        if !takes
            .iter()
            .zip(&last.has)
            .any(|(takes, has)| *takes && *has)
        {
            return Ok(None);
        }
        let gap = TypeGap::Written;
        let (last_own, last_wanted) = (self.take(&last.ty, &gap), self.take(&other.ty, &gap));
        if last_own == last_wanted {
            return Ok(None);
        }
        // It leads to itself, as in [`Self::has_size`].
        if self.inside.contains(&(own, wanted)) {
            return Ok(None);
        }
        if self.inside.len() == MAX_INSIDE {
            self.withhold_both(own, wanted);
            return Ok(Some(Same::Maybe));
        }
        self.inside.push((own, wanted));
        let found = self.unsize(last_own, last_wanted);
        self.inside.pop();
        let Some(mut same) = found? else {
            return Ok(None);
        };
        let parts = (
            self.table.parts(own).clone(),
            self.table.parts(wanted).clone(),
        );
        for (pair, is_in_field) in parts.0.iter().zip(parts.1.iter()).zip(last.has) {
            same = same.max(match pair {
                (Part::Type(own), Part::Type(wanted)) if !is_in_field => {
                    self.converted_as(*own, *wanted)
                }
                _ => Same::Yes,
            });
        }
        Ok(Some(same))
    }

    /// Whether a value can have this type, as far as it says so: not `str`, `[u8]`, `dyn Shape` or a struct that ends in one
    /// (`Expectation::rvalue_hint`, `rustc_hir_typeck/src/expectation.rs`). `None` if ploke does not know the end.
    pub(super) fn has_size(&mut self, ty: TyAt) -> Found<Option<bool>> {
        let mut ty = self.head(ty);
        let mut seen = Vec::new();
        // In the list of `std` in ploke, what a `Vec` holds stands for a field of it. Such a type can lead to itself, and what is
        // behind a pointer does not count.
        while !seen.contains(&ty) && seen.len() < MAX_INSIDE {
            seen.push(ty);
            let next = match self.kind(ty) {
                Kind::Slice | Kind::Builtin("str") => return Ok(Some(false)),
                Kind::Unknown(_) if self.is_withheld(ty) => return Ok(None),
                Kind::Other(rest) => {
                    return Ok(match self.table.rest(rest) {
                        Ty::Outside { .. } | Ty::Open(_) => None,
                        rest => Some(!matches!(rest, Ty::Object(_))),
                    });
                }
                Kind::Tuple => self.table.types(ty).last(),
                Kind::Item(_) => {
                    let tree = self.tree(ty);
                    let last = self.impls.last_field(&tree)?;
                    last.map(|last| self.take(&last.ty, &TypeGap::Written))
                }
                _ => None,
            };
            match next {
                Some(next) => ty = self.head(next),
                None => return Ok(Some(true)),
            }
        }
        Ok((seen.len() < MAX_INSIDE).then_some(true))
    }

    fn is_object(&self, ty: TyAt) -> bool {
        match self.kind(ty) {
            Kind::Other(rest) => matches!(self.table.rest(rest), Ty::Object(_)),
            _ => false,
        }
    }

    /// The place of several values, of the type `given` if the code around says one.
    pub(super) fn place_of(&mut self, given: Option<TyAt>) -> Joined {
        let place = given.unwrap_or_else(|| self.open());
        Joined {
            place,
            is_given: !self.is_open(place),
            found: None,
            count: 0,
            values: Vec::new(),
        }
    }

    /// One more of them. The first one says what the place is if nothing did before. If a later one cannot become what
    /// there is, all the earlier ones become what it is (`FnCtxt::try_find_coercion_lub`).
    pub(super) fn join(&mut self, all: &mut Joined, ty: TyAt) -> Found<()> {
        all.count += 1;
        let found = match all.found {
            Some(found) if !all.is_given => found,
            _ => {
                all.found = Some(all.place);
                return self.coerce(ty, all.place);
            }
        };
        all.found = Some(match self.convert(ty, found)? {
            Same::Yes => found,
            Same::Maybe => self.either(ty, found),
            Same::No => match self.convert(found, ty)? {
                Same::Yes => {
                    for own in &all.values {
                        self.turned.insert(*own, Turned::To(ty));
                    }
                    ty
                }
                Same::Maybe => self.either(ty, found),
                Same::No => match self.pointer_for(ty, found)? {
                    Some(pointer) => {
                        if let Some(turned) = self.turned_into(pointer) {
                            for own in &all.values {
                                self.turned.insert(*own, turned.clone());
                            }
                        }
                        pointer
                    }
                    None => {
                        self.not_converted(ty, found);
                        self.hole(TypeGap::Join)
                    }
                },
            },
        });
        Ok(())
    }

    /// Two different functions or closures become a pointer (`try_find_coercion_lub`). `None` if one is neither.
    fn pointer_for(&mut self, ty: TyAt, found: TyAt) -> Found<Option<TyAt>> {
        let (Kind::Code(_), Kind::Code(_)) = (self.kind(ty), self.kind(found)) else {
            return Ok(None);
        };
        let Ty::Code(own) = self.tree(found) else {
            unreachable!("it has this kind");
        };
        let Some(pointer) = own.pointer() else {
            return Ok(Some(self.hole(TypeGap::Join)));
        };
        let pointer = self.keyed(&pointer);
        Ok(match self.convert(ty, pointer)? {
            Same::Yes => Some(pointer),
            Same::Maybe => Some(self.either(ty, pointer)),
            Same::No => None,
        })
    }

    /// The same for the value of `id`.
    pub(super) fn join_value(&mut self, all: &mut Joined, id: ExprId, ty: TyAt) -> Found<()> {
        let before = all.target();
        if let Some(to) = before {
            self.note_target(id, to)?;
        }
        self.join(all, ty)?;
        all.values.push(id);
        if let (false, Some(_), Some(found)) = (all.is_given, before, all.found) {
            if self.is_withheld(found) {
                // Any of them can be converted to what nobody knows.
                let gap = self.gap_of(found);
                for own in &all.values {
                    self.turned.insert(*own, Turned::Unclear(gap.clone()));
                }
            } else if before != Some(found) && found == ty {
                // The others became what this one is.
                self.turned.remove(&id);
            } else if before != Some(found)
                && let Some(turned) = self.turned_into(found)
            {
                // All of them became a pointer.
                self.turned.insert(id, turned);
            }
        }
        Ok(())
    }

    /// Of two types, one is not clear.
    fn either(&mut self, a: TyAt, b: TyAt) -> TyAt {
        match (self.is_withheld(a), self.is_withheld(b)) {
            (true, _) => self.hole_like(a),
            (_, true) => self.hole_like(b),
            _ => self.hole(TypeGap::Join),
        }
    }

    pub(super) fn joined(&self, all: Joined) -> TyAt {
        all.found.unwrap_or(all.place)
    }

    /// The type of a value that never comes: later code or the edition says it (R7).
    pub(super) fn never_comes(&mut self) -> TyAt {
        let ty = self.open();
        if let Kind::Unknown(number) = self.table.kind(ty) {
            self.unknowns.never.push(number);
        }
        ty
    }

    /// Whether `ty` can have no known size where it is in `around`: behind a pointer, or where the parameter says `?Sized`.
    /// `None` if it is not in it.
    pub(super) fn can_be_unsized(&mut self, ty: TyAt, around: TyAt) -> Found<Option<bool>> {
        let around = self.head(around);
        let parts = self.table.parts(around).clone();
        let kind = self.kind(around);
        let takes = match kind {
            Kind::Item(_) => {
                let tree = self.tree(around);
                self.impls.takes_unsized(&tree)?
            }
            _ => Vec::new(),
        };
        let mut found = None;
        for (at, part) in parts.iter().enumerate() {
            let Part::Type(part) = part else {
                continue;
            };
            let own = match self.head(*part) == self.head(ty) {
                true => Some(match kind {
                    Kind::Item(_) => takes.get(at).copied().unwrap_or(true),
                    Kind::Tuple | Kind::Array | Kind::Slice => false,
                    _ => true,
                }),
                false => self.can_be_unsized(ty, *part)?,
            };
            // One place that needs a size is enough.
            found = match (found, own) {
                (Some(false), _) | (_, Some(false)) => return Ok(Some(false)),
                (None, own) => own,
                (found, _) => found,
            };
        }
        Ok(found)
    }

    // ---- Goals ----

    pub(super) fn add_goal(&mut self, goal: Goal) {
        self.unknowns.waiting.push(Waiting {
            site: self.site.clone(),
            goal,
            about: Vec::new(),
            asked: 0,
            is_sure: true,
        });
        self.unknowns.has_news = true;
    }

    /// Asks once for a goal that may not hold, and takes what follows if it does. Says whether it does.
    pub(super) fn learn(&mut self, goal: Goal) -> Found<bool> {
        let asked = self.ask(Waiting {
            site: self.site.clone(),
            goal,
            about: Vec::new(),
            asked: 0,
            is_sure: false,
        })?;
        Ok(matches!(asked, Asks::Holds))
    }

    /// What `f()` asks and gives if a trait says it: `f` is a type parameter, a `dyn Fn()`, or a `Box` with one. Each of the
    /// three traits asks for `FnOnce`, so the first step that has this one counts (`try_overloaded_call_step`).
    pub(super) fn called_by_trait(
        &mut self,
        (of, ty, refs): (ExprId, TyAt, usize),
        count: usize,
    ) -> Found<Callee> {
        let callee = of;
        let of = self.tree(ty);
        let (steps, end) = match self.impls.steps(&self.site, &of)? {
            Answer::All(steps) => (steps, TypeGap::Value),
            Answer::AtLeast(some) => {
                let gap = self.gap_from(some.gaps());
                (some.found, gap)
            }
        };
        for (at, step) in steps.into_iter().enumerate() {
            let inputs: Vec<_> = (0..count).map(|_| self.open()).collect();
            let input = self.table.tuple(inputs.clone());
            let own = self.take(&step, &TypeGap::Later);
            let args = vec![Arg::Type(self.tree(input))];
            let goal = self.impls.goal_of_std(step, "ops::FnOnce", args);
            let (goal, question) = self.numbered_goal(&goal);
            match self.impls.ask(&self.site, &goal, &question.vars)?.holds {
                Holds::No => continue,
                Holds::Maybe {
                    doubts,
                    is_early: false,
                } => {
                    let gap = self.gap_from(&doubts);
                    self.turned.insert(callee, Turned::Steps(gap.clone()));
                    return Ok(Callee::unknown(self.hole(gap)));
                }
                Holds::Yes | Holds::Maybe { .. } => {}
            }
            if at > 0 {
                let by = vec![Adjust::Deref; refs + at];
                self.turned.insert(callee, Turned::By(by));
            }
            let output = self.given_by(own, ("ops::FnOnce", Some(input)), "Output");
            self.settle()?;
            return Ok(Callee {
                inputs: Some(inputs),
                ..Callee::unknown(output)
            });
        }
        self.turned.insert(callee, Turned::Steps(end.clone()));
        Ok(Callee::unknown(self.hole(end)))
    }

    /// The head of `ty`. If it is open, first the goals are asked, as rustc does where it needs a type.
    pub(super) fn known(&mut self, ty: TyAt) -> Found<TyAt> {
        if self.is_open(ty) {
            self.settle()?;
        }
        Ok(self.head(ty))
    }

    /// The same for a type of which the parts count too.
    pub(super) fn known_deep(&mut self, ty: TyAt) -> Found<TyAt> {
        if !self.unknowns_in(ty).is_empty() {
            self.settle()?;
        }
        Ok(self.deep(ty))
    }

    /// What a closure has to be to stand at `place`, and why something of that is not known.
    pub(super) fn asked_at(&mut self, place: TyAt) -> Found<(CallAsked, Option<TypeGap>)> {
        self.settle()?;
        let place = self.head(place);
        let mut goals = Vec::new();
        if let Kind::Unknown(number) = self.table.kind(place) {
            let waiting = &self.unknowns.waiting;
            let all: Vec<_> = waiting.iter().map(|own| own.goal.clone()).collect();
            for goal in all {
                let goal = self.with_known(&goal);
                let subject = match &goal {
                    Goal::Has(ty, _) => ty,
                    Goal::Equal(of, _) => &of.subject,
                    Goal::Unknown(_) => continue,
                };
                if number_of(subject) == Some(number) {
                    goals.push(goal);
                }
            }
        }
        let tree = self.tree(place);
        let asked = self.impls.call_asked(&self.site, &tree, goals)?;
        let gap = match asked.unread.is_empty() {
            _ if self.is_withheld(place) => Some(self.gap_of(place)),
            true => None,
            false => Some(self.gap_from(&asked.unread)),
        };
        Ok((asked, gap))
    }

    /// Asks the goals until nothing more follows.
    pub(super) fn settle(&mut self) -> Found<()> {
        while std::mem::take(&mut self.unknowns.has_news) {
            for goal in std::mem::take(&mut self.unknowns.waiting) {
                if let Asks::Again(goal) = self.ask(goal)? {
                    self.unknowns.waiting.push(goal);
                }
            }
        }
        Ok(())
    }

    fn ask(&mut self, waiting: Waiting<'a>) -> Found<Asks<'a>> {
        let Waiting {
            site,
            goal,
            about,
            asked,
            is_sure,
        } = waiting;
        if asked > 0
            && about
                .iter()
                .all(|(number, before)| self.unknowns.known_of(*number) == *before)
        {
            return Ok(Asks::Again(Waiting {
                site,
                goal,
                about,
                asked,
                is_sure,
            }));
        }
        let goal = self.with_known(&goal);
        let (own, mut question) = self.numbered_goal(&goal);
        let is_value = |of: &Goal| match of {
            Goal::Equal(_, ty) => number_of(ty).is_some(),
            _ => false,
        };
        if question.vars.is_empty() && !is_value(&goal) {
            return Ok(Asks::Nothing);
        }
        // Then only this one can be learned, and `Solver` takes it as equal to anything.
        let value = match (&own, &goal) {
            (Goal::Equal(of, ty), Goal::Equal(_, value)) if number_of(ty).is_some() => {
                let var = question.vars.len() as u32;
                question.vars.push(VarKind::Any);
                question.numbers.push(number_of(value));
                Some(Goal::Equal(of.clone(), Ty::Var(var)))
            }
            _ => None,
        };
        let reply = self
            .impls
            .ask(&site, &value.unwrap_or(own), &question.vars)?;
        if !is_sure && !matches!(reply.holds, Holds::Yes) {
            return Ok(Asks::Nothing);
        }
        let count = question.numbers.len();
        for (at, value) in reply.values.into_iter().enumerate().take(count) {
            let (Some(value), Some(number)) = (value, question.numbers[at]) else {
                continue;
            };
            self.rule = Rule::Goal;
            match self.answered(&value, &mut question) {
                Arg::Type(ty) => {
                    let (own, ty) = (self.table.unknown(number), self.keyed(&ty));
                    self.same_or_fault(own, ty);
                }
                Arg::Const(value) => {
                    let own = self.table.add_const(&Const::Var(number));
                    let value = self.table.add_const(&value);
                    let _ = self.unify_consts(own, value);
                }
            }
        }
        let about = self.unknowns_of(&goal).into_iter();
        let about = about.map(|number| (number, self.unknowns.known_of(number)));
        let about: Vec<_> = about.collect();
        match reply.holds {
            Holds::Yes => return Ok(Asks::Holds),
            Holds::No => {
                if self.unknowns.fault.is_none() {
                    self.unknowns.fault = Some(self.impls.text_of_goal(&goal));
                }
                return Ok(Asks::Nothing);
            }
            // What an `async` block keeps says nothing of the unknowns.
            Holds::Maybe { doubts, .. } if doubts.iter().all(|own| *own == Doubt::Kept) => {
                return Ok(Asks::Nothing);
            }
            Holds::Maybe { doubts, is_early } => {
                if !is_early || asked >= MAX_ASKED {
                    let gap = self.gap_from(&doubts);
                    about
                        .iter()
                        .for_each(|(number, _)| self.withhold_one(*number, &gap));
                }
            }
        }
        if asked >= MAX_ASKED {
            return Ok(Asks::Nothing);
        }
        Ok(Asks::Again(Waiting {
            site,
            goal,
            about,
            asked: asked + 1,
            is_sure,
        }))
    }

    /// The goal as a question, and its unknowns.
    fn numbered_goal(&self, goal: &Goal) -> (Goal, Question) {
        let question = RefCell::new(Question::default());
        let all = &self.unknowns.all;
        let own = goal.put_in(&|hole| {
            let (number, is_const) = match hole {
                Hole::Type(ty) => (number_of(ty)?, false),
                Hole::Const(Const::Var(number)) => (*number, true),
                Hole::Const(_) => return None,
            };
            let own = &all[number as usize];
            // What is withheld gets no number, so that nothing is chosen because of it.
            if own.state != State::Open {
                return is_const.then(|| Arg::Const(Const::Written("_".to_string())));
            }
            let at = question.borrow_mut().number(number, own.kind);
            Some(match is_const {
                true => Arg::Const(Const::Var(at)),
                false => Arg::Type(Ty::Var(at)),
            })
        });
        (own, question.into_inner())
    }

    /// Whether a goal that waits says that the unknown is no `ty`. Nothing is learned from it.
    fn is_refused(&mut self, number: u32, ty: TyAt) -> Found<bool> {
        assert!(
            self.unknowns.before.is_none(),
            "one thing is tried at a time"
        );
        let waiting = std::mem::take(&mut self.unknowns.waiting);
        let has_news = self.unknowns.has_news;
        self.unknowns.before = Some(Vec::new());
        let mut asked = Vec::new();
        for own in &waiting {
            let goal = self.with_known(&own.goal);
            if self.unknowns_of(&goal).contains(&number) {
                asked.push((own.site.clone(), own.goal.clone()));
            }
        }
        self.set(number, Part::Type(ty));
        let mut found = Ok(false);
        for (site, goal) in asked {
            let goal = self.with_known(&goal);
            let (own, question) = self.numbered_goal(&goal);
            found = self
                .impls
                .ask(&site, &own, &question.vars)
                .map(|reply| matches!(reply.holds, Holds::No));
            if !matches!(found, Ok(false)) {
                break;
            }
        }
        self.go_back();
        (self.unknowns.waiting, self.unknowns.has_news) = (waiting, has_news);
        found
    }

    fn unknowns_of(&self, goal: &Goal) -> Vec<u32> {
        let found = RefCell::new(Vec::new());
        goal.put_in(&|hole| {
            let number = match hole {
                Hole::Type(ty) => number_of(ty),
                Hole::Const(Const::Var(number)) => Some(*number),
                Hole::Const(_) => None,
            };
            let mut found = found.borrow_mut();
            if let Some(number) = number
                && !found.contains(&number)
            {
                found.push(number);
            }
            None
        });
        found.into_inner()
    }

    /// The goal with everything put in that is known by now.
    fn with_known(&mut self, goal: &Goal) -> Goal {
        let own = RefCell::new(self);
        goal.put_in(&|hole| {
            let mut own = own.borrow_mut();
            match hole {
                Hole::Type(ty) => {
                    let ty = own.table.unknown(number_of(ty)?);
                    Some(Arg::Type(own.whole_tree(ty)))
                }
                Hole::Const(value @ Const::Var(_)) => {
                    let at = own.table.add_const(value);
                    let at = own.head_const(at);
                    Some(Arg::Const(own.table.length(at).clone()))
                }
                Hole::Const(_) => None,
            }
        })
    }

    /// `value` with the numbers of the body. What the answer has besides is a new unknown.
    fn answered(&mut self, value: &Arg, question: &mut Question) -> Arg {
        let own = RefCell::new((self, question));
        let put = |hole: Hole<'_>| {
            let (typing, question) = &mut *own.borrow_mut();
            match hole {
                Hole::Type(Ty::Var(var)) => {
                    let number = typing.numbered(*var, VarKind::Any, question);
                    Some(Arg::Type(Ty::Open(Some(OpenId::Code(number)))))
                }
                Hole::Const(Const::Var(var)) => {
                    let number = typing.numbered(*var, VarKind::Const, question);
                    Some(Arg::Const(Const::Var(number)))
                }
                // rustc also takes a new unknown for it, and asks again later (`opt_normalize_projection_term`,
                // `rustc_trait_selection/src/traits/project.rs`).
                Hole::Type(ty @ Ty::Assoc(of)) if ty.has_vars() => {
                    let mut own = |arg: &Arg| typing.answered(arg, question);
                    let Arg::Type(subject) = own(&Arg::Type(of.subject.clone())) else {
                        unreachable!("a type gives a type");
                    };
                    let of = AssocOf {
                        subject,
                        of_trait: of
                            .of_trait
                            .with_args(of.of_trait.args.iter().map(own).collect()),
                        name: of.name.clone(),
                    };
                    let value = typing.add_unknown(State::Open, VarKind::Any, TypeGap::Later);
                    let ty = Ty::Open(Some(OpenId::Code(value)));
                    typing.add_goal(Goal::Equal(of, ty.clone()));
                    Some(Arg::Type(ty))
                }
                // It is what it is: `T::Item` of a bound.
                Hole::Type(Ty::Assoc(_)) => None,
                hole => typing.fresh_part(hole, &TypeGap::Written),
            }
        };
        match value {
            Arg::Type(ty) => Arg::Type(ty.put_in(&put)),
            Arg::Const(value) => match put(Hole::Const(value)) {
                Some(known) => known,
                None => Arg::Const(value.clone()),
            },
        }
    }

    fn numbered(&mut self, var: u32, kind: VarKind, question: &mut Question) -> u32 {
        let at = var as usize;
        if question.numbers.len() <= at {
            question.numbers.resize(at + 1, None);
        }
        *question.numbers[at]
            .get_or_insert_with(|| self.add_unknown(State::Open, kind, TypeGap::Later))
    }

    /// The type of `x` in `x.name()` as a question, and its unknowns.
    pub(super) fn question(&mut self, ty: TyAt) -> (Ty, Question) {
        let ty = self.deep(ty);
        let question = RefCell::new(Question::default());
        let all = &self.unknowns.all;
        let tree = self.table.tree_with(ty, &|number| {
            let own = &all[number as usize];
            let is_const = own.kind == VarKind::Const;
            if own.state != State::Open {
                return None;
            }
            let at = question.borrow_mut().number(number, own.kind);
            Some(match is_const {
                true => Arg::Const(Const::Var(at)),
                false => Arg::Type(Ty::Var(at)),
            })
        });
        (tree, question.into_inner())
    }

    /// What `x.name()` means for an `x` of type `of`, with what is known here.
    pub(super) fn method_for(
        &mut self,
        of: TyAt,
        name: MethodName<'_>,
        args: &[Arg],
    ) -> Found<(Answer<Candidates, Doubt>, Option<Callee>)> {
        let (tree, mut question) = self.question(of);
        let of = (&tree, &question.vars[..]);
        let found = self.impls.method_with(&self.site, of, name, args)?;
        let Answer::All(all) = &found else {
            return Ok((found, None));
        };
        let callee = match all.meant() {
            Some(method) => match self.impls.scheme_of_method(method)? {
                Some(scheme) => {
                    let on = self.answered(&Arg::Type(method.on.clone()), &mut question);
                    let args_of = method.of_trait.iter().flat_map(|of| &of.args);
                    let args_of = args_of.map(|arg| self.answered(arg, &mut question));
                    let args_of: Vec<_> = args_of.collect();
                    let Arg::Type(on) = on else {
                        unreachable!("a type gives a type");
                    };
                    Some(self.callee(&scheme, args, Some((on, args_of)), false))
                }
                None => None,
            },
            None => None,
        };
        Ok((found, callee))
    }

    /// `on`: the type of the impl or, for `x.name()`, that of `self`, with the arguments of the trait.
    pub(super) fn callee(
        &mut self,
        scheme: &Scheme,
        written: &[Arg],
        on: Option<(Ty, Vec<Arg>)>,
        is_path: bool,
    ) -> Callee {
        let (own, values) = self.declared(scheme, written);
        let gap = TypeGap::declared(scheme);
        let receiver = own.receiver.as_ref().map(|ty| self.take(ty, &gap));
        if let Some((on, args)) = on {
            let on = self.keyed(&on);
            let subject = match is_path {
                true => own.self_type.as_ref().map(|ty| self.take(ty, &gap)),
                false => receiver,
            };
            if let Some(subject) = subject {
                self.equal(subject, on);
            }
            let asked = own.of_trait.iter().flat_map(|of| &of.args);
            for (own, arg) in asked.zip(&args) {
                match (own, arg) {
                    (Arg::Type(own), Arg::Type(arg)) => {
                        let (own, arg) = (self.take(own, &gap), self.keyed(arg));
                        self.equal(own, arg);
                    }
                    (Arg::Const(own), Arg::Const(arg)) => {
                        let (own, arg) = (self.table.add_const(own), self.table.add_const(arg));
                        let _ = self.unify_consts(own, arg);
                    }
                    _ => {}
                }
            }
        }
        let inputs = own.inputs.map(|types| {
            let first = receiver.filter(|_| is_path);
            let types = types.iter().map(|ty| self.take(ty, &gap));
            first.into_iter().chain(types).collect()
        });
        let args = values.iter().map(|arg| match arg {
            Arg::Type(ty) => Part::Type(self.keyed(ty)),
            Arg::Const(value) => Part::Const(self.table.add_const(value)),
        });
        Callee {
            args: args.collect(),
            inputs,
            output: self.take(&own.output, &gap),
        }
    }

    /// The same for what a lookup without unknowns found: each one in it is new.
    pub(super) fn callee_of(&mut self, named: &OfItem) -> Callee {
        let mut question = Question::default();
        let on = named.on.as_ref().map(|(ty, args)| {
            let Some(ty) = ty else {
                let any = self.add_unknown(State::Open, VarKind::Any, TypeGap::Later);
                let args = args.iter();
                let args = args.map(|arg| self.fresh_arg(arg, &TypeGap::Later));
                return (Ty::Open(Some(OpenId::Code(any))), args.collect());
            };
            let Arg::Type(ty) = self.answered(&Arg::Type(ty.clone()), &mut question) else {
                unreachable!("a type gives a type");
            };
            let args = args.iter();
            let args = args.map(|arg| self.answered(arg, &mut question)).collect();
            (ty, args)
        });
        self.callee(&named.scheme, &named.args, on, true)
    }

    /// Why nobody knows it: the first doubt, or the cause of the unknown that it is about.
    pub(super) fn gap_from(&self, doubts: &[Doubt]) -> TypeGap {
        let of_code = doubts.iter().find_map(|doubt| match doubt {
            Doubt::Type(Some(OpenId::Code(number))) => Some(*number),
            _ => None,
        });
        match of_code {
            Some(number) => self.unknowns.all[number as usize].gap.clone(),
            None => TypeGap::doubted(self.impls, doubts),
        }
    }

    // ---- The end ----

    /// No number in a goal that waits for something else is chosen (R6). Such a goal can say each unknown in it, and so
    /// what another goal waits for.
    fn withhold_numbers(&mut self) {
        while self.withhold_waiting() {}
    }

    /// Says whether something new is withheld.
    fn withhold_waiting(&mut self) -> bool {
        let mut stopped = Vec::new();
        let waiting = std::mem::take(&mut self.unknowns.waiting);
        for own in &waiting {
            let goal = self.with_known(&own.goal);
            let subject = match &goal {
                Goal::Has(ty, _) => Some(ty),
                Goal::Equal(of, _) => Some(&of.subject),
                Goal::Unknown(_) => None,
            };
            let subject = subject.and_then(number_of);
            let all = self.unknowns_of(&goal);
            let stops = |number: &u32| {
                let own = &self.unknowns.all[*number as usize];
                let is_subject = subject == Some(*number) && own.kind == VarKind::Any;
                own.state == State::Withheld || (is_subject && own.state == State::Open)
            };
            if let Some(by) = all.iter().find(|number| stops(number)) {
                stopped.push((all.clone(), self.unknowns.all[*by as usize].gap.clone()));
            }
        }
        self.unknowns.waiting = waiting;
        let mut has_new = false;
        for (all, gap) in stopped {
            for number in all {
                has_new |= self.unknowns.all[number as usize].state == State::Open;
                self.withhold_one(number, &gap);
            }
        }
        has_new
    }

    /// Nothing more comes for the unknowns of this code.
    pub(super) fn close(&mut self) -> Found<()> {
        self.settle()?;
        for number in std::mem::take(&mut self.unknowns.never) {
            let ty = self.table.unknown(number);
            self.withhold(ty, &TypeGap::Never);
        }
        self.withhold_numbers();
        let mut next = self.unknowns.first;
        while let Some(own) = self.unknowns.all.get(next) {
            let number = next;
            next += 1;
            let (state, name) = match own.kind {
                VarKind::Int => (own.state, "i32"),
                VarKind::Float => (own.state, "f64"),
                VarKind::Any | VarKind::Const => continue,
            };
            if state == State::Open {
                let mut ty = self.table.builtin(name);
                // For `f32: From<_>` rustc takes `f32` (`calculate_fallback_to_f32`, `rustc_hir_typeck/src/fallback.rs`). There
                // are only these two, so it is the same to see that it cannot be the other one.
                if name == "f64" && self.is_refused(number as u32, ty)? {
                    ty = self.table.builtin("f32");
                }
                self.rule = Rule::Number;
                self.set(number as u32, Part::Type(ty));
                self.settle()?;
            }
        }
        for (from, to) in std::mem::take(&mut self.casts) {
            // A `_` takes the type of `x` (`CastCheck::do_check` in `rustc_hir_typeck/src/cast.rs` tries a conversion first).
            // What stands where nobody has read it can be a number of another kind.
            let left = self.unknowns_in(to);
            let withheld = left.iter().find_map(|number| {
                let own = &self.unknowns.all[*number as usize];
                (own.state == State::Withheld).then(|| own.gap.clone())
            });
            match withheld {
                Some(gap) => self.withhold(to, &gap),
                None if left.is_empty() => {}
                None => {
                    let _ = self.convert(from, to)?;
                }
            }
        }
        self.settle()?;
        self.take_captures()?;
        self.unknowns.waiting.clear();
        self.unknowns.first = self.unknowns.all.len();
        Ok(())
    }
}

/// Gives the unknowns that are left new numbers, and each type the rules that it comes from.
#[derive(Default)]
pub(super) struct Closing {
    known: FxHashMap<TyAt, (TyAt, Rules)>,
    numbers: FxHashMap<u32, u32>,
    pub(super) gaps: Vec<TypeGap>,
}

impl Closing {
    /// The number that an unknown has from now on.
    pub(super) fn number(&mut self, typing: &Typing<'_, '_, '_>, number: u32) -> u32 {
        *self.numbers.entry(number).or_insert_with(|| {
            let own = &typing.unknowns.all[number as usize];
            self.gaps.push(own.gap.clone());
            self.gaps.len() as u32 - 1
        })
    }

    pub(super) fn ty(&mut self, typing: &mut Typing<'_, '_, '_>, ty: TyAt) -> (TyAt, Rules) {
        if let Some(known) = self.known.get(&ty) {
            return *known;
        }
        let mut rules = Rules::default();
        let own = match typing.table.kind(ty) {
            Kind::Unknown(number) => match typing.unknowns.all[number as usize].state {
                State::Is(Part::Type(known), rule) => {
                    rules.add(rule.into());
                    let (known, more) = self.ty(typing, known);
                    rules.add(more);
                    known
                }
                _ => {
                    let number = self.number(typing, number);
                    typing.table.unknown(number)
                }
            },
            _ => {
                let parts = typing.table.parts(ty).clone();
                let mut new = Vec::new();
                for part in parts.iter() {
                    new.push(match part {
                        Part::Type(ty) => {
                            let (ty, more) = self.ty(typing, *ty);
                            rules.add(more);
                            Part::Type(ty)
                        }
                        Part::Const(at) => {
                            let at = typing.head_const(*at);
                            let is_open = matches!(typing.table.length(at), Const::Var(_));
                            Part::Const(match is_open {
                                true => typing.table.add_const(&Const::Written("_".to_string())),
                                false => at,
                            })
                        }
                    });
                }
                typing.table.with_parts(ty, &new)
            }
        };
        self.known.insert(ty, (own, rules));
        (own, rules)
    }

    pub(super) fn answer<T>(
        &mut self,
        typing: &Typing<'_, '_, '_>,
        answer: Answer<T, Doubt>,
    ) -> Answer<T, Doubt> {
        match answer {
            Answer::AtLeast(some) => {
                let gaps = some.gaps().iter().cloned();
                let gaps = gaps.map(|gap| self.doubt(typing, gap)).collect();
                Answer::new(some.found, gaps)
            }
            found => found,
        }
    }

    /// `doubt` about the unknowns that are left.
    fn doubt(&mut self, typing: &Typing<'_, '_, '_>, doubt: Doubt) -> Doubt {
        match doubt {
            Doubt::Type(Some(OpenId::Code(number))) => {
                Doubt::Type(Some(OpenId::Code(self.number(typing, number))))
            }
            doubt => doubt,
        }
    }
}

impl Question {
    fn number(&mut self, number: u32, kind: VarKind) -> u32 {
        let known = self.numbers.iter().position(|own| *own == Some(number));
        known.unwrap_or_else(|| {
            self.numbers.push(Some(number));
            self.vars.push(kind);
            self.vars.len() - 1
        }) as u32
    }
}
