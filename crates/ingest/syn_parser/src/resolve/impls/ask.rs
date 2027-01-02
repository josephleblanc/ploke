//! What the inference in a body asks the solver: `design-inference.md`, section 4. The unknowns of the body are numbered from
//! 0 in the question, and the answer has a value for each that is decided by it.

use super::{
    methods::Found,
    solve::{Eval, Solver},
    ty::{Arg, CallAsked, CallKind, Const, Doubt, Goal, Leaf, TraitKey, Ty, TypeKey},
    *,
};
use std::cell::RefCell;

/// What an unknown of the body can be. In the question it is a [`Ty::Var`] or [`Const::Var`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VarKind {
    Any,
    /// `1`
    Int,
    /// `1.0`
    Float,
    /// The length of an array or another constant.
    Const,
}

/// What follows from a goal, whatever the rest of the body says.
pub struct Reply {
    pub holds: Holds,
    /// By the number of the unknown. A value can have more unknowns, whose numbers go on from those of the question.
    pub values: Vec<Option<Arg>>,
}

pub enum Holds {
    Yes,
    No,
    /// `is_early`: it only waits for more to be known of the unknowns.
    Maybe {
        doubts: Vec<Doubt>,
        is_early: bool,
    },
}

/// Those that ask this can have a pointer that is converted to one to a trait or slice: `Box<Lamp>` to `Box<dyn Shape>`.
const CONVERTED: &str = "ops::CoerceUnsized";

/// The only field of a struct that can have no known size, as in `RefCell<dyn Shape>`. A pointer to the struct is
/// converted by it.
pub struct LastField {
    pub ty: Ty,
    /// For each argument of the struct, whether it is in this field.
    pub has: Vec<bool>,
}

impl<'a> Impls<'a> {
    pub fn ask(&self, site: &CodeSite<'a>, goal: &Goal, vars: &[VarKind]) -> Found<Reply> {
        if let Some(doubt) = &self.release_doubt {
            return Ok(Reply {
                holds: Holds::Maybe {
                    doubts: vec![doubt.clone()],
                    is_early: false,
                },
                values: Vec::new(),
            });
        }
        counts::count(counts::counter(0));
        let mut solver = Solver::new(self, site.known());
        solver.is_strict = true;
        solver.is_in_code = true;
        solver.add_vars(vars);
        let holds = match solver.prove(vec![goal.clone()])? {
            Eval::Yes => Holds::Yes,
            Eval::No => Holds::No,
            Eval::Maybe(doubts) => Holds::Maybe {
                is_early: doubts.iter().all(Doubt::is_early),
                doubts,
            },
        };
        let mut values = Vec::new();
        for (kind, at) in vars.iter().zip(0..) {
            let (own, value) = match kind {
                VarKind::Const => {
                    let own = Arg::Const(Const::Var(at));
                    let value = solver.resolve_arg(&own);
                    (own, value)
                }
                _ => {
                    let own = Ty::Var(at);
                    // `T::Item` can have a value by a bound.
                    let value = solver.normal(&own)?;
                    (Arg::Type(own), Arg::Type(value))
                }
            };
            values.push((value != own).then_some(value));
        }
        Ok(Reply { holds, values })
    }

    /// Whether a value of this type can be converted to another type because of what the type is itself (`Coerce::coerce` in
    /// `rustc_hir_typeck/src/coercion.rs`). For `&`, pointers, functions and `!` the language says it, and of structs only
    /// one with an impl of `CoerceUnsized`.
    pub fn can_be_converted(&self, ty: &Ty) -> bool {
        let known = self.links.known;
        match ty {
            Ty::Builtin(_) | Ty::Tuple(_) | Ty::Array(..) | Ty::Slice(_) => false,
            Ty::Param(_) | Ty::Assoc(_) | Ty::Opaque(..) | Ty::Object(_) => false,
            Ty::Item(..) if known.is_whole() => {
                let key = TraitKey::Std(known.trait_named(CONVERTED));
                let mut impls = self.of_trait(&key, ty);
                impls.any(|def| solve::is_same_head(&def.self_type, ty))
            }
            // The short list does not have those impls.
            Ty::Item(TypeKey::Std(id), _) => {
                !known.type_of(*id).std_path().starts_with("ops::Range")
            }
            _ => true,
        }
    }

    /// Whether everything is read that says what [`Self::can_be_converted`] of it.
    pub fn knows_conversions(&self, ty: &Ty) -> bool {
        !matches!(ty, Ty::Item(TypeKey::Std(_), _)) || self.links.known.is_whole()
    }

    /// Whether a conversion of `ty` converts its first argument as it is, as for a `Pin<P>`, and not what that is behind a
    /// pointer, as for a `Box<T>`.
    pub fn is_around_pointer(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Item(TypeKey::Std(id), _) => self.links.known.has_first(*id, &mut Vec::new()),
            _ => false,
        }
    }

    /// The last field of a struct. `None` if `ty` is not a struct with a field.
    pub fn last_field(&self, ty: &Ty) -> Found<Option<LastField>> {
        let Ty::Item(key, args) = ty else {
            return Ok(None);
        };
        let numbers = args.iter().zip(0..);
        let numbers = numbers.map(|(arg, at)| match arg {
            Arg::Type(_) | Arg::Open(_) => Arg::Type(Ty::Var(at)),
            Arg::Const(_) => Arg::Const(Const::Var(at)),
        });
        let numbers: Vec<_> = numbers.collect();
        let parts = match key {
            TypeKey::Own(id) => match self.links.def(*id)? {
                TypeDefNode::Struct(_) => self.parts_of(*id, &numbers)?,
                _ => return Ok(None),
            },
            TypeKey::Std(id) => match self.links.known.type_of(*id) {
                of if of.is_struct() => of.parts_with(&numbers),
                _ => return Ok(None),
            },
        };
        let Some(last) = parts.last() else {
            return Ok(None);
        };
        let has = RefCell::new(vec![false; args.len()]);
        let ty = last.replace(&|leaf| match leaf {
            Leaf::Var(at) | Leaf::ConstVar(at) => {
                has.borrow_mut()[at as usize] = true;
                Some(args[at as usize].clone())
            }
            Leaf::Param(_) => None,
        });
        Ok(Some(LastField {
            ty,
            has: has.into_inner(),
        }))
    }

    /// For each argument of `ty`, whether it can be a type without a known size there, as for a `Box` and not for a `Vec`.
    pub fn takes_unsized(&self, ty: &Ty) -> Found<Vec<bool>> {
        let sized = TraitKey::Std(self.links.known.sized());
        let has = |goals: &[Goal], param: &Ty| {
            goals
                .iter()
                .any(|goal| matches!(goal, Goal::Has(ty, of) if ty == param && of.key == sized))
        };
        Ok(match ty {
            Ty::Item(TypeKey::Own(id), _) => {
                let place = self.links.in_def(*id)?;
                let mut goals = Vec::new();
                for asks in &place.asks {
                    goals.extend(self.links.asked_by(asks, &place)?);
                }
                let params = own_args(params_of(self.links.def(*id)?));
                let params = params.iter().map(|param| match param {
                    Arg::Type(param) => !has(&goals, param),
                    Arg::Const(_) | Arg::Open(_) => false,
                });
                params.collect()
            }
            Ty::Item(TypeKey::Std(id), _) => self.links.known.type_of(*id).takes_unsized(&sized),
            _ => Vec::new(),
        })
    }

    /// What a closure has to be where a `place` is needed (`deduce_closure_signature`, `rustc_hir_typeck/src/closure.rs`).
    /// `goals` are those about the place, if it is an unknown.
    pub fn call_asked(
        &self,
        site: &CodeSite<'a>,
        place: &Ty,
        goals: Vec<Goal>,
    ) -> Found<CallAsked> {
        let mut asked = CallAsked::NOTHING;
        let goals = match place {
            Ty::Function {
                parameters,
                output,
                lives,
                ..
            } => {
                asked.inputs = Some(parameters.clone());
                asked.output = Some((**output).clone());
                asked.lives = *lives;
                return Ok(asked);
            }
            Ty::Object(_) | Ty::Opaque(..) => {
                Solver::new(self, site.known()).bounds_about(place)?
            }
            _ => self.with_supertraits(goals)?,
        };
        for goal in &goals {
            let (subject, of) = match goal {
                Goal::Has(ty, of) => (ty, of),
                Goal::Equal(of, _) => (&of.subject, &of.of_trait),
                Goal::Unknown(doubt) => {
                    asked.unread.push(doubt.clone());
                    continue;
                }
            };
            if !methods::is_same_type(subject, place) {
                continue;
            }
            let TraitKey::Std(id) = of.key else {
                if of.key.is_unread() {
                    asked.unread.push(Doubt::ForeignTrait(of.key.clone()));
                }
                continue;
            };
            let path = self.links.known.trait_of(id).std_path();
            let Some(kind) = CallKind::of_path(path) else {
                continue;
            };
            if let Goal::Has(..) = goal {
                asked.kind = Some(asked.kind.map_or(kind, |own| own.min(kind)));
            }
            match &of.args[..] {
                [Arg::Type(Ty::Tuple(inputs))] if asked.inputs.is_none() => {
                    asked.inputs = Some(inputs.clone());
                    asked.lives = of.lives;
                }
                [Arg::Type(Ty::Open(id))] => asked.unread.push(Doubt::Type(*id)),
                _ => {}
            }
            if let Goal::Equal(of, ty) = goal
                && of.name == "Output"
            {
                asked.output.get_or_insert_with(|| ty.clone());
            }
        }
        Ok(asked)
    }

    /// Whether it only has consequences that nobody can learn from: `T: Sized`, `T: Send`.
    pub fn says_nothing(&self, goal: &Goal) -> bool {
        let known = self.links.known;
        match goal {
            Goal::Has(_, of) => match of.key {
                TraitKey::Std(id) => known.trait_of(id).is_auto || id == known.sized(),
                _ => false,
            },
            Goal::Equal(..) | Goal::Unknown(_) => false,
        }
    }

    /// `ty` as the code of its function sees it: with a type from `open` for each `impl Shape` in it, and what these have
    /// to have.
    pub fn without_hidden(&self, ty: &Ty, open: &mut dyn FnMut() -> Ty) -> (Ty, Vec<Goal>) {
        let mut hidden = Vec::new();
        scheme::add_hidden(ty, &mut hidden);
        let (mut ty, mut goals) = (ty.clone(), Vec::<Goal>::new());
        for own in &hidden {
            let Ty::Opaque(id, asks) = own else {
                continue;
            };
            let new = open();
            goals.extend(asks.iter().cloned());
            let swap = |ty: &Ty| solve::swap_hidden(ty, *id, &new);
            ty = swap(&ty);
            goals = goals.iter().map(|goal| goal.each(&swap)).collect();
        }
        (ty, goals)
    }

    /// `ty: Trait`, for a trait of `std` with these arguments.
    pub fn goal_of_std(&self, ty: Ty, of_trait: &str, args: Vec<Arg>) -> Goal {
        ty.has(self.known_trait(of_trait, args))
    }

    /// What has to hold of `ty` if it becomes this `dyn Shape`. From an auto trait nothing is learned.
    pub fn goals_as_object(&self, object: &Ty, ty: &Ty) -> Vec<Goal> {
        let Ty::Object(bounds) = object else {
            return Vec::new();
        };
        let put = |leaf: Leaf<'_>| match leaf {
            Leaf::Param(ParamKey::Object) => Some(Arg::Type(ty.clone())),
            _ => None,
        };
        let is_auto = |goal: &&Goal| match goal {
            Goal::Has(_, of_trait) => match of_trait.key {
                TraitKey::Std(id) => self.links.known.trait_of(id).is_auto,
                _ => false,
            },
            _ => false,
        };
        let bounds = bounds.iter().filter(|goal| !is_auto(goal));
        bounds.map(|goal| goal.replace(&put)).collect()
    }

    /// `<ty as Trait>::name == value`
    pub fn given_by_std(&self, ty: Ty, of_trait: (&str, Vec<Arg>), name: &str, value: Ty) -> Goal {
        let of = AssocOf {
            subject: ty,
            of_trait: self.known_trait(of_trait.0, of_trait.1),
            name: name.to_string(),
        };
        Goal::Equal(of, value)
    }

    pub(super) fn known_trait(&self, name: &str, args: Vec<Arg>) -> TraitRef {
        TraitRef {
            key: TraitKey::Std(self.links.known.trait_named(name)),
            args,
            lives: lives::Lives::NONE,
        }
    }
}

impl Doubt {
    /// Whether it only waits for more to be known of the unknowns.
    pub(super) fn is_early(&self) -> bool {
        matches!(self, Self::If(_) | Self::Several)
    }
}
