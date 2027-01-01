//! What a function of `std` can run of this package, by what a call gives to it.
//!
//! Such a function was compiled without knowing our types. It can run our code in three ways only: by an impl that one of its
//! bounds asks for, through a pointer to code that it is given (`dyn Shape`, `fn()`), and by dropping a value. All three
//! follow from its signature. `std` also looks whether a type has more traits than a bound says, but these have no methods
//! that we could write.
//!
//! What the function does by itself, such as writing a file, is no part of the answer. Nor is code that was registered before,
//! such as the hook of `panic::set_hook`.

use std::collections::HashSet;

use ploke_core::Answer;

use super::{
    CodeSite, ImplKey, Impls,
    handed::Running,
    known::StdItem,
    methods::Method,
    operation::{opened, without_vars},
    solve::{By, Choice, Solver},
    ty::{self, Arg, Doubt, Goal, Leaf, ParamKey, TraitKey, TraitRef, Ty, TypeKey},
};
use crate::error::SynParserError;

type Found<T> = Result<T, SynParserError>;

/// The most types that are looked at in what a function takes.
const MOST: usize = 2000;

/// The cell that all others are made of.
const CELL: &str = "cell::UnsafeCell";

/// The call of a function of `std`. The types are those that the values have when they arrive: after `*` and `&`, and
/// `Box<dyn Shape>` for a `Box<Lamp>` that is passed as one.
#[derive(Debug, Clone)]
pub struct StdCall {
    pub item: StdItem,
    /// Of a method of a trait: the type that has it, and the trait. Without it, the values have to say it.
    pub of_trait: Option<(Ty, TraitRef)>,
    /// Those of `x.name::<..>()`, if they are written.
    pub args: Vec<Arg>,
    pub receiver: Option<Ty>,
    pub inputs: Vec<Ty>,
    pub output: Ty,
}

fn types_in(args: Vec<Arg>) -> impl Iterator<Item = Ty> {
    args.into_iter().filter_map(|arg| match arg {
        Arg::Type(ty) => Some(ty),
        Arg::Const(_) => None,
    })
}

impl<'a> Impls<'a> {
    /// What the function can run of this package, or of what only a value or another package knows.
    pub fn run_by_std(
        &self,
        site: &CodeSite<'a>,
        call: &StdCall,
    ) -> Found<Answer<Vec<Method>, Doubt>> {
        let mut solver = Solver::new(self, site.known());
        let mut running = Running::default();
        self.run_in(&mut solver, call, &mut running)?;
        let methods = running.methods.into_iter().map(without_vars).collect();
        Ok(self.as_far_as_known(Answer::new(methods, running.gaps)))
    }

    fn run_in(
        &self,
        solver: &mut Solver<'_, 'a>,
        call: &StdCall,
        running: &mut Running,
    ) -> Found<()> {
        let known = self.links.known;
        let around = call.of_trait.as_ref().map(|(ty, of)| (ty, of));
        let of = self.signature_of_std(solver, call.item, &call.args, around);
        let declared = known.signature_of(call.item);
        let (Some(inputs), Some(written)) = (&of.inputs, declared.inputs) else {
            running.doubt([Doubt::Signature(call.item)]);
            return Ok(());
        };
        if inputs.len() != call.inputs.len() || of.receiver.is_some() != call.receiver.is_some() {
            running.doubt([Doubt::NothingFits]);
            return Ok(());
        }
        let own = of.receiver.iter().chain(inputs).chain([&of.output]);
        let values = call.receiver.iter().chain(&call.inputs);
        let pairs: Vec<_> = own.zip(values.chain([&call.output])).collect();
        let goals: Vec<_> = of.around.iter().chain(&of.asks).cloned().collect();
        // `text.parse()` gives a `Result<F, F::Err>`: the second is known only when the first is.
        for (own, value) in &pairs {
            solver.equate(own, value)?;
        }
        solver.prove(goals.clone())?;
        for (own, value) in &pairs {
            match solver.equate(own, value)? {
                Some(doubts) => running.doubt(doubts),
                None => running.doubt([Doubt::NothingFits]),
            }
        }

        // An impl of `std` knows more of its type than the trait does.
        let mut header = Vec::new();
        let mut values = Default::default();
        if let StdItem::OfTrait(id, _) | StdItem::ConstOfTrait(id, _) = call.item
            && let Some(Goal::Has(subject, of_trait)) = of.around.first()
            && let Choice::Found {
                by: By::Impl(key @ ImplKey::Std(_)),
                ..
            } = solver.choose(subject, of_trait)?
            && let def = self.def(key)
            && let Some((own, _)) = solver.fit(def, subject, of_trait)?
        {
            let args = def.of_trait.iter().flat_map(|of| of.args.iter().cloned());
            let subject = ParamKey::SelfOf(Box::new(TraitKey::Std(id)));
            header.push((
                Arg::Type(Ty::Param(subject)),
                Arg::Type(def.self_type.clone()),
            ));
            header.extend(known.params_of_trait(id).into_iter().zip(args));
            values = own;
        }
        let (names, meant): (Vec<_>, Vec<_>) = header.into_iter().unzip();
        let as_seen = |leaf: Leaf<'_>| ty::put_for(&names, &meant, &leaf);
        let put = |leaf: Leaf<'_>| match &leaf {
            Leaf::Param(key) => {
                let own = values.get(*key).cloned();
                own.or_else(|| ty::put_for(&of.names, &of.values, &leaf))
            }
            Leaf::Var(_) | Leaf::ConstVar(_) => None,
        };

        let mut dropped = Vec::new();
        for ty in declared.receiver.into_iter().chain(written) {
            let ty = ty.replace(&as_seen);
            self.owned(&ty, &mut dropped);
            self.called(solver, &ty, &put, running)?;
        }
        self.through(solver, goals, running)?;
        let dropped = dropped.iter().map(|ty| ty.replace(&put));
        for ty in dropped.chain(std::mem::take(&mut running.made)) {
            let (methods, gaps) = opened(self.drops_in(solver, &ty)?);
            running.add(methods);
            running.doubt(gaps);
        }
        Ok(())
    }

    /// Adds what code of `std` can drop if it has a value of type `ty`, as the code has it written: `T` is one type.
    pub(super) fn owned(&self, ty: &Ty, found: &mut Vec<Ty>) {
        match ty {
            Ty::Reference(false, inner) => {
                if self.has_cell(inner) {
                    self.owned(inner, found);
                }
            }
            Ty::Reference(true, inner)
            | Ty::Pointer(_, inner)
            | Ty::Slice(inner)
            | Ty::Array(inner, _) => self.owned(inner, found),
            Ty::Tuple(parts) => parts.iter().for_each(|part| self.owned(part, found)),
            Ty::Item(_, args) => {
                found.push(ty.clone());
                // `ManuallyDrop<T>` drops nothing by itself, and `ManuallyDrop::drop` does.
                for arg in args {
                    if let Arg::Type(arg) = arg {
                        self.owned(arg, found);
                    }
                }
            }
            Ty::Param(_)
            | Ty::Var(_)
            | Ty::Outside { .. }
            | Ty::Object(_)
            | Ty::Opaque(..)
            | Ty::Assoc(_)
            | Ty::Code(_)
            | Ty::Open(_) => found.push(ty.clone()),
            Ty::Builtin(_) | Ty::Never | Ty::Function { .. } => {}
        }
    }

    /// Whether code can take something out of a `&ty`, as `RefCell::take` does.
    fn has_cell(&self, ty: &Ty) -> bool {
        let known = self.links.known;
        let mut seen = HashSet::new();
        let mut next = vec![ty.clone()];
        while let Some(ty) = next.pop() {
            if !seen.insert(ty.clone()) {
                continue;
            }
            match ty {
                _ if seen.len() > MOST => return true,
                // `LocalKey` has only a function that finds the value.
                Ty::Function { .. } | Ty::Code(_) => return true,
                Ty::Outside { .. } | Ty::Open(_) | Ty::Var(_) => return true,
                Ty::Item(TypeKey::Std(id), args) => {
                    let of = known.type_of(id);
                    if of.std_path() == CELL || !known.is_whole() {
                        return true;
                    }
                    next.extend(of.parts_with(&args));
                    // `Vec` has its values behind a `*mut u8`.
                    next.extend(types_in(args));
                }
                Ty::Reference(_, inner)
                | Ty::Pointer(_, inner)
                | Ty::Slice(inner)
                | Ty::Array(inner, _) => next.push(*inner),
                Ty::Tuple(parts) => next.extend(parts),
                // The code cannot look into these.
                Ty::Item(TypeKey::Own(_), _)
                | Ty::Param(_)
                | Ty::Assoc(_)
                | Ty::Object(_)
                | Ty::Opaque(..)
                | Ty::Builtin(_)
                | Ty::Never => {}
            }
        }
        false
    }

    /// Adds what can be called through the pointers to code in a value of type `ty`: `Formatter` has a `&mut dyn Write`. A
    /// `T` has none that the code could know of.
    fn called(
        &self,
        solver: &mut Solver<'_, 'a>,
        ty: &Ty,
        put: ty::PutIn<'_>,
        running: &mut Running,
    ) -> Found<()> {
        let known = self.links.known;
        let mut seen = HashSet::new();
        let mut next = vec![ty.clone()];
        while let Some(ty) = next.pop() {
            if !seen.insert(ty.clone()) {
                continue;
            }
            if seen.len() > MOST {
                running.doubt([Doubt::TooDeep]);
                break;
            }
            match ty {
                Ty::Item(TypeKey::Std(id), args) => {
                    next.extend(known.type_of(id).parts_with(&args));
                    next.extend(types_in(args));
                }
                Ty::Reference(_, inner)
                | Ty::Pointer(_, inner)
                | Ty::Slice(inner)
                | Ty::Array(inner, _) => next.push(*inner),
                Ty::Tuple(parts) => next.extend(parts),
                Ty::Object(_) => {
                    let goals = solver.bounds_about(&ty.replace(put))?;
                    self.through(solver, goals, running)?;
                }
                Ty::Function { .. } | Ty::Code(_) => {
                    self.all_open(known.trait_named("ops::FnOnce"), running);
                }
                Ty::Outside { path, .. } => running.doubt([Doubt::ForeignType(path)]),
                Ty::Open(id) => running.doubt([Doubt::Type(id)]),
                Ty::Item(TypeKey::Own(_), _)
                | Ty::Param(_)
                | Ty::Var(_)
                | Ty::Assoc(_)
                | Ty::Opaque(..)
                | Ty::Builtin(_)
                | Ty::Never => {}
            }
        }
        Ok(())
    }
}
