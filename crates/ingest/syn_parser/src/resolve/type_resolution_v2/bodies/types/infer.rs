//! What a body says about the types that are not written: `design-inference.md`. The rules are named as there (R1 to R14).
//!
//! An unknown is *open* as long as rustc does not know it either, and *withheld* if rustc may know it and ploke does not.
//! What follows from two types being equal, or from a goal, is true whenever it is found. What rustc chooses by what it
//! knows at one place, ploke may choose only if nothing that counts there is withheld.

mod waiting;

use std::cell::RefCell;

use super::*;
use crate::resolve::impls::{Adjust, CallAsked, Declares, Goal, Holds, Hole, Scheme, VarKind};
use waiting::{Contact, GapAt, Gaps, Waiting, What};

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
    Is(Part, Rule),
}

#[derive(Debug, Clone)]
struct Unknown {
    state: State,
    kind: VarKind,
    /// Why it is not known, if it stays so and was not decided at one of the `gaps`.
    cause: TypeGap,
    /// Where it can have been decided. It is withheld as long as one of them is open.
    gaps: Vec<GapAt>,
    /// When it was changed last, by [`Unknowns::clock`].
    changed: u32,
}

#[derive(Default)]
pub(super) struct Unknowns<'a> {
    all: Vec<Unknown>,
    gaps: Gaps,
    /// In the order of the code.
    waiting: Vec<Waiting<'a>>,
    /// How many there were.
    count: u32,
    /// Goes on with each change of an unknown.
    clock: u32,
    /// Whether something was learned since the goals were asked.
    has_news: bool,
    /// Whether one of those that wait is looked at, other than a goal.
    is_choosing: bool,
    /// What the conversion that is looked at now still needs.
    contact: Option<Contact>,
    /// While something is only tried: what was there before.
    before: Option<Vec<(u32, Unknown)>>,
    /// Those that a value was converted to which never comes.
    never: Vec<u32>,
    /// Two types that have to be equal and are not (R13).
    pub(super) fault: Option<String>,
    /// The first one of the code that is read now. The earlier ones are done.
    first: usize,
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
    /// Where the later ones wait, if it was not clear what one of them does.
    waits: Option<GapAt>,
}

impl Joined {
    pub(super) fn place(&self) -> TyAt {
        self.place
    }

    pub(super) fn count(&self) -> usize {
        self.count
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

    fn add_unknown(&mut self, kind: VarKind, cause: TypeGap) -> u32 {
        self.unknowns.all.push(Unknown {
            state: State::Open,
            kind,
            cause,
            gaps: Vec::new(),
            changed: self.unknowns.clock,
        });
        self.unknowns.all.len() as u32 - 1
    }

    /// One that rustc may know, and ploke does not because of `gap`.
    fn add_withheld(&mut self, kind: VarKind, gap: TypeGap) -> u32 {
        let number = self.add_unknown(kind, TypeGap::Later);
        let gap = self.unknowns.gaps.add_final(gap);
        self.unknowns.all[number as usize].gaps.push(gap);
        number
    }

    /// One that the rest of the code says for [`TypeGap::Later`], and that is withheld for every other cause.
    fn add_by(&mut self, kind: VarKind, gap: &TypeGap) -> u32 {
        match gap {
            TypeGap::Later => self.add_unknown(kind, TypeGap::Later),
            gap => self.add_withheld(kind, gap.clone()),
        }
    }

    /// A type that other expressions say.
    pub(super) fn open(&mut self) -> TyAt {
        self.open_until(TypeGap::Later)
    }

    /// The same with the cause that it has if nothing says it.
    pub(super) fn open_until(&mut self, gap: TypeGap) -> TyAt {
        let number = self.add_unknown(VarKind::Any, gap);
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
        let number = self.add_unknown(kind, TypeGap::Number { is_float });
        self.table.unknown(number)
    }

    /// A type that rustc may know, and ploke does not because of `gap`.
    pub(super) fn hole(&mut self, gap: TypeGap) -> TyAt {
        let number = self.add_withheld(VarKind::Any, gap);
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
            Kind::Unknown(number) => self.unknowns.cause(number).clone(),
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
        matches!(self.kind(ty), Kind::Unknown(_))
    }

    pub(super) fn is_open(&self, ty: TyAt) -> bool {
        self.is_unknown(ty) && !self.is_withheld(ty)
    }

    pub(super) fn is_withheld(&self, ty: TyAt) -> bool {
        match self.kind(ty) {
            Kind::Unknown(number) => self.unknowns.withheld_by(number).is_some(),
            _ => false,
        }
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
        while let Some(number) = self.table.length(at).number_in_code()
            && let State::Is(Part::Const(known), _) = self.unknowns.all[number as usize].state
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

    /// `None` if it is not known by now.
    pub(super) fn const_of(&self, at: ConstAt) -> Option<Const> {
        let value = self.table.length(self.head_const(at));
        value.number_in_code().is_none().then(|| value.clone())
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
        self.unknowns.clock += 1;
        let own = &mut self.unknowns.all[number as usize];
        if let Some(before) = &mut self.unknowns.before {
            before.push((number, own.clone()));
        }
        change(own);
        own.changed = self.unknowns.clock;
    }

    fn set(&mut self, number: u32, value: Part) {
        let rule = self.rule;
        self.change(number, |own| own.state = State::Is(value, rule));
        self.unknowns.has_news = true;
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
            // What stands for a type and a constant is a type that nobody chooses.
            Arg::Open(id) => {
                let id = id.unwrap_or(OpenId::Unread);
                Arg::Type(self.fresh(&Ty::Open(Some(id)), gap))
            }
        }
    }

    fn fresh_part(&mut self, hole: Hole<'_>, gap: &TypeGap) -> Option<Arg> {
        let numbered = |number| Some(Arg::Type(Ty::Open(Some(OpenId::Code(number)))));
        match hole {
            Hole::Type(Ty::Open(None)) => numbered(self.add_by(VarKind::Any, gap)),
            Hole::Type(Ty::Open(Some(OpenId::Code(_)))) => None,
            Hole::Type(Ty::Open(id)) => {
                let gap = match id {
                    Some(OpenId::Written(_) | OpenId::Std(_) | OpenId::Macro(_)) => {
                        TypeGap::doubted(self.impls, &[Doubt::Type(*id)])
                    }
                    _ => TypeGap::Written,
                };
                numbered(self.add_withheld(VarKind::Any, gap))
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
                let value = self.add_unknown(VarKind::Any, TypeGap::Later);
                let ty = Ty::Open(Some(OpenId::Code(value)));
                self.add_goal(Goal::Equal(of, ty.clone()));
                Some(Arg::Type(ty))
            }
            Hole::Const(Const::Open(Some(OpenId::Code(_)))) => None,
            Hole::Const(Const::Open(None)) => {
                let number = self.add_by(VarKind::Const, gap);
                Some(Arg::Const(Const::of_code(number)))
            }
            Hole::Const(Const::Open(Some(OpenId::Unread))) => {
                let number = self.add_withheld(VarKind::Const, TypeGap::Written);
                Some(Arg::Const(Const::of_code(number)))
            }
            // One with a place is only the same as itself.
            Hole::Const(
                Const::Open(Some(_))
                | Const::Param(_)
                | Const::Var(_)
                | Const::Value(_)
                | Const::Item(_),
            )
            | Hole::Type(_) => None,
        }
    }

    /// What a function declares, and the values of its parameters: new unknowns where `written` does not say them.
    fn declared<'t>(
        &mut self,
        scheme: &Scheme,
        written: impl Iterator<Item = (usize, &'t WrittenArg)>,
    ) -> (Declares, Vec<Arg>) {
        let values = scheme.params.iter().map(|param| match param {
            Arg::Type(_) | Arg::Open(_) => {
                let number = self.add_unknown(VarKind::Any, TypeGap::Later);
                Arg::Type(Ty::Open(Some(OpenId::Code(number))))
            }
            Arg::Const(_) => {
                let number = self.add_unknown(VarKind::Const, TypeGap::Later);
                Arg::Const(Const::of_code(number))
            }
        });
        let mut values: Vec<_> = values.collect();
        for (at, arg) in written {
            values[at] = self.fresh_arg(&arg.for_param(scheme.kinds[at]), &TypeGap::Later);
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
                        Arg::Const(value) => {
                            let number = value.number_in_code();
                            self.withhold_all(number.as_slice(), &gap);
                        }
                        Arg::Open(_) => {}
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
        let (own, other) = (self.table.length(a), self.table.length(b));
        let (number, other_number) = (own.number_in_code(), other.number_in_code());
        // What is withheld learns nothing. Else it would be equal to what it is only compared with.
        let is_open = |number: &u32| self.unknowns.withheld_by(*number).is_none();
        match (number.filter(is_open), other_number.filter(is_open)) {
            (Some(gone), _) => {
                if let Some(left) = other_number {
                    self.touch_as(left, gone);
                }
                self.set(gone, Part::Const(b));
                Same::Yes
            }
            (None, Some(gone)) => {
                if let Some(left) = number {
                    self.touch_as(left, gone);
                }
                self.set(gone, Part::Const(a));
                Same::Yes
            }
            // Of an expression nobody knows the value. Where rustc demands that they are equal, they are. Where it only tries,
            // it can go another way.
            (None, None) => match (own, other) {
                (Const::Value(own), Const::Value(other)) if own.compare(other) == Some(false) => {
                    Same::No
                }
                _ => match self.unknowns.before.is_some() {
                    true => Same::Maybe,
                    false => Same::Yes,
                },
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
        let (left, gone) = match self.unknowns.withheld_by(a) {
            Some(_) => (a, b),
            None => (b, a),
        };
        self.touch_as(left, gone);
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
        if !self.unknowns.all[number as usize].gaps.is_empty() {
            for part in self.unknowns_in(ty) {
                self.touch_as(part, number);
            }
        }
        self.set(number, Part::Type(ty));
        Same::Yes
    }

    // ---- Conversions (R3) ----

    /// The same for a value that no expression is.
    pub(super) fn coerce(&mut self, from: TyAt, to: TyAt) -> Found<()> {
        self.convert_value(None, from, to)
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

    /// `No` leaves both as they are. What `Maybe` needs is in [`Unknowns::contact`].
    fn convert(&mut self, from: TyAt, to: TyAt) -> Found<Same> {
        let (from, to) = (self.known(from)?, self.known(to)?);
        let from = self.head(from);
        if from == to || from == self.basic.never {
            return Ok(Same::Yes);
        }
        if self.is_withheld_type(from) {
            return Ok(self.unclear(from, to));
        }
        if self.is_withheld(to) && !self.is_unknown(from) && self.is_convertible(from) {
            return Ok(self.unclear(to, from));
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
        if self.is_open_type(wanted) {
            return Ok(None);
        }
        if self.is_withheld_type(own) {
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
        self.not_yet(gap, &[other])
    }

    /// Whether rustc does not know it either, and it can be any type. Behind a pointer nothing is converted to such a one,
    /// whatever the value is: `T: Unsize<_>` is ambiguous, and the first step of `*` fits (`coerce_unsized_old_solver` and
    /// `coerce_to_ref`). A number that is open fits only some of the steps.
    fn is_open_type(&self, ty: TyAt) -> bool {
        self.is_open(ty) && self.open_kind(ty) == Some(VarKind::Any)
    }

    /// Whether nothing is known of it. A number is not such a type, whichever it is: it is no `!`, and never converted.
    fn is_withheld_type(&self, ty: TyAt) -> bool {
        self.is_withheld(ty) && self.open_kind(ty) == Some(VarKind::Any)
    }

    /// Nothing is converted, if both can be the same.
    fn converted_as(&mut self, from: TyAt, to: TyAt) -> Same {
        self.rule = Rule::Converted;
        match self.try_unify(from, to) {
            Same::Maybe => self.not_yet(doubt_if_same(), &[from, to]),
            same => same,
        }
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
        Ok(self.not_yet(doubt_if_same(), &[own, wanted]))
    }

    /// `[T; 3]` to `[T]` and `Lamp` to `dyn Shape`, behind a pointer. `None` if it is not such a conversion.
    fn unsize(&mut self, own: TyAt, wanted: TyAt) -> Found<Option<Same>> {
        let (own, wanted) = (self.known(own)?, self.known(wanted)?);
        if own == wanted {
            return Ok(Some(Same::Yes));
        }
        if self.is_open_type(wanted) {
            return Ok(None);
        }
        if self.is_withheld_type(own) {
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
            let same = self.not_yet(doubt_if_same(), &[own, wanted]);
            return Ok(Some(same));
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
            waits: None,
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
        self.add_waiting(What::Goal(goal));
    }

    /// Asks once for a goal that may not hold, and takes what follows if it does. Says whether it does.
    pub(super) fn learn(&mut self, goal: Goal) -> Found<bool> {
        let site = self.site.clone();
        let holds = self.ask_solver(&site, &goal, false)?;
        Ok(matches!(holds, Some(Holds::Yes)))
    }

    /// What `f()` asks and gives if a trait says it: `f` is a type parameter, a `dyn Fn()`, or a `Box` with one. Each of the
    /// three traits asks for `FnOnce`, so the first step that has this one counts (`try_overloaded_call_step`).
    pub(super) fn called_by_trait(
        &mut self,
        (of, ty, refs): (ExprId, TyAt, usize),
        count: usize,
    ) -> Found<Result<Callee, TypeGap>> {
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
                    return Ok(Err(gap));
                }
                Holds::Yes | Holds::Maybe { .. } => {}
            }
            match at {
                0 => self.turned.remove(&callee),
                _ => {
                    let by = vec![Adjust::Deref; refs + at];
                    self.turned.insert(callee, Turned::By(by))
                }
            };
            let output = self.given_by(own, ("ops::FnOnce", Some(input)), "Output");
            self.settle()?;
            return Ok(Ok(Callee {
                inputs: Some(inputs),
                ..Callee::unknown(output)
            }));
        }
        self.turned.insert(callee, Turned::Steps(end.clone()));
        Ok(Err(end))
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
            let all = waiting.iter().filter_map(|own| match &own.what {
                What::Goal(goal) => Some(goal.clone()),
                What::Convert(_) | What::Join(_) | What::Look(_) => None,
            });
            let all: Vec<_> = all.collect();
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

    /// What the solver says of the goal. The values that it has for the unknowns are taken, also if it is not sure that the
    /// goal holds, but then only if it has to hold (`is_sure`). `None`: nothing in it can be learned now.
    fn ask_solver(
        &mut self,
        site: &CodeSite<'a>,
        goal: &Goal,
        is_sure: bool,
    ) -> Found<Option<Holds>> {
        let goal = self.with_known(goal);
        let (own, mut question) = self.numbered_goal(&goal);
        let is_value = |of: &Goal| match of {
            Goal::Equal(_, ty) => number_of(ty).is_some(),
            _ => false,
        };
        if question.vars.is_empty() && !is_value(&goal) {
            return Ok(None);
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
        let asked = value.unwrap_or(own);
        let reply = self.impls.ask(site, &asked, &question.vars)?;
        if !is_sure && !matches!(reply.holds, Holds::Yes) {
            return Ok(Some(reply.holds));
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
                    let own = self.table.add_const(&Const::of_code(number));
                    let value = self.table.add_const(&value);
                    let _ = self.unify_consts(own, value);
                }
                Arg::Open(_) => {}
            }
        }
        Ok(Some(reply.holds))
    }

    /// The goal as a question, and its unknowns.
    fn numbered_goal(&self, goal: &Goal) -> (Goal, Question) {
        let question = RefCell::new(Question::default());
        let all = &self.unknowns.all;
        let own = goal.put_in(&|hole| {
            let (number, is_const) = match hole {
                Hole::Type(ty) => (number_of(ty)?, false),
                Hole::Const(value) => (value.number_in_code()?, true),
            };
            let own = &all[number as usize];
            // What is withheld gets no number, so that nothing is chosen because of it.
            if self.unknowns.withheld_by(number).is_some() {
                return None;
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
            let What::Goal(goal) = &own.what else {
                continue;
            };
            let goal = self.with_known(goal);
            if self.unknowns_of(&goal).contains(&number) {
                asked.push((own.site.clone(), goal));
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
                Hole::Const(value) => value.number_in_code(),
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
                    Some(Arg::Type(own.tree(ty)))
                }
                Hole::Const(value) => {
                    value.number_in_code()?;
                    let at = own.table.add_const(value);
                    let at = own.head_const(at);
                    Some(Arg::Const(own.table.length(at).clone()))
                }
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
                    Some(Arg::Const(Const::of_code(number)))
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
                    let value = typing.add_unknown(VarKind::Any, TypeGap::Later);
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
            Arg::Open(_) => own.into_inner().0.fresh_arg(value, &TypeGap::Written),
        }
    }

    fn numbered(&mut self, var: u32, kind: VarKind, question: &mut Question) -> u32 {
        let at = var as usize;
        if question.numbers.len() <= at {
            question.numbers.resize(at + 1, None);
        }
        *question.numbers[at].get_or_insert_with(|| self.add_unknown(kind, TypeGap::Later))
    }

    /// The type of `x` in `x.name()` as a question, and its unknowns.
    pub(super) fn question(&mut self, ty: TyAt) -> (Ty, Question) {
        let ty = self.deep(ty);
        let question = RefCell::new(Question::default());
        let all = &self.unknowns.all;
        let tree = self.table.tree_with(ty, &|number| {
            let own = &all[number as usize];
            let is_const = own.kind == VarKind::Const;
            if self.unknowns.withheld_by(number).is_some() {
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
        args: &[WrittenArg],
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
                    let written = scheme.own.clone().zip(args);
                    let callee = self.callee(&scheme, written, Some((on, args_of)), false);
                    let is_handed = matches!(method.runs, Runs::Outside | Runs::Open(_))
                        && self.impls.has_steps(&scheme);
                    Some(Callee {
                        handed: is_handed.then(|| scheme.clone()),
                        any_impl: matches!(method.runs, Runs::Open(_)).then_some(scheme),
                        ..callee
                    })
                }
                None => None,
            },
            None => None,
        };
        Ok((found, callee))
    }

    /// `on`: the type of the impl or, for `x.name()`, that of `self`, with the arguments of the trait.
    fn callee<'t>(
        &mut self,
        scheme: &Scheme,
        written: impl Iterator<Item = (usize, &'t WrittenArg)>,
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
            Arg::Open(id) => Part::Type(self.keyed(&Ty::Open(*id))),
        });
        Callee {
            args: args.collect(),
            inputs,
            output: self.take(&own.output, &gap),
            of: Some(Taker::Declared(
                scheme.of,
                usize::from(receiver.is_some() && !is_path),
            )),
            any_impl: None,
            handed: None,
        }
    }

    /// The same for what a lookup without unknowns found: each one in it is new.
    pub(super) fn callee_of(&mut self, named: &OfItem) -> Callee {
        let mut question = Question::default();
        let on = named.on.as_ref().map(|(ty, args)| {
            let Arg::Type(ty) = self.answered(&Arg::Type(ty.clone()), &mut question) else {
                unreachable!("a type gives a type");
            };
            let args = args.iter();
            let args = args.map(|arg| self.answered(arg, &mut question)).collect();
            (ty, args)
        });
        let scheme = &*named.scheme;
        // The type that has the trait is the first parameter.
        let of_trait = (1..scheme.own.start).zip(&named.of_trait);
        let written = of_trait.chain(scheme.own.clone().zip(&named.args));
        self.callee(scheme, written, on, true)
    }

    /// Why nobody knows it: the first doubt, or the cause of the unknown that it is about.
    pub(super) fn gap_from(&self, doubts: &[Doubt]) -> TypeGap {
        let of_code = doubts.iter().find_map(|doubt| match doubt {
            Doubt::Type(Some(OpenId::Code(number))) => Some(*number),
            _ => None,
        });
        match of_code {
            Some(number) => self.unknowns.cause(number).clone(),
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
            // What a conversion can have decided is touched by its gap.
            let What::Goal(goal) = &own.what else {
                continue;
            };
            let goal = self.with_known(goal);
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
                is_subject || self.unknowns.withheld_by(*number).is_some()
            };
            if let Some(by) = all.iter().find(|number| stops(number)) {
                stopped.push((all.clone(), self.unknowns.cause(*by).clone()));
            }
        }
        self.unknowns.waiting = waiting;
        let mut has_new = false;
        for (all, gap) in stopped {
            let is_open = |number: &u32| self.unknowns.withheld_by(*number).is_none();
            has_new |= all.iter().any(is_open);
            self.withhold_all(&all, &gap);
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
        // A number can be released by what another one says.
        loop {
            self.withhold_numbers();
            if !self.default_numbers()? {
                break;
            }
        }
        for (from, to) in std::mem::take(&mut self.casts) {
            // A `_` takes the type of `x` (`CastCheck::do_check` in `rustc_hir_typeck/src/cast.rs` tries a conversion first).
            // What stands where nobody has read it can be a number of another kind.
            let left = self.unknowns_in(to);
            let mut withheld = left.iter();
            let withheld = withheld.find_map(|number| self.unknowns.withheld_by(*number).cloned());
            match withheld {
                Some(gap) => self.withhold(to, &gap),
                None if left.is_empty() => {}
                None => {
                    self.unknowns.contact = None;
                    if self.convert(from, to)? == Same::Maybe {
                        self.withhold_contact();
                    }
                }
            }
        }
        self.settle()?;
        self.note_open_joins();
        self.take_captures()?;
        self.end_waiting();
        self.unknowns.first = self.unknowns.all.len();
        Ok(())
    }

    /// Gives each number that is still open its default (R6). Says whether there was one.
    fn default_numbers(&mut self) -> Found<bool> {
        let mut next = self.unknowns.first;
        let mut has_any = false;
        while let Some(own) = self.unknowns.all.get(next) {
            let number = next as u32;
            next += 1;
            let name = match own.kind {
                VarKind::Int => "i32",
                VarKind::Float => "f64",
                VarKind::Any | VarKind::Const => continue,
            };
            if own.state != State::Open || self.unknowns.withheld_by(number).is_some() {
                continue;
            }
            let mut ty = self.table.builtin(name);
            // For `f32: From<_>` rustc takes `f32` (`calculate_fallback_to_f32`, `rustc_hir_typeck/src/fallback.rs`). There
            // are only these two, so it is the same to see that it cannot be the other one.
            if name == "f64" && self.is_refused(number, ty)? {
                ty = self.table.builtin("f32");
            }
            self.rule = Rule::Number;
            self.set(number, Part::Type(ty));
            self.settle()?;
            has_any = true;
        }
        Ok(has_any)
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
            self.gaps.push(typing.unknowns.cause(number).clone());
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
                    let (part, more) = self.part(typing, *part);
                    rules.add(more);
                    new.push(part);
                }
                typing.table.with_parts(ty, &new)
            }
        };
        self.known.insert(ty, (own, rules));
        (own, rules)
    }

    pub(super) fn part(&mut self, typing: &mut Typing<'_, '_, '_>, part: Part) -> (Part, Rules) {
        match part {
            Part::Type(ty) => {
                let (ty, rules) = self.ty(typing, ty);
                (Part::Type(ty), rules)
            }
            Part::Const(at) => {
                let at = typing.head_const(at);
                let at = match typing.table.length(at).number_in_code() {
                    Some(number) => {
                        let number = self.number(typing, number);
                        typing.table.add_const(&Const::of_code(number))
                    }
                    None => at,
                };
                (Part::Const(at), Rules::default())
            }
        }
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
