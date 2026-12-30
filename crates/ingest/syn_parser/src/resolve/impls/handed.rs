//! What code of `std` can run of this package, if it is known what that code asks for.
//!
//! Such code does not know our types. It meets one only where it is generic, and then can run only what it asked for: the
//! impl of `PartialEq` for `Option<T>` asks `T: PartialEq`, so it can run our `eq` and nothing else.

use super::{
    AssocId, ImplKey, Impls,
    methods::{Declared, Method, Runs},
    solve::{By, Choice, Eval, Solver},
    ty::{AssocOf, Doubt, Goal, StdId, TraitKey, TraitRef, Ty},
};
use crate::{error::SynParserError, parser::nodes::ImplNodeId};

/// The most questions that one can lead to.
const MOST: usize = 500;

/// What can run, and why there can be more.
#[derive(Default)]
pub(super) struct Running {
    pub(super) methods: Vec<Method>,
    pub(super) gaps: Vec<Doubt>,
}

impl Running {
    pub(super) fn add(&mut self, methods: impl IntoIterator<Item = Method>) {
        for method in methods {
            if !self.methods.contains(&method) {
                self.methods.push(method);
            }
        }
    }

    pub(super) fn doubt(&mut self, doubts: impl IntoIterator<Item = Doubt>) {
        for doubt in doubts {
            if !self.gaps.contains(&doubt) {
                self.gaps.push(doubt);
            }
        }
    }
}

/// A method of a trait of `std`, of which only that is known.
pub(super) fn method_of_std(path: &str, name: &str, runs: Runs) -> Method {
    let path = std::iter::once("std").chain(path.split("::")).chain([name]);
    Method {
        declared: Declared::Outside(path.map(str::to_string).collect()),
        of_std: None,
        runs,
        by: Vec::new(),
        output: Ty::Open(None),
    }
}

impl<'a> Impls<'a> {
    /// Adds what code of `std` can run that asks for `goals`.
    pub(super) fn through(
        &self,
        solver: &mut Solver<'_, 'a>,
        goals: Vec<Goal>,
        running: &mut Running,
    ) -> Result<(), SynParserError> {
        let known = self.links.known;
        let mut seen: Vec<Goal> = Vec::new();
        let mut next = goals;
        while let Some(goal) = next.pop() {
            let (ty, of_trait) = match solver.resolve_goal(&goal) {
                Goal::Has(ty, of_trait) => (solver.normal(&ty)?, of_trait),
                Goal::Equal(..) => continue,
                Goal::Unknown(doubt) => {
                    running.doubt([doubt]);
                    continue;
                }
            };
            let goal = ty.clone().has(of_trait.clone());
            if seen.contains(&goal) {
                continue;
            }
            seen.push(goal);
            if seen.len() > MOST {
                running.doubt([Doubt::TooDeep]);
                return Ok(());
            }
            let TraitKey::Std(id) = of_trait.key else {
                running.doubt([Doubt::ForeignTrait(of_trait.key)]);
                continue;
            };
            let of = known.trait_of(id);
            if of.is_auto || of.path == "marker::Sized" {
                continue;
            }
            // `T: Copy` promises `Clone` too, and `I: IntoIterator` that `I::IntoIter` has `next`.
            next.extend(self.links.supertraits(&of_trait, &ty)?);
            for name in of.assoc_names() {
                let value = AssocOf {
                    subject: ty.clone(),
                    of_trait: of_trait.clone(),
                    name: name.to_string(),
                };
                next.extend(known.assoc_bounds(id, &value));
            }
            match solver.choose(&ty, &of_trait)? {
                Choice::Found { by, more, .. } => match by {
                    By::Impl(ImplKey::Own(id)) => self.all_of(id, &of.path, running),
                    By::Bound => self.all_open(id, running),
                    // A function or a pointer to one: which, only the value says.
                    By::Language if known.is_function_trait(&of_trait.key) => {
                        self.all_open(id, running);
                    }
                    By::Impl(ImplKey::Std(_)) | By::Language => next.extend(more),
                },
                Choice::No => running.doubt([Doubt::NothingFits]),
                Choice::Maybe(doubts) => {
                    for id in self.own_fitting(solver, &ty, &of_trait)? {
                        self.all_of(id, &of.path, running);
                    }
                    running.doubt(doubts);
                }
            }
        }
        Ok(())
    }

    /// The impls of the package that can be the one of `of_trait` for `ty`.
    pub(super) fn own_fitting(
        &self,
        solver: &mut Solver<'_, 'a>,
        ty: &Ty,
        of_trait: &TraitRef,
    ) -> Result<Vec<ImplNodeId>, SynParserError> {
        let mut found = Vec::new();
        for def in self.own_of_trait(&of_trait.key) {
            let ImplKey::Own(id) = def.key else {
                continue;
            };
            let mark = solver.mark();
            if let Some((_, more)) = solver.fit(def, ty, of_trait)?
                && !def.is_negative
                && solver.prove(more)? != Eval::No
            {
                found.push(id);
            }
            solver.undo(mark);
        }
        Ok(found)
    }

    /// Adds each method of the trait, of an impl that only a value or a caller decides.
    fn all_open(&self, id: StdId, running: &mut Running) {
        let of = self.links.known.trait_of(id);
        let key = TraitKey::Std(id);
        let mut names: Vec<_> = of.method_names().collect();
        // The list has the methods of `std` that code uses, and an impl can have others.
        for def in self.own_of_trait(&key) {
            if let ImplKey::Own(id) = def.key {
                let methods = self.links.impl_nodes[&id].methods.iter();
                names.extend(methods.map(|method| method.name.as_str()));
            }
        }
        // Nobody can write an impl of `Fn`, and the list has no name for its call.
        if self.links.known.is_function_trait(&key) && !self.links.known.is_whole() {
            names.push("call");
        }
        running.add(
            names
                .into_iter()
                .map(|name| method_of_std(&of.path, name, Runs::Open(key.clone()))),
        );
    }

    /// Adds all methods of this impl of the trait of `std` at `path`.
    pub(super) fn all_of(&self, id: ImplNodeId, path: &str, running: &mut Running) {
        let methods = self.links.impl_nodes[&id].methods.iter();
        running.add(methods.map(|method| {
            let runs = Runs::One(AssocId::Method(method.id));
            method_of_std(path, &method.name, runs)
        }));
        let unread = self.unread.in_impls.get(&id).copied();
        running.doubt(unread.map(Doubt::Macro));
    }
}
