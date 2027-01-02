//! What a closure takes from the code around it, and by that how it can be called.
//!
//! As in rustc, this comes last, when the types are known, and no other type of the code depends on it. Each use of a local
//! name from around the closure is a place such as `lamp.bulb`, with what is done to it (`expr_use_visitor.rs` in
//! `rustc_hir_typeck/src`). Of these follow the places that are taken, and how (`upvar.rs`). The functions here have the
//! names of those in rustc where they do the same. If anything that counts is not known, nothing is said of the closure.

use super::*;
use crate::parser::code::{Front, PathStart};
use crate::resolve::impls::{Adjust, CodeOf, Holds, Life, PlaceKind};

/// What the place where an expression stands does to its value.
#[derive(Debug, Clone)]
pub(super) enum Turned {
    /// Before a field or index, and before the `.` of a method.
    By(Vec<Adjust>),
    /// It was converted to this type, of which something was known there. For rustc this is another question than what the
    /// type is in the end: a `&mut T` that goes to an open type is moved, and else there is a new `&mut` to `*x`.
    To(TyAt),
    /// The same for a type like `Box<dyn Shape>` or `fn()`. No `*` is added, and the value is moved or copied.
    Whole(TyAt),
    /// Nobody knows to what it is converted.
    Unclear(TypeGap),
    /// It was converted to its own type, which is a reference or not known. A reference is a new one to `*x` if rustc knew that
    /// there, and else it is moved or copied.
    Again(TypeGap),
    /// Before a field, or where it is called. Nobody knows how often `*` is added, which any type with a `Deref` can have.
    Steps(TypeGap),
}

/// A closure or `async` block whose code is read.
pub(super) struct Taking<'a> {
    pub(super) id: ExprId,
    pub(super) site: Rc<CodeSite<'a>>,
    /// The names that its own code makes.
    pub(super) inside: Vec<LocalId>,
    pub(super) parts: Parts,
}

/// The parts of its type that are found here.
#[derive(Clone, Copy)]
pub(super) struct Parts {
    /// How a closure can be called, if the place where it stands did not say it.
    pub(super) kind: Option<TyAt>,
    /// Whether the place can still say it.
    pub(super) is_late: bool,
    /// The types of what it takes.
    pub(super) captures: TyAt,
}

/// What is done with a place. More counts for more (`UpvarCapture` and `determine_capture_info`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Use {
    Read,
    /// What a `&mut` in the place leads to is changed, so nobody else may use the `&mut` (`UniqueImmutable`).
    ChangeBehind,
    Change,
    Move,
}

impl Use {
    fn borrow(is_mut: bool) -> Self {
        match is_mut {
            true => Self::Change,
            false => Self::Read,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Deref,
    Field(String),
    Index,
}

/// `lamp.bulb`, or `*lamp`.
#[derive(Debug, Clone)]
struct Place {
    local: LocalId,
    /// Each with the type before it.
    steps: Vec<(Step, TyAt)>,
    ty: TyAt,
}

impl Place {
    fn push(&mut self, step: Step, ty: TyAt) {
        self.steps.push((step, std::mem::replace(&mut self.ty, ty)));
    }

    /// Whether `other` is this place or a part of it.
    fn has(&self, other: &Self) -> bool {
        let steps = self.steps.iter().map(|(step, _)| step);
        let mut others = other.steps.iter().map(|(step, _)| step);
        self.local == other.local && steps.into_iter().all(|step| others.next() == Some(step))
    }

    fn first_deref(&self) -> Option<usize> {
        self.steps.iter().position(|(step, _)| *step == Step::Deref)
    }
}

/// The places that one closure takes.
#[derive(Debug, Clone, Default)]
pub(super) struct Taken {
    places: Vec<(Place, Use)>,
    /// If that depends on lifetimes that are not known: why, and what it takes if they are the same.
    or: Option<(TypeGap, Vec<(Place, Use)>)>,
    /// Each name from around it that stands in it.
    names: Vec<LocalId>,
}

pub(super) type AllTaken = FxHashMap<ExprId, Result<Taken, TypeGap>>;

enum Stop {
    /// Something that counts is not known.
    Gap(TypeGap),
    Fault(SynParserError),
}

impl From<SynParserError> for Stop {
    fn from(fault: SynParserError) -> Self {
        Self::Fault(fault)
    }
}

type Seen<T> = Result<T, Stop>;

impl<'a, 'g> Typing<'_, 'a, 'g> {
    /// Notes what the value of `id` is converted to, if that can be another type than it has.
    pub(super) fn note_target(&mut self, id: ExprId, to: TyAt) -> Found<()> {
        let to = self.known(to)?;
        if let Some(turned) = self.turned_into(to) {
            self.turned.insert(id, turned);
        }
        Ok(())
    }

    /// `None` if only a value of just this type becomes a `to`, or if nothing is known of it.
    pub(super) fn turned_into(&self, to: TyAt) -> Option<Turned> {
        match self.kind(to) {
            Kind::Unknown(_) if self.is_withheld(to) => Some(Turned::Unclear(self.gap_of(to))),
            Kind::Reference(_) | Kind::Pointer(_) => Some(Turned::To(to)),
            _ if self.is_outside(to) => Some(Turned::To(to)),
            Kind::Item(_) | Kind::Other(_) => Some(Turned::Whole(to)),
            _ => None,
        }
    }

    /// Says for each closure of the code what it takes, the inner ones first, and then asks the goals that waited for it.
    pub(super) fn take_captures(&mut self) -> Found<()> {
        let all = std::mem::take(&mut self.closures);
        if all.is_empty() {
            return Ok(());
        }
        let mut done = AllTaken::default();
        let calls = self.calls.iter().enumerate();
        let calls: HashMap<_, _> = calls.map(|(at, call)| (call.id, at)).collect();
        let is_precise = self.impls.has_precise_captures();
        for own in all {
            let mut read = |is_same| {
                let walk = Walk {
                    typing: self,
                    own: &own,
                    done: &done,
                    calls: &calls,
                    is_precise,
                    is_same,
                    unsure: None,
                    uses: Vec::new(),
                    names: Vec::new(),
                };
                walk.read()
            };
            let found = match read(false) {
                Ok((taken, Some(gap))) => read(true).map(|(or, _)| (taken, Some((gap, or)))),
                Ok((taken, None)) => Ok((taken, None)),
                Err(stop) => Err(stop),
            };
            let found = match found {
                Ok(((mut taken, kind, types), or)) => {
                    let kind = self.table.builtin(kind.builtin());
                    // What is withheld stays so, whatever the code does.
                    if let Some(at) = own.parts.kind
                        && (!own.parts.is_late || self.is_open(at))
                    {
                        self.decide(at, kind);
                    }
                    // Most often it takes the same in both cases.
                    match or.filter(|(_, (_, _, other))| *other != types) {
                        Some((gap, (other, ..))) => {
                            self.withhold(own.parts.captures, &gap);
                            taken.or = Some((gap, other.places));
                        }
                        None => {
                            let types = self.table.tuple(types);
                            self.decide(own.parts.captures, types);
                        }
                    }
                    Ok(taken)
                }
                Err(Stop::Gap(gap)) => {
                    let all = own.parts.kind.iter().chain([&own.parts.captures]);
                    all.for_each(|own| self.withhold(*own, &gap));
                    Err(gap)
                }
                Err(Stop::Fault(fault)) => return Err(fault),
            };
            done.insert(own.id, found);
        }
        self.settle()
    }

    /// Whether a type has a trait of `std`, or why that is not known.
    fn has(
        &mut self,
        site: &CodeSite<'a>,
        (ty, of_trait): (TyAt, &str),
        (args, vars): (Vec<Arg>, &[VarKind]),
    ) -> Found<Result<bool, TypeGap>> {
        if self.is_unknown(ty) {
            return Ok(Err(self.gap_of(ty)));
        }
        let goal = self.impls.goal_of_std(self.tree(ty), of_trait, args);
        Ok(match self.impls.ask(site, &goal, vars)?.holds {
            Holds::Yes => Ok(true),
            Holds::No => Ok(false),
            Holds::Maybe { doubts, .. } => Err(self.gap_from(&doubts)),
        })
    }

    /// The first of the three traits that the type has, for so many arguments.
    pub(super) fn called_as(
        &mut self,
        site: &CodeSite<'a>,
        ty: TyAt,
        count: usize,
    ) -> Found<Result<Option<CallKind>, TypeGap>> {
        let args = (0..count as u32).map(Ty::Var).collect();
        let args = vec![Arg::Type(Ty::Tuple(args))];
        let vars = vec![VarKind::Any; count];
        for (kind, of_trait) in [
            (CallKind::Fn, "ops::Fn"),
            (CallKind::FnMut, "ops::FnMut"),
            (CallKind::FnOnce, "ops::FnOnce"),
        ] {
            match self.has(site, (ty, of_trait), (args.clone(), &vars))? {
                Ok(true) => return Ok(Ok(Some(kind))),
                Ok(false) => {}
                Err(gap) => return Ok(Err(gap)),
            }
        }
        Ok(Ok(None))
    }

    /// Whether a `ref mut` is in it, so that the value is changed through it.
    pub(super) fn has_ref_mut(&self, id: PatId) -> bool {
        let code = self.code;
        match &code[id] {
            Pat::Bind { local, inner, .. } => {
                let own = &code[*local];
                own.is_ref && own.is_mut || inner.is_some_and(|inner| self.has_ref_mut(inner))
            }
            Pat::TupleStruct(_, parts) | Pat::Tuple(parts) | Pat::Slice(parts) | Pat::Or(parts) => {
                parts.iter().any(|part| self.has_ref_mut(*part))
            }
            Pat::Struct(_, parts) => parts.iter().any(|(_, part)| self.has_ref_mut(*part)),
            Pat::Ref(inner) | Pat::Typed(inner, _) => self.has_ref_mut(*inner),
            Pat::Macro(call) => match code[*call].made {
                Expanded::Pat(made) => self.has_ref_mut(made),
                _ => false,
            },
            Pat::Path(_) | Pat::Value(_) | Pat::Range { .. } | Pat::Wild | Pat::Rest => false,
            Pat::Unread => false,
        }
    }
}

impl<'a> Typing<'_, 'a, '_> {
    /// Whether a method takes its receiver of type `of` as the `&` or `&mut` that it is after the steps `by`. It gets a new
    /// reference then, `&*x` or `&mut *x` (`pick_by_value_method`).
    pub(super) fn taken_reference(
        &mut self,
        site: &CodeSite<'a>,
        of: TyAt,
        by: &[Adjust],
    ) -> Found<Option<bool>> {
        if by.iter().any(|by| *by != Adjust::Deref) {
            return Ok(None);
        }
        if by.is_empty() {
            return Ok(match self.kind(of) {
                Kind::Reference(is_mutable) => Some(is_mutable),
                _ => None,
            });
        }
        let steps = match self.impls.steps(site, &self.tree(of))? {
            Answer::All(steps) => steps,
            Answer::AtLeast(some) => some.found,
        };
        Ok(match steps.get(by.len()) {
            Some(Ty::Reference(is_mutable, _)) => Some(*is_mutable),
            _ => None,
        })
    }
}

struct Walk<'t, 'w, 'a, 'g> {
    typing: &'t mut Typing<'w, 'a, 'g>,
    own: &'t Taking<'a>,
    done: &'t AllTaken,
    /// The number of each call in `Typing::calls`.
    calls: &'t HashMap<MethodCallId, usize>,
    is_precise: bool,
    /// What is taken for the answer where it is not known whether two lifetimes are the same.
    is_same: bool,
    /// Why that was not known somewhere.
    unsure: Option<TypeGap>,
    uses: Vec<(Place, Use)>,
    names: Vec<LocalId>,
}

/// What a closure takes, how it can be called, and the types of what it takes.
type ReadTaken = (Taken, CallKind, Vec<TyAt>);

impl Walk<'_, '_, '_, '_> {
    /// What the closure takes, how it can be called, and the types of what it takes (`analyze_closure`).
    fn read(mut self) -> Seen<(ReadTaken, Option<TypeGap>)> {
        let is_move = match &self.typing.code[self.own.id] {
            Expr::Closure(own) => {
                // The values of the parameters are made by the call, so their patterns take nothing from around.
                self.consume_expr(own.body)?;
                own.is_move
            }
            Expr::Block(BlockKind::Async { is_move }, block) => {
                self.walk_block(*block)?;
                *is_move
            }
            _ => unreachable!("only these take something"),
        };
        let mut kind = CallKind::Fn;
        let mut found = Vec::new();
        for (place, of) in std::mem::take(&mut self.uses) {
            let (place, of) = self.restrict_capture_precision(place, of)?;
            let (place, of) = self.truncate_for_optimization(place, of);
            kind = kind.max(match of {
                Use::Read => CallKind::Fn,
                Use::ChangeBehind | Use::Change => CallKind::FnMut,
                Use::Move => CallKind::FnOnce,
            });
            let (mut place, mut of) = (place, of);
            if (is_move || of == Use::Move)
                && let Some(at) = place.first_deref()
            {
                self.truncate(&mut place, &mut of, at);
            }
            if is_move {
                of = Use::Move;
            }
            found.push(self.restrict_for_drop(place, of)?);
        }
        if !self.is_precise {
            let of = match is_move {
                true => Use::Move,
                false => Use::Read,
            };
            for local in self.names.clone() {
                let ty = self.typing.local(local);
                let steps = Vec::new();
                found.push((Place { local, steps, ty }, of));
            }
        }
        let places = self.min_captures(found)?;
        let types = places.iter().map(|(place, of)| match of {
            Use::Move => place.ty,
            of => self.typing.table.reference(*of != Use::Read, place.ty),
        });
        let types = types.collect();
        let taken = Taken {
            places,
            or: None,
            names: self.names,
        };
        Ok(((taken, kind, types), self.unsure))
    }

    // ---- Which places are taken (`upvar.rs`) ----

    fn truncate(&self, place: &mut Place, of: &mut Use, len: usize) {
        let Some((_, ty)) = place.steps.get(len) else {
            return;
        };
        let ty = *ty;
        let is_unique = |(step, ty): &(Step, TyAt)| {
            *step == Step::Deref && self.typing.kind(*ty) == Kind::Reference(true)
        };
        if *of == Use::Change && place.steps[len..].iter().any(is_unique) {
            *of = Use::ChangeBehind;
        }
        place.steps.truncate(len);
        place.ty = ty;
    }

    /// Nothing behind a raw pointer or in a union is taken alone, as that would need `unsafe`, and no element of an array.
    fn restrict_capture_precision(&mut self, place: Place, of: Use) -> Seen<(Place, Use)> {
        let (mut place, mut of) = (place, of);
        for at in 0..place.steps.len() {
            let (step, ty) = place.steps[at].clone();
            let is_whole = match step {
                Step::Index => true,
                Step::Deref => matches!(self.typing.kind(ty), Kind::Pointer(_)),
                Step::Field(_) => self.place_kind(ty)? == Some(PlaceKind::Union),
            };
            if is_whole {
                self.truncate(&mut place, &mut of, at);
                break;
            }
        }
        Ok((place, of))
    }

    /// What is behind a `&` is as easily taken whole.
    fn truncate_for_optimization(&self, place: Place, of: Use) -> (Place, Use) {
        let (mut place, mut of) = (place, of);
        let mut steps = place.steps.iter();
        if let Some(at) = steps.rposition(|(step, _)| *step == Step::Deref)
            && self.typing.kind(place.steps[at].1) == Kind::Reference(false)
        {
            self.truncate(&mut place, &mut of, at + 1);
        }
        (place, of)
    }

    /// Nothing can be moved out of a value with a `Drop`.
    fn restrict_for_drop(&mut self, place: Place, of: Use) -> Seen<(Place, Use)> {
        let (mut place, mut of) = (place, of);
        if of != Use::Move || place.steps.is_empty() || self.is_copy(place.ty)? {
            return Ok((place, of));
        }
        for at in 0..place.steps.len() {
            let ty = place.steps[at].1;
            if matches!(self.typing.kind(ty), Kind::Item(_)) && self.has(ty, "ops::Drop")? {
                self.truncate(&mut place, &mut of, at);
                break;
            }
        }
        Ok((place, of))
    }

    /// No place is taken beside a part of it (`compute_min_captures`).
    fn min_captures(&mut self, found: Vec<(Place, Use)>) -> Seen<Vec<(Place, Use)>> {
        let mut all: Vec<(LocalId, Vec<(Place, Use)>)> = Vec::new();
        for (mut place, mut of) in found {
            let at = all.iter().position(|(local, _)| *local == place.local);
            let at = at.unwrap_or_else(|| {
                all.push((place.local, Vec::new()));
                all.len() - 1
            });
            let own = &mut all[at].1;
            let (parts, others): (Vec<_>, Vec<_>) = std::mem::take(own)
                .into_iter()
                .partition(|(other, _)| place.has(other));
            *own = others;
            for (mut part, mut of_part) in parts {
                self.truncate(&mut part, &mut of_part, place.steps.len());
                of = of.max(of_part);
            }
            match own.iter_mut().find(|(other, _)| other.has(&place)) {
                Some((around, of_around)) => {
                    self.truncate(&mut place, &mut of, around.steps.len());
                    *of_around = of.max(*of_around);
                }
                None => own.push((place, of)),
            }
        }
        let mut places = Vec::new();
        for (_, own) in all {
            places.extend(self.in_order(own)?);
        }
        Ok(places)
    }

    /// The parts of one variable in the order of the fields, which is that of their drops.
    fn in_order(&mut self, own: Vec<(Place, Use)>) -> Seen<Vec<(Place, Use)>> {
        if own.len() < 2 {
            return Ok(own);
        }
        let mut numbered = Vec::new();
        for (place, of) in own {
            let mut numbers = Vec::new();
            for (step, ty) in &place.steps {
                if let Step::Field(name) = step {
                    numbers.push(self.number_of_field(*ty, name)?);
                }
            }
            numbered.push((numbers, (place, of)));
        }
        numbered.sort_by(|(a, _), (b, _)| a.cmp(b));
        Ok(numbered.into_iter().map(|(_, own)| own).collect())
    }

    fn number_of_field(&mut self, ty: TyAt, name: &str) -> Seen<usize> {
        if let Ok(number) = name.parse() {
            return Ok(number);
        }
        let tree = self.typing.tree(ty);
        let fields = match self.typing.impls.fields_of(&tree, None)? {
            Some(Answer::All(fields)) => fields,
            _ => return Err(Stop::Gap(TypeGap::Package)),
        };
        let mut fields = fields.iter();
        let number = fields.position(|(own, _)| own.as_deref() == Some(name));
        number.ok_or(Stop::Gap(TypeGap::Missed))
    }

    // ---- Questions about types ----

    fn place_kind(&mut self, ty: TyAt) -> Seen<Option<PlaceKind>> {
        let Kind::Item(_) = self.typing.kind(ty) else {
            return Ok(None);
        };
        let tree = self.typing.tree(ty);
        match self.typing.impls.place_kind(&tree)? {
            Some(kind) => Ok(Some(kind)),
            None => Err(Stop::Gap(TypeGap::Package)),
        }
    }

    fn is_copy(&mut self, ty: TyAt) -> Seen<bool> {
        match self.typing.kind(ty) {
            Kind::Reference(is_mut) => Ok(!is_mut),
            Kind::Pointer(_) | Kind::Never => Ok(true),
            Kind::Builtin(name) => Ok(name != "str"),
            _ => self.has(ty, "marker::Copy"),
        }
    }

    fn has(&mut self, ty: TyAt, of_trait: &str) -> Seen<bool> {
        let site = &self.own.site;
        let has = self.typing.has(site, (ty, of_trait), (Vec::new(), &[]))?;
        has.map_err(Stop::Gap)
    }

    // ---- What an expression is as a place (`cat_expr`) ----

    /// Goes through a `&`, a pointer or a `Box`. `false` for every other type: there `*` is a call.
    fn deref(&mut self, place: &mut Place) -> Seen<bool> {
        let inner = match self.typing.kind(place.ty) {
            Kind::Reference(_) | Kind::Pointer(_) => self.typing.inner(place.ty),
            Kind::Unknown(_) => return Err(Stop::Gap(self.typing.gap_of(place.ty))),
            _ if self.place_kind(place.ty)? == Some(PlaceKind::Box) => self.typing.inner(place.ty),
            _ => return Ok(false),
        };
        place.push(Step::Deref, inner);
        Ok(true)
    }

    /// The place that `id` is, if it starts at a name from around the closure.
    fn cat_unadjusted(&mut self, id: ExprId) -> Seen<Option<Place>> {
        let code = self.typing.code;
        Ok(match &code[id] {
            Expr::Path(path) => match self.typing.meant.locals.get(path) {
                Some(local) if !self.own.inside.contains(local) => Some(Place {
                    local: *local,
                    steps: Vec::new(),
                    ty: self.typing.local(*local),
                }),
                Some(_) => None,
                None => match self.maybe_around(*path) {
                    Some(gap) => return Err(Stop::Gap(gap)),
                    None => None,
                },
            },
            Expr::Field { of, name } => {
                let Some(mut place) = self.cat_expr(*of)? else {
                    return Ok(None);
                };
                let ty = self.type_of(id);
                place.push(Step::Field(code.text(*name).to_string()), ty);
                Some(place)
            }
            Expr::Operator(own) => match code[*own].kind {
                OperatorKind::Deref => {
                    let Some(mut place) = self.cat_unadjusted(code[*own].of)? else {
                        return Ok(None);
                    };
                    self.deref(&mut place)?.then_some(place)
                }
                OperatorKind::Index => {
                    let Some(mut place) = self.cat_unadjusted(code[*own].of)? else {
                        return Ok(None);
                    };
                    let by = self.before_index(*own)?;
                    let is_call = by.contains(&Adjust::Reference { is_mutable: false });
                    for _ in by {
                        if is_call || !self.deref(&mut place)? {
                            return Ok(None);
                        }
                    }
                    let ty = self.type_of(id);
                    place.push(Step::Index, ty);
                    Some(place)
                }
                _ => None,
            },
            Expr::Macro(call) => match code[*call].made {
                Expanded::Expr(made) => self.cat_expr(made)?,
                _ => None,
            },
            _ => None,
        })
    }

    /// Why it is not known whether a name is one from around the closure: `lamp` below `use other::*` can come from there.
    fn maybe_around(&self, id: PathId) -> Option<TypeGap> {
        let code = self.typing.code;
        let path = &code[id];
        let (PathStart::Names(Front::Nothing), [name]) = (path.start, &path.names[..]) else {
            return None;
        };
        let gap = match self.typing.meant.values.get(&id) {
            Some(Ok(_)) => return None,
            Some(Err(gap)) => gap.clone(),
            None => TypeGap::Missed,
        };
        let text = code.text(*name);
        let mut around = code.locals.iter();
        let is_around = around
            .any(|(own, local)| code.text(local.name) == text && !self.own.inside.contains(&own));
        is_around.then_some(gap)
    }

    fn cat_expr(&mut self, id: ExprId) -> Seen<Option<Place>> {
        let Some(mut place) = self.cat_unadjusted(id)? else {
            return Ok(None);
        };
        for by in self.adjustments(id, &place)? {
            if by != Adjust::Deref || !self.deref(&mut place)? {
                return Ok(None);
            }
        }
        Ok(Some(place))
    }

    fn type_of(&mut self, id: ExprId) -> TyAt {
        match self.typing.exprs[self.typing.code.number_of(id)] {
            Some(ty) => ty,
            None => self.typing.hole(TypeGap::Missed),
        }
    }

    /// What happens to the value of `id`, which is `place`, where it stands.
    fn adjustments(&mut self, id: ExprId, place: &Place) -> Seen<Vec<Adjust>> {
        match self.typing.turned.get(&id) {
            None | Some(Turned::Whole(_)) => Ok(Vec::new()),
            Some(Turned::By(by)) => Ok(by.clone()),
            Some(Turned::To(to)) => {
                let to = *to;
                match self.is_unchanged(id, place, to)? {
                    true => Ok(Vec::new()),
                    false => self.converted_to(place.ty, to),
                }
            }
            Some(Turned::Unclear(gap)) => match self.typing.kind(place.ty) {
                Kind::Reference(_) | Kind::Unknown(_) => Err(Stop::Gap(gap.clone())),
                _ if self.typing.is_outside(place.ty) => Err(Stop::Gap(gap.clone())),
                // It is moved or copied, whatever it becomes.
                _ => Ok(Vec::new()),
            },
            Some(Turned::Again(gap)) => Err(Stop::Gap(gap.clone())),
            Some(Turned::Steps(gap)) => {
                let gap = gap.clone();
                match self.typing.has_deref(place.ty)? {
                    true => Err(Stop::Gap(gap)),
                    false => Ok(Vec::new()),
                }
            }
        }
    }

    /// Whether `place` is a `&T` that goes to a `&T` with the same lifetime. Then it is used as it is.
    fn is_unchanged(&mut self, id: ExprId, place: &Place, to: TyAt) -> Seen<bool> {
        let (from, to) = (self.typing.deep(place.ty), self.typing.deep(to));
        if from != to || self.typing.kind(from) != Kind::Reference(false) {
            return Ok(false);
        }
        let wanted = self.typing.life_wanted(id)?;
        let own = match place.steps.last() {
            None => self.typing.life_of_local(place.local),
            Some((Step::Field(name), of)) => self.typing.life_of_part(*of, name)?,
            Some((Step::Deref | Step::Index, _)) => Life::Unknown,
        };
        let is_same = match wanted.is_same(own) {
            Some(true) => {
                let inner = self.typing.inner(from);
                let inner = self.typing.tree(inner);
                // Those behind the `&` count too.
                (!self.typing.impls.can_have_lifetime(&inner)?).then_some(true)
            }
            is_same => is_same,
        };
        Ok(is_same.unwrap_or_else(|| {
            self.unsure.get_or_insert(TypeGap::Lifetime);
            self.is_same
        }))
    }

    /// `&mut T` to `&mut T` or `&U` is a new reference to `*x` (`coerce_to_ref`).
    fn converted_to(&mut self, from: TyAt, to: TyAt) -> Seen<Vec<Adjust>> {
        if self.typing.can_be_alias(from, to) {
            return Err(Stop::Gap(TypeGap::Package));
        }
        let is_mutable = match (self.typing.kind(from), self.typing.kind(to)) {
            (Kind::Reference(_), Kind::Reference(is_mut) | Kind::Pointer(is_mut)) => is_mut,
            (Kind::Reference(_), Kind::Unknown(_)) => {
                return Err(Stop::Gap(self.typing.gap_of(to)));
            }
            // A `Box<Lamp>` that becomes a `Box<dyn Shape>` is moved.
            _ => return Ok(Vec::new()),
        };
        let (own, wanted) = (self.typing.inner(from), self.typing.inner(to));
        let (own, wanted) = (self.typing.deep(own), self.typing.deep(wanted));
        let mut count = 1;
        // `[u8; 2]` to `[u8]` is no `*`.
        let is_slice = matches!(
            (self.typing.kind(own), self.typing.kind(wanted)),
            (Kind::Array, Kind::Slice)
        );
        if own != wanted && !is_slice {
            let open = [own, wanted].map(|ty| (ty, self.typing.unknowns_in(ty)));
            let tree = self.typing.tree(own);
            let wanted = self.typing.tree(wanted);
            let steps = self.typing.impls.steps(&self.own.site, &tree)?;
            let (steps, gaps) = match &steps {
                Answer::All(steps) => (steps, &[][..]),
                Answer::AtLeast(some) => (&some.found, some.gaps()),
            };
            count += match steps.iter().position(|step| *step == wanted) {
                Some(at) => at,
                // A step that is not known can be the one, or one of which only a part is.
                None if !gaps.is_empty() => {
                    return Err(Stop::Gap(self.typing.gap_from(gaps)));
                }
                None => match open.iter().find(|(_, open)| !open.is_empty()) {
                    Some((ty, _)) => return Err(Stop::Gap(self.typing.gap_of_part(*ty))),
                    // `Lamp` to `dyn Shape`, which is no `*` either.
                    None => 0,
                },
            };
        }
        let mut by = vec![Adjust::Deref; count];
        by.push(Adjust::Reference { is_mutable });
        Ok(by)
    }

    /// What is done to `x` in `x[i]`. With a reference it is a call, and else a place in an array or slice.
    fn before_index(&mut self, id: OperatorId) -> Seen<Vec<Adjust>> {
        let code = self.typing.code;
        let (of, at) = (code[id].of, code[id].other);
        let Some(at) = at else {
            return Err(Stop::Gap(TypeGap::Missed));
        };
        let (of, at) = (self.type_of(of), self.type_of(at));
        for ty in [of, at] {
            if self.typing.is_unknown(ty) {
                return Err(Stop::Gap(self.typing.gap_of(ty)));
            }
        }
        let (of, at) = (self.typing.tree(of), self.typing.tree(at));
        let site = &self.own.site;
        let step = match self.typing.impls.index_step(site, &of, (&at, &[]))? {
            Ok(step) => step,
            Err(doubts) => return Err(Stop::Gap(self.typing.gap_from(&doubts))),
        };
        let steps = match self.typing.impls.steps(site, &of)? {
            Answer::All(steps) => steps,
            Answer::AtLeast(some) => some.found,
        };
        let count = steps.iter().position(|own| *own == step);
        let mut by = vec![Adjust::Deref; count.ok_or(Stop::Gap(TypeGap::Missed))?];
        let is_place = matches!(step, Ty::Array(..) | Ty::Slice(_));
        if !is_place || at != Ty::Builtin("usize") {
            by.push(Adjust::Reference { is_mutable: false });
        }
        Ok(by)
    }

    // ---- What is done with each place (`ExprUseVisitor`) ----

    fn borrow(&mut self, place: Place, of: Use) -> Seen<()> {
        let (mut place, mut of) = (place, of);
        for at in 0..place.steps.len() {
            let (step, ty) = place.steps[at].clone();
            if matches!(step, Step::Field(_)) && self.place_kind(ty)? == Some(PlaceKind::Packed) {
                self.truncate(&mut place, &mut of, at);
                break;
            }
        }
        let is_raw = |(step, ty): &(Step, TyAt)| {
            *step == Step::Deref && matches!(self.typing.kind(*ty), Kind::Pointer(_))
        };
        if place.steps.iter().any(is_raw) {
            of = Use::Read;
        }
        self.uses.push((place, of));
        Ok(())
    }

    fn consume_or_copy(&mut self, place: Place) -> Seen<()> {
        match self.is_copy(place.ty)? {
            true => self.borrow(place, Use::Read),
            false => {
                self.uses.push((place, Use::Move));
                Ok(())
            }
        }
    }

    fn consume_expr(&mut self, id: ExprId) -> Seen<()> {
        if let Some(place) = self.cat_expr(id)? {
            self.consume_or_copy(place)?;
        }
        self.walk_expr(id, false)
    }

    fn consume_exprs(&mut self, ids: &[ExprId]) -> Seen<()> {
        ids.iter().try_for_each(|id| self.consume_expr(*id))
    }

    fn borrow_expr(&mut self, id: ExprId, of: Use) -> Seen<()> {
        if let Some(place) = self.cat_expr(id)? {
            self.borrow(place, of)?;
        }
        self.walk_expr(id, of == Use::Change)
    }

    /// `is_changed`: the place is, so each `*` in it that is a call is one of `deref_mut`.
    fn walk_adjustment(&mut self, id: ExprId, by: &[Adjust], is_changed: bool) -> Seen<()> {
        let Some(mut place) = self.cat_unadjusted(id)? else {
            return Ok(());
        };
        for by in by {
            match by {
                Adjust::Deref => {
                    if !self.deref(&mut place)? {
                        return self.borrow(place, Use::borrow(is_changed));
                    }
                }
                Adjust::Reference { is_mutable } => {
                    return self.borrow(place, Use::borrow(*is_mutable || is_changed));
                }
                // `[T; 2]` is taken as a slice after the `&`, so the place is the array.
                Adjust::Slice => {}
            }
        }
        Ok(())
    }

    fn walk_expr(&mut self, id: ExprId, is_changed: bool) -> Seen<()> {
        let code = self.typing.code;
        let mut is_changed = is_changed;
        if let Some(place) = self.cat_unadjusted(id)? {
            let by = self.adjustments(id, &place)?;
            is_changed |= by.contains(&Adjust::Reference { is_mutable: true });
            self.walk_adjustment(id, &by, is_changed)?;
        }
        match &code[id] {
            Expr::Path(path) => {
                if let Some(local) = self.typing.meant.locals.get(path)
                    && !self.own.inside.contains(local)
                    && !self.names.contains(local)
                {
                    self.names.push(*local);
                }
                Ok(())
            }
            Expr::Literal(_) | Expr::Continue { .. } | Expr::Underscore => Ok(()),
            Expr::Block(kind, block) => match kind {
                BlockKind::Plain | BlockKind::Unsafe | BlockKind::Labeled(_) => {
                    self.walk_block(*block)
                }
                BlockKind::Const => Ok(()),
                BlockKind::Async { .. } => self.walk_captures(id),
                BlockKind::Try => Err(Stop::Gap(TypeGap::Async)),
            },
            Expr::If {
                condition,
                then,
                other,
            } => {
                self.consume_exprs(&[*condition, *then])?;
                self.consume_exprs(other.as_slice())
            }
            Expr::Let { pat, value } => self.walk_local(*value, *pat),
            Expr::Loop { body, .. } => self.consume_expr(*body),
            Expr::While {
                condition, body, ..
            } => self.consume_exprs(&[*condition, *body]),
            Expr::For(own) => self.consume_exprs(&[code[*own].over, code[*own].body]),
            Expr::Match { of, arms } => {
                let place = self.cat_expr(*of)?;
                let mut pats = arms.iter().map(|arm| arm.pat);
                let is_changed = pats.any(|pat| self.typing.has_ref_mut(pat));
                self.walk_expr(*of, is_changed)?;
                for arm in arms {
                    if let Some(place) = &place {
                        self.walk_pat(
                            place.clone(),
                            arm.pat,
                            super::Taken::Moved,
                            arm.guard.is_some(),
                        )?;
                    }
                    self.consume_exprs(arm.guard.as_slice())?;
                    self.consume_expr(arm.body)?;
                }
                Ok(())
            }
            Expr::Call(call) => {
                let call = &code[*call];
                self.walk_callee(call.callee, call.args.len())?;
                self.consume_exprs(&call.args)
            }
            Expr::MethodCall(call) => {
                self.walk_receiver(*call)?;
                self.consume_exprs(&code[*call].args)
            }
            Expr::Operator(own) => {
                let (kind, of, other) = (code[*own].kind, code[*own].of, code[*own].other);
                match kind {
                    OperatorKind::Deref => {
                        if let Some(mut place) = self.cat_expr(of)?
                            && !self.deref(&mut place)?
                        {
                            self.borrow(place, Use::borrow(is_changed))?;
                        }
                        self.walk_expr(of, is_changed)
                    }
                    OperatorKind::Index => {
                        if self.cat_unadjusted(of)?.is_some() {
                            let by = self.before_index(*own)?;
                            self.walk_adjustment(of, &by, is_changed)?;
                        }
                        self.walk_expr(of, is_changed)?;
                        self.consume_exprs(other.as_slice())
                    }
                    OperatorKind::Not
                    | OperatorKind::Neg
                    | OperatorKind::Try
                    | OperatorKind::Await
                    | OperatorKind::Math(_) => {
                        self.consume_expr(of)?;
                        self.consume_exprs(other.as_slice())
                    }
                    OperatorKind::MathAssign(_) => {
                        self.borrow_expr(of, Use::Change)?;
                        self.consume_exprs(other.as_slice())
                    }
                    OperatorKind::Equal(_) | OperatorKind::Order(_) => {
                        self.borrow_expr(of, Use::Read)?;
                        match other {
                            Some(other) => self.borrow_expr(other, Use::Read),
                            None => Ok(()),
                        }
                    }
                }
            }
            Expr::Lazy(_, left, right) => self.consume_exprs(&[*left, *right]),
            Expr::Struct { fields, rest, .. } => {
                for (_, value) in fields {
                    self.consume_expr(*value)?;
                }
                match rest {
                    Some(rest) => self.walk_rest(*rest, fields),
                    None => Ok(()),
                }
            }
            Expr::Field { of, .. } => self.walk_expr(*of, is_changed),
            Expr::Ref { is_mut, of, .. } => self.borrow_expr(*of, Use::borrow(*is_mut)),
            Expr::Assign { to, value } => {
                if self.typing.is_taken_apart(*to) {
                    return self.walk_taken_apart(*to, *value);
                }
                self.borrow_expr(*to, Use::Change)?;
                self.consume_expr(*value)
            }
            Expr::Cast { of, .. } => self.consume_expr(*of),
            Expr::Closure(_) => self.walk_captures(id),
            Expr::Tuple(parts) | Expr::Array(parts) => self.consume_exprs(parts),
            Expr::Repeat { value, .. } => self.consume_expr(*value),
            Expr::Range { start, end, .. } => {
                self.consume_exprs(start.as_slice())?;
                self.consume_exprs(end.as_slice())
            }
            Expr::Return(value) | Expr::Break { value, .. } => self.consume_exprs(value.as_slice()),
            Expr::Macro(call) => match code[*call].made {
                Expanded::Expr(made) => self.walk_expr(made, is_changed),
                Expanded::Not(why) => Err(Stop::Gap(TypeGap::Macro(why))),
                Expanded::Pat(_) | Expanded::Type(_) | Expanded::Statements => Ok(()),
            },
            Expr::Yield(_) | Expr::Unread => Err(Stop::Gap(TypeGap::Unread)),
        }
    }

    fn walk_block(&mut self, id: BlockId) -> Seen<()> {
        let code = self.typing.code;
        for statement in &code[id].statements {
            match statement {
                Statement::Let {
                    pat, value, other, ..
                } => {
                    if let Some(value) = value {
                        self.walk_local(*value, *pat)?;
                    }
                    self.consume_exprs(other.as_slice())?;
                }
                Statement::Expr { code, .. } => self.consume_expr(*code)?,
                Statement::Macro(_) => {}
            }
        }
        Ok(())
    }

    fn walk_local(&mut self, value: ExprId, pat: PatId) -> Seen<()> {
        let is_changed = self.typing.has_ref_mut(pat);
        self.walk_expr(value, is_changed)?;
        match self.cat_expr(value)? {
            Some(place) => self.walk_pat(place, pat, super::Taken::Moved, false),
            None => Ok(()),
        }
    }

    /// `(a, b) = value`
    fn walk_taken_apart(&mut self, to: ExprId, value: ExprId) -> Seen<()> {
        if self.cat_expr(value)?.is_some() {
            // Each part is moved or copied alone.
            return Err(Stop::Gap(TypeGap::Captures));
        }
        self.walk_expr(value, false)?;
        self.walk_targets(to)
    }

    fn walk_targets(&mut self, to: ExprId) -> Seen<()> {
        let code = self.typing.code;
        if !self.typing.is_taken_apart(to) {
            return match &code[to] {
                // `..`
                Expr::Range { .. } => Ok(()),
                _ => self.borrow_expr(to, Use::Change),
            };
        }
        match &code[to] {
            Expr::Tuple(parts) | Expr::Array(parts) => {
                parts.iter().try_for_each(|part| self.walk_targets(*part))
            }
            Expr::Struct { fields, .. } => {
                let mut fields = fields.iter();
                fields.try_for_each(|(_, part)| self.walk_targets(*part))
            }
            Expr::Call(call) => {
                let mut args = code[*call].args.iter();
                args.try_for_each(|part| self.walk_targets(*part))
            }
            Expr::Macro(call) => match code[*call].made {
                Expanded::Expr(made) => self.walk_targets(made),
                _ => Ok(()),
            },
            _ => Ok(()),
        }
    }

    /// `Lamp { bulb, ..rest }` takes the other fields of `rest`.
    fn walk_rest(&mut self, rest: ExprId, fields: &[(Name, ExprId)]) -> Seen<()> {
        let Some(place) = self.cat_expr(rest)? else {
            return self.walk_expr(rest, false);
        };
        let code = self.typing.code;
        let tree = self.typing.tree(place.ty);
        let all = match self.typing.impls.fields_of(&tree, None)? {
            Some(Answer::All(all)) => all,
            _ => return Err(Stop::Gap(TypeGap::Package)),
        };
        for (at, (name, ty)) in all.into_iter().enumerate() {
            let name = name.unwrap_or_else(|| at.to_string());
            if fields.iter().any(|(own, _)| code.text(*own) == name) {
                continue;
            }
            let ty = self.typing.take(&ty, &TypeGap::Written);
            let mut part = place.clone();
            part.push(Step::Field(name), ty);
            self.consume_or_copy(part)?;
        }
        self.walk_expr(rest, false)
    }

    /// `x` in `x.name()`.
    fn walk_receiver(&mut self, id: MethodCallId) -> Seen<()> {
        let of = self.typing.code[id].of;
        let (mut place, is_own) = match (self.cat_unadjusted(of)?, self.start_of(of)) {
            (Some(place), _) => (place, true),
            // `all[0].push(1)`, where `all[0]` is a call: whether it is one of `index_mut` is up to `push`.
            (None, Some(local)) => {
                let (steps, ty) = (Vec::new(), self.type_of(of));
                (Place { local, steps, ty }, false)
            }
            (None, None) => return self.walk_expr(of, false),
        };
        let asked = &self.typing.calls[self.calls[&id]];
        let (site, of_call) = (asked.site.clone(), asked.of);
        // This is before the calls are asked again: that waits for what closures take.
        let found = match asked.found.clone() {
            Answer::All(found) => found,
            Answer::AtLeast(_) => match self.typing.asked_again(id, &site, of_call)? {
                Answer::All(found) => found,
                Answer::AtLeast(some) => {
                    return Err(Stop::Gap(self.typing.gap_from(some.gaps())));
                }
            },
        };
        let Some(method) = found.meant() else {
            return Err(Stop::Gap(TypeGap::of(&found)));
        };
        let mut by = method.by.clone();
        let ty = self.type_of(of);
        if let Some(is_mutable) = self.typing.taken_reference(&self.own.site, ty, &by)? {
            by.extend([Adjust::Deref, Adjust::Reference { is_mutable }]);
        } else if is_own && by.iter().all(|by| *by == Adjust::Deref) {
            let mut is_place = true;
            for _ in &by {
                is_place = is_place && self.deref(&mut place)?;
            }
            if is_place {
                self.consume_or_copy(place)?;
            }
        }
        let is_changed = by.contains(&Adjust::Reference { is_mutable: true });
        if is_own {
            self.walk_adjustment(of, &by, is_changed)?;
        }
        self.walk_expr(of, is_changed)
    }

    /// `all` of `all[0].name`, if it is a name from around the closure.
    fn start_of(&self, id: ExprId) -> Option<LocalId> {
        let code = self.typing.code;
        match &code[id] {
            Expr::Path(path) => {
                let local = self.typing.meant.locals.get(path)?;
                (!self.own.inside.contains(local)).then_some(*local)
            }
            Expr::Field { of, .. } => self.start_of(*of),
            Expr::Operator(own) => match code[*own].kind {
                OperatorKind::Deref | OperatorKind::Index => self.start_of(code[*own].of),
                _ => None,
            },
            Expr::Macro(call) => match code[*call].made {
                Expanded::Expr(made) => self.start_of(made),
                _ => None,
            },
            _ => None,
        }
    }

    /// `f` in `f()` (`try_overloaded_call_step`).
    fn walk_callee(&mut self, id: ExprId, args: usize) -> Seen<()> {
        let Some(mut place) = self.cat_unadjusted(id)? else {
            return self.walk_expr(id, false);
        };
        let mut count = 0;
        loop {
            let kind = self.typing.kind(place.ty);
            let is_function = match kind {
                Kind::Code(own) => matches!(own.of, CodeOf::Function { .. }),
                Kind::Other(rest) => {
                    matches!(self.typing.table.rest(rest), Ty::Function { .. })
                }
                _ => false,
            };
            if is_function {
                self.consume_or_copy(place)?;
                break;
            }
            // `&F` has the trait too. But then a `&mut F` would need a `mut` before its name.
            if count > 0 || !matches!(kind, Kind::Reference(_)) {
                match self.called_as(place.ty, args)? {
                    Some(CallKind::FnOnce) => {
                        self.consume_or_copy(place)?;
                        break;
                    }
                    Some(kind) => {
                        self.borrow(place, Use::borrow(kind == CallKind::FnMut))?;
                        break;
                    }
                    None => {}
                }
            }
            if !self.deref(&mut place)? {
                // An `Rc<dyn Fn()>`
                self.borrow(place, Use::Read)?;
                break;
            }
            count += 1;
        }
        self.walk_expr(id, false)
    }

    fn called_as(&mut self, ty: TyAt, count: usize) -> Seen<Option<CallKind>> {
        let kind = self.typing.called_as(&self.own.site, ty, count)?;
        kind.map_err(Stop::Gap)
    }

    /// What a closure in this one takes from around both.
    fn walk_captures(&mut self, id: ExprId) -> Seen<()> {
        let taken = match self.done.get(&id) {
            Some(Ok(taken)) => taken,
            Some(Err(gap)) => return Err(Stop::Gap(gap.clone())),
            None => return Err(Stop::Gap(TypeGap::Closure)),
        };
        let is_around = |local: &LocalId| !self.own.inside.contains(local);
        let names = taken.names.iter().copied().filter(is_around);
        let names: Vec<_> = names.filter(|local| !self.names.contains(local)).collect();
        self.names.extend(names);
        let places = match &taken.or {
            Some((gap, places)) => {
                self.unsure.get_or_insert(gap.clone());
                match self.is_same {
                    true => places,
                    false => &taken.places,
                }
            }
            None => &taken.places,
        };
        for (place, of) in places {
            if self.own.inside.contains(&place.local) {
                continue;
            }
            match of {
                Use::Move => self.consume_or_copy(place.clone())?,
                of => self.borrow(place.clone(), *of)?,
            }
        }
        Ok(())
    }

    // ---- Patterns (`walk_pat`) ----

    /// Goes through each `&`, as a pattern does that is none. `is_text`: the last one stays, as `"a"` is a `&str`.
    fn peel(
        &mut self,
        place: &mut Place,
        taken: super::Taken,
        is_text: bool,
    ) -> Seen<super::Taken> {
        let mut taken = taken;
        while let Kind::Reference(is_mut) = self.typing.kind(place.ty) {
            let inner = self.typing.inner(place.ty);
            if is_text && !matches!(self.typing.kind(inner), Kind::Reference(_)) {
                break;
            }
            let was_mut = match taken {
                super::Taken::Moved => true,
                super::Taken::Borrowed { is_mut } => is_mut,
            };
            taken = super::Taken::Borrowed {
                is_mut: is_mut && was_mut,
            };
            self.deref(place)?;
        }
        match self.typing.is_unknown(place.ty) {
            true => Err(Stop::Gap(self.typing.gap_of(place.ty))),
            false => Ok(taken),
        }
    }

    /// Who takes an enum apart reads which variant it is.
    fn read_variant(&mut self, place: &Place) -> Seen<()> {
        match self.place_kind(place.ty)? {
            Some(PlaceKind::Variants) => self.borrow(place.clone(), Use::Read),
            _ => Ok(()),
        }
    }

    fn walk_pat(
        &mut self,
        place: Place,
        id: PatId,
        taken: super::Taken,
        has_guard: bool,
    ) -> Seen<()> {
        let code = self.typing.code;
        let mut place = place;
        match &code[id] {
            Pat::Bind { .. } if self.typing.meant.constants.contains(&id) => {
                self.walk_constant(place, taken)
            }
            Pat::Bind { local, inner, .. } => {
                let own = &code[*local];
                if has_guard {
                    self.borrow(place.clone(), Use::Read)?;
                }
                match taken {
                    _ if own.is_ref => self.borrow(place.clone(), Use::borrow(own.is_mut))?,
                    super::Taken::Borrowed { is_mut } if !own.is_mut => {
                        self.borrow(place.clone(), Use::borrow(is_mut))?;
                    }
                    super::Taken::Borrowed { .. } | super::Taken::Moved => {
                        self.consume_or_copy(place.clone())?;
                    }
                }
                match inner {
                    Some(inner) => self.walk_pat(place, *inner, taken, has_guard),
                    None => Ok(()),
                }
            }
            Pat::Path(_) => self.walk_constant(place, taken),
            Pat::TupleStruct(path, parts) => {
                let taken = self.peel(&mut place, taken, false)?;
                self.read_variant(&place)?;
                let fields = self.typing.fields_in(*path, place.ty)?;
                let types = fields.map(|fields| fields.into_iter().map(|(_, ty)| ty).collect());
                self.walk_parts(&place, parts, types, (taken, has_guard))
            }
            Pat::Struct(path, parts) => {
                let taken = self.peel(&mut place, taken, false)?;
                self.read_variant(&place)?;
                let fields = self.typing.fields_in(*path, place.ty)?;
                for (name, part) in parts {
                    let name = code.text(*name);
                    let ty = self.typing.field_of(&fields, name);
                    let mut own = place.clone();
                    own.push(Step::Field(name.to_string()), ty);
                    self.walk_pat(own, *part, taken, has_guard)?;
                }
                Ok(())
            }
            Pat::Tuple(parts) => {
                let taken = self.peel(&mut place, taken, false)?;
                let has_rest = parts.iter().any(|part| matches!(code[*part], Pat::Rest));
                let types = self.typing.types_of_tuple(place.ty, parts.len(), has_rest);
                self.walk_parts(&place, parts, types, (taken, has_guard))
            }
            Pat::Slice(parts) => {
                let taken = self.peel(&mut place, taken, false)?;
                let is_all = matches!(parts[..], [part] if matches!(code[part], Pat::Rest));
                if !is_all && self.typing.kind(place.ty) != Kind::Array {
                    self.borrow(place.clone(), Use::Read)?;
                }
                for part in parts {
                    // Whatever the element is, all of the array is taken. Its type says whether it is moved.
                    let ty = match &code[*part] {
                        Pat::Bind { local, inner, .. }
                            if inner.is_some_and(|inner| matches!(code[inner], Pat::Rest)) =>
                        {
                            self.typing.local(*local)
                        }
                        _ => self.typing.inner(place.ty),
                    };
                    let mut own = place.clone();
                    own.push(Step::Index, ty);
                    self.walk_pat(own, *part, taken, has_guard)?;
                }
                Ok(())
            }
            Pat::Or(parts) => parts
                .iter()
                .try_for_each(|part| self.walk_pat(place.clone(), *part, taken, has_guard)),
            Pat::Ref(inner) => {
                self.deref(&mut place)?;
                self.walk_pat(place, *inner, super::Taken::Moved, has_guard)
            }
            Pat::Value(value) => {
                let is_text = matches!(
                    code[*value],
                    Expr::Literal(Literal::Text(_) | Literal::Bytes(_) | Literal::CText)
                );
                self.peel(&mut place, taken, is_text)?;
                self.borrow(place, Use::Read)
            }
            Pat::Range { .. } => {
                self.peel(&mut place, taken, false)?;
                self.borrow(place, Use::Read)
            }
            Pat::Typed(inner, _) => self.walk_pat(place, *inner, taken, has_guard),
            Pat::Macro(call) => match code[*call].made {
                Expanded::Pat(made) => self.walk_pat(place, made, taken, has_guard),
                Expanded::Not(why) => Err(Stop::Gap(TypeGap::Macro(why))),
                _ => Err(Stop::Gap(TypeGap::Missed)),
            },
            Pat::Wild | Pat::Rest => Ok(()),
            Pat::Unread => Err(Stop::Gap(TypeGap::Unread)),
        }
    }

    /// The name of a constant, or of a variant or struct without fields.
    fn walk_constant(&mut self, place: Place, taken: super::Taken) -> Seen<()> {
        let mut place = place;
        self.peel(&mut place, taken, false)?;
        match self.place_kind(place.ty)? {
            Some(PlaceKind::Variants) => self.borrow(place, Use::Read),
            // A constant is compared, and a struct without fields is not. Nobody asked here which of them it is.
            Some(_) => Err(Stop::Gap(TypeGap::Captures)),
            None => match self.typing.kind(place.ty) {
                // It can be a `&str` too, and then the place is another one.
                Kind::Builtin(name) if name != "str" => self.borrow(place, Use::Read),
                _ => Err(Stop::Gap(TypeGap::Captures)),
            },
        }
    }

    fn walk_parts(
        &mut self,
        place: &Place,
        parts: &[PatId],
        types: Result<Vec<TyAt>, TypeGap>,
        (taken, has_guard): (super::Taken, bool),
    ) -> Seen<()> {
        let code = self.typing.code;
        let types = types.map_err(Stop::Gap)?;
        let rest = parts
            .iter()
            .position(|part| matches!(code[*part], Pat::Rest));
        for (at, part) in parts.iter().enumerate() {
            let number = match rest {
                Some(rest) if at == rest => continue,
                Some(rest) if at > rest => (types.len() + at).checked_sub(parts.len()),
                _ => Some(at),
            };
            let known = number.and_then(|number| Some((number, *types.get(number)?)));
            let Some((number, ty)) = known else {
                return Err(Stop::Gap(TypeGap::Missed));
            };
            let mut own = place.clone();
            own.push(Step::Field(number.to_string()), ty);
            self.walk_pat(own, *part, taken, has_guard)?;
        }
        Ok(())
    }
}
