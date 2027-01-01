//! Where a conversion forgets a type: `Lamp` becomes `dyn Shape`, a function or closure becomes a `fn()`.
//!
//! From there on, the code that a call runs is known only by what was put in. So each such place is kept with both types:
//! section 4 of `design-calls-through-values.md`. The conversions are those of `rustc_hir_typeck/src/coercion.rs`.

use ploke_core::Answer;

use super::{
    CodeSite, ImplKey, Impls,
    ask::VarKind,
    handed::Running,
    methods::{AssocNode, Declared, Home, Method, Runs},
    operation::{opened, without_vars},
    solve::{By, Choice, Eval, Solver, is_same_everywhere},
    ty::{Arg, Doubt, Goal, ParamKey, TraitKey, TraitRef, Ty, TypeKey},
};
use crate::{error::SynParserError, parser::nodes::TraitNodeId};

type Found<T> = Result<T, SynParserError>;

/// How many structs can be around what is forgotten, and how often `*` is added before it.
const MOST: usize = 32;

/// `from` became `to`, which is a `dyn Shape` or a pointer to a function. It can be one itself: `dyn Sub` to `dyn Super`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Erased<T = Ty> {
    pub from: T,
    pub to: T,
    /// It is behind a reference, so who has the `to` cannot drop it. Not so behind a raw pointer: `Box::from_raw`.
    pub is_borrowed: bool,
}

/// What a conversion does.
enum Change {
    /// Both are the same type, and nothing happens.
    None,
    Erases(Erased),
    /// It only forgets how long an array is, for example.
    Harmless,
    Unclear(Vec<Doubt>),
    /// It is no conversion of this kind.
    Unfit,
}

impl Method {
    /// The `dyn Shape` whose value decides which code runs, if one does. Only `&`, `Box`, `Rc`, `Arc` and `Pin` can be
    /// around it there: `self: Box<Self>`.
    pub fn object(&self) -> Option<&Ty> {
        let Runs::Open(_) = self.runs else {
            return None;
        };
        let mut ty = &self.on;
        loop {
            ty = match ty {
                Ty::Object(_) => return Some(ty),
                Ty::Reference(_, inner) | Ty::Pointer(_, inner) => inner,
                Ty::Item(TypeKey::Std(_), args) => match args.first() {
                    Some(Arg::Type(inner)) => inner,
                    _ => return None,
                },
                _ => return None,
            };
        }
    }
}

impl<'a> Impls<'a> {
    /// Whose code `f()` runs for an `f` of this type and so many arguments. A `Box` with a closure calls that one. It is
    /// a closure or function, a `dyn` or a pointer to a function, or something that only the caller knows.
    pub fn code_called(
        &self,
        site: &CodeSite<'a>,
        ty: &Ty,
        count: usize,
    ) -> Found<Result<Ty, Vec<Doubt>>> {
        let mut solver = Solver::new(self, site.known());
        solver.add_vars(&vec![VarKind::Any; count]);
        let args = (0..count as u32).map(Ty::Var).collect();
        let of_trait = self.known_trait("ops::FnOnce", vec![Arg::Type(Ty::Tuple(args))]);
        let mut ty = solver.normal(ty)?;
        for _ in 0..MOST {
            ty = match ty {
                Ty::Reference(_, inner) => solver.normal(&inner)?,
                Ty::Open(id) => return Ok(Err(vec![Doubt::Type(id)])),
                own @ (Ty::Code(_) | Ty::Function { .. } | Ty::Object(_)) => {
                    return Ok(Ok(own.without_vars()));
                }
                _ => {
                    let more = match solver.choose(&ty, &of_trait)? {
                        Choice::Found {
                            by: By::Impl(ImplKey::Std(_)),
                            more,
                            ..
                        } => more,
                        Choice::Found { .. } => return Ok(Ok(ty)),
                        Choice::No => return Ok(Err(vec![Doubt::NothingFits])),
                        Choice::Maybe(doubts) => return Ok(Err(doubts)),
                    };
                    let mut inner = more.iter().filter_map(|goal| match goal {
                        Goal::Has(ty, of) if self.links.known.is_function_trait(&of.key) => {
                            Some(ty)
                        }
                        _ => None,
                    });
                    let Some(inner) = inner.next() else {
                        return Ok(Err(vec![Doubt::Several]));
                    };
                    solver.normal(inner)?
                }
            };
        }
        Ok(Err(vec![Doubt::TooDeep]))
    }

    /// What is forgotten where a value of the type `from` is converted to `to`.
    pub fn erased(
        &self,
        site: &CodeSite<'a>,
        from: &Ty,
        to: &Ty,
    ) -> Found<Answer<Option<Erased>, Doubt>> {
        let mut solver = Solver::new(self, site.known());
        let (from, to) = (solver.normal(from)?, solver.normal(to)?);
        let change = self.change(&mut solver, &from, &to, MOST)?;
        Ok(match change {
            Change::None | Change::Harmless => Answer::All(None),
            Change::Erases(erased) => Answer::All(Some(erased)),
            Change::Unclear(doubts) => Answer::new(None, doubts),
            Change::Unfit => Answer::new(None, vec![Doubt::NothingFits]),
        })
    }

    /// What can run of this package by whoever has the `dyn Shape` that `from` became: the methods in its table, and its drop.
    /// Nothing for a function or closure, as the code that names it has it already, and for another `dyn`, as who made that
    /// has it. The methods that a trait of `std` has by itself are not listed: they run nothing but these.
    ///
    /// The table has the methods of the trait and of those above it, without those with `where Self: Sized`. One whose
    /// `where` does not hold for the type is left empty (`vtable_entries`, `rustc_trait_selection/src/traits/vtable.rs`).
    pub fn in_table(
        &self,
        site: &CodeSite<'a>,
        erased: &Erased,
    ) -> Found<Answer<Vec<Method>, Doubt>> {
        let Erased { from, to, .. } = erased;
        let mut running = Running::default();
        if let (Ty::Object(goals), false) = (to, matches!(from, Ty::Object(_))) {
            let mut solver = Solver::new(self, site.known());
            let solver = &mut solver;
            let is_code = matches!(from, Ty::Code(_) | Ty::Function { .. });
            let own = goals.iter().map(|goal| goal.of_object(from)).collect();
            let mut of_std = Vec::new();
            for goal in self.with_supertraits(own)? {
                let of_trait = match &goal {
                    Goal::Has(_, of_trait) => of_trait,
                    Goal::Equal(..) => continue,
                    Goal::Unknown(doubt) => {
                        running.doubt([doubt.clone()]);
                        continue;
                    }
                };
                match &of_trait.key {
                    TraitKey::Own(id) => {
                        self.add_table(solver, (from, of_trait, *id), &mut running)?;
                    }
                    TraitKey::Std(_) => {
                        if !(is_code && self.links.known.is_function_trait(&of_trait.key)) {
                            of_std.push(goal);
                        }
                    }
                    TraitKey::Outside { .. } | TraitKey::Unnamed(_) => {
                        for id in self.own_fitting(solver, from, of_trait)? {
                            let path = self.foreign_trait_of(id).unwrap_or_default();
                            self.all_of(id, &path, &mut running);
                        }
                        running.doubt([Doubt::ForeignTrait(of_trait.key.clone())]);
                    }
                }
            }
            self.through(solver, of_std, &mut running)?;
            if !erased.is_borrowed {
                let (methods, gaps) = opened(self.drops_in(solver, from)?);
                running.add(methods);
                running.doubt(gaps);
            }
        }
        let methods = running.methods.into_iter().map(without_vars).collect();
        Ok(self.as_far_as_known(Answer::new(methods, running.gaps)))
    }

    /// The methods of the trait `id` of the package, as `ty` has them.
    fn add_table(
        &self,
        solver: &mut Solver<'_, 'a>,
        (ty, of_trait, id): (&Ty, &TraitRef, TraitNodeId),
        running: &mut Running,
    ) -> Found<()> {
        let (by, doubts) = match solver.choose(ty, of_trait)? {
            Choice::Found { by, .. } => (vec![by], Vec::new()),
            Choice::No => (Vec::new(), vec![Doubt::NothingFits]),
            Choice::Maybe(doubts) => {
                let fitting = self.own_fitting(solver, ty, of_trait)?.into_iter();
                let by = fitting.map(|id| By::Impl(ImplKey::Own(id))).collect();
                (by, doubts)
            }
        };
        running.doubt(doubts);
        let own = Ty::Param(ParamKey::SelfOf(Box::new(TraitKey::Own(id))));
        let sized = self.links.known.trait_named("marker::Sized");
        let put = self.links.trait_values(id, &of_trait.args, ty)?;
        for node in &self.links.trait_node(id)?.methods {
            let place = self.links.in_trait(id)?;
            let all = self.links.asked_in(&place)?;
            let asked = self.links.asked_in(&self.links.in_method(place, node))?;
            // What the trait asks holds for each type that has it.
            let asked: Vec<_> = asked
                .into_iter()
                .filter(|goal| !all.contains(goal))
                .collect();
            let asked = self.with_supertraits(asked)?;
            let is_sized = |goal: &Goal| matches!(goal, Goal::Has(of, above) if *of == own && above.key == TraitKey::Std(sized));
            if asked.iter().any(is_sized) {
                continue;
            }
            let asked: Vec<_> = asked.iter().map(|goal| goal.replace(&put)).collect();
            // A `T` can have what nobody promises of it.
            let is_known = |goal: &Goal| !goal.has(&mut |ty| !is_same_everywhere(ty));
            if asked.iter().all(is_known) {
                let mark = solver.mark();
                let can_be = solver.prove(asked)? != Eval::No;
                solver.undo(mark);
                if !can_be {
                    continue;
                }
            }
            let node = AssocNode::Method(node);
            for by in &by {
                let runs = match by {
                    By::Impl(ImplKey::Own(of)) => match self.given_by(*of, node.name()) {
                        Some(given) => Runs::One(given),
                        None => {
                            running.doubt(self.unread.in_impls.get(of).cloned());
                            if !node.has_default() {
                                continue;
                            }
                            Runs::One(node.id())
                        }
                    },
                    By::Impl(ImplKey::Std(_)) | By::Language => Runs::Outside,
                    By::Bound => Runs::Open(of_trait.key.clone()),
                };
                running.add([Method {
                    declared: Declared::Here(node.id()),
                    of_std: None,
                    runs,
                    by: Vec::new(),
                    on: ty.clone(),
                    of_trait: Some(of_trait.clone()),
                    output: Ty::Open(None),
                }]);
            }
        }
        Ok(())
    }

    fn change(
        &self,
        solver: &mut Solver<'_, 'a>,
        from: &Ty,
        to: &Ty,
        left: usize,
    ) -> Found<Change> {
        // It becomes any type, also one that nobody knows.
        if let Ty::Never = from {
            return Ok(Change::None);
        }
        if let Some(same) = self.same(solver, from, to)? {
            return Ok(same);
        }
        Ok(match (from, to) {
            (Ty::Reference(..), Ty::Reference(is_mutable, wanted)) => {
                match self.behind(solver, from, (*is_mutable, wanted), left)? {
                    Change::Erases(own) => Change::Erases(Erased {
                        is_borrowed: true,
                        ..own
                    }),
                    change => change,
                }
            }
            (Ty::Reference(_, own) | Ty::Pointer(_, own), Ty::Pointer(_, wanted)) => {
                self.unsized_to(solver, own, wanted, left)?
            }
            (Ty::Code(_) | Ty::Function { .. }, Ty::Function { .. }) => erases(from, to),
            (Ty::Item(own, args), Ty::Item(other, others)) if own == other => {
                let (Some(Arg::Type(own)), Some(Arg::Type(wanted))) =
                    (args.first(), others.first())
                else {
                    return Ok(Change::Unfit);
                };
                let (own, wanted) = (solver.normal(own)?, solver.normal(wanted)?);
                match (self.is_around_pointer(from), left.checked_sub(1)) {
                    (_, None) => Change::Unclear(vec![Doubt::TooDeep]),
                    (true, Some(left)) => self.change(solver, &own, &wanted, left)?,
                    (false, Some(left)) => self.unsized_to(solver, &own, &wanted, left)?,
                }
            }
            _ => Change::Unfit,
        })
    }

    /// `Some` if both are the same type, or if one of them is not known.
    fn same(&self, solver: &mut Solver<'_, 'a>, from: &Ty, to: &Ty) -> Found<Option<Change>> {
        for ty in [from, to] {
            if let Ty::Open(id) = ty {
                return Ok(Some(Change::Unclear(vec![Doubt::Type(*id)])));
            }
        }
        let mark = solver.mark();
        Ok(match solver.equate(from, to)? {
            Some(doubts) if doubts.is_empty() => Some(Change::None),
            Some(doubts) => Some(Change::Unclear(doubts)),
            None => {
                solver.undo(mark);
                None
            }
        })
    }

    /// `&from` to `&wanted`. What a `*` leads to can be converted too: `&Box<[u8; 2]>` to `&[u8]`.
    fn behind(
        &self,
        solver: &mut Solver<'_, 'a>,
        from: &Ty,
        (is_mutable, wanted): (bool, &Ty),
        left: usize,
    ) -> Found<Change> {
        let Ty::Reference(_, own) = from else {
            unreachable!("it is a reference");
        };
        let (mut own, wanted) = (solver.normal(own)?, solver.normal(wanted)?);
        for _ in 0..left {
            match self.unsized_to(solver, &own, &wanted, left)? {
                Change::Unfit => {}
                change => return Ok(change),
            }
            let Some(step) = self.step_down(solver, &own, is_mutable)? else {
                return Ok(Change::Unfit);
            };
            let (ty, gaps) = opened(step.ty);
            if !gaps.is_empty() {
                return Ok(Change::Unclear(gaps));
            }
            own = ty;
        }
        Ok(Change::Unclear(vec![Doubt::TooDeep]))
    }

    /// `own` behind a pointer to `wanted` behind one (`consider_builtin_unsize_candidate` in the trait solver of rustc).
    fn unsized_to(
        &self,
        solver: &mut Solver<'_, 'a>,
        own: &Ty,
        wanted: &Ty,
        left: usize,
    ) -> Found<Change> {
        let (own, wanted) = (solver.normal(own)?, solver.normal(wanted)?);
        if let Some(same) = self.same(solver, &own, &wanted)? {
            return Ok(same);
        }
        Ok(match (&own, &wanted) {
            (_, Ty::Object(_)) => erases(&own, &wanted),
            (Ty::Array(..), Ty::Slice(_)) => Change::Harmless,
            // `&RefCell<Lamp>` to `&RefCell<dyn Shape>`
            (Ty::Item(a, _), Ty::Item(b, _)) if a == b => {
                match (
                    self.last_field(&own)?,
                    self.last_field(&wanted)?,
                    left.checked_sub(1),
                ) {
                    (Some(_), Some(_), None) => Change::Unclear(vec![Doubt::TooDeep]),
                    (Some(own), Some(wanted), Some(left)) => {
                        self.unsized_to(solver, &own.ty, &wanted.ty, left)?
                    }
                    _ => Change::Unfit,
                }
            }
            _ => Change::Unfit,
        })
    }
}

fn erases(from: &Ty, to: &Ty) -> Change {
    Change::Erases(Erased {
        from: from.clone(),
        to: to.clone(),
        is_borrowed: false,
    })
}
