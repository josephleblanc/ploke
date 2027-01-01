//! What code of `std` can run of this package, if it is known what that code asks for.
//!
//! Such code does not know our types. It meets one only where it is generic, and then can run only what it asked for: the
//! impl of `PartialEq` for `Option<T>` asks `T: PartialEq`, so it can run our `eq` and nothing else.

use super::{
    AssocId, ImplKey, Impls,
    known::StdItem,
    lives::Lives,
    methods::{Declared, Method, Runs},
    solve::{By, Choice, Eval, Solver},
    ty::{AssocOf, Doubt, Goal, PackageId, ParamKey, StdId, TraitKey, TraitRef, Ty, TypeKey},
};
use crate::{error::SynParserError, parser::nodes::ImplNodeId};

/// The most questions that one can lead to.
const MOST: usize = 500;

/// Whether a type is one of the workspace, or can be, or can have code of it behind it.
fn can_have_ours(ty: &Ty) -> bool {
    match ty {
        Ty::Builtin(_) | Ty::Never | Ty::Item(TypeKey::Std(_), _) => false,
        Ty::Reference(..) | Ty::Pointer(..) | Ty::Slice(_) | Ty::Array(..) | Ty::Tuple(_) => false,
        Ty::Item(TypeKey::Own(_), _) | Ty::Outside { .. } | Ty::Open(_) => true,
        Ty::Param(_) | Ty::Assoc(_) | Ty::Var(_) | Ty::Opaque(..) => true,
        Ty::Object(_) | Ty::Function { .. } | Ty::Code(_) => true,
    }
}

fn is_of_package(ty: &Ty) -> bool {
    matches!(ty, Ty::Item(TypeKey::Std(id), _) if id.package != PackageId::STD)
}

/// What can run, and why there can be more.
#[derive(Default, Clone)]
pub(super) struct Running {
    pub(super) methods: Vec<Method>,
    pub(super) gaps: Vec<Doubt>,
    /// Types of values that the code of `std` gets from what it runs, and can drop: `x.clone()`, an `Item`.
    pub(super) made: Vec<Ty>,
    /// What code of `std` that was read drops, if the value was not moved away before. `None` if whoever asks has no place for
    /// it, and then such code counts as not read.
    pub(super) dropped: Option<Vec<Method>>,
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
    let path = std::iter::once("std").chain(path.split("::"));
    method_outside(path.map(str::to_string).collect(), name, runs)
}

/// The method of the trait at `path`, which is in another package.
fn method_outside(mut path: Vec<String>, name: &str, runs: Runs) -> Method {
    path.push(name.to_string());
    Method {
        declared: Declared::Outside(path),
        of_std: None,
        runs,
        by: Vec::new(),
        on: Ty::Open(None),
        of_trait: None,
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
            // The code compiles, so what it asks for every lifetime holds for each of them.
            let goal = goal.with_lives(&|_| Lives::NONE);
            let (ty, of_trait) = match solver.resolve_goal(&goal) {
                Goal::Has(ty, of_trait) => (solver.normal(&ty)?, of_trait),
                Goal::Equal(..) => continue,
                Goal::Unknown(doubt) => {
                    running.doubt([doubt]);
                    continue;
                }
            };
            // Any impl of all fits a type of which nothing is known. None is tried, as in `assemble_candidates`
            // (`rustc_trait_selection/src/traits/select/candidate_assembly.rs`).
            if let Ty::Open(id) = ty {
                running.doubt([Doubt::Type(id)]);
                continue;
            }
            let goal = ty.clone().has(of_trait.clone());
            if seen.contains(&goal) {
                continue;
            }
            seen.push(goal);
            // Without work left, no type gets a value any more, and each goal leads to longer ones.
            if seen.len() > MOST || solver.spent.work >= self.limits.work {
                running.doubt([Doubt::TooDeep]);
                return Ok(());
            }
            let TraitKey::Std(id) = of_trait.key else {
                running.doubt([Doubt::ForeignTrait(of_trait.key)]);
                continue;
            };
            let of = known.trait_of(id);
            if of.is_auto || of.std_path() == "marker::Sized" {
                continue;
            }
            running.made.extend(self.made_by(id, &ty, &of_trait));
            // Only the package of the trait or of one of these types can have the impl (`orphan_check_trait_ref` in
            // `rustc_next_trait_solver/src/coherence.rs`). A trait of a package is asked for by code of packages, and whoever
            // runs that has a gap for it.
            let has = |is: fn(&Ty) -> bool| ty.any(&mut { is }) || of_trait.any(&mut { is });
            let lists_runs = self.lists_runs();
            let can_be_ours = lists_runs || has(can_have_ours);
            if !can_be_ours && !(has(is_of_package) && id.package == PackageId::STD) {
                continue;
            }
            // `T: Copy` promises `Clone` too.
            next.extend(self.links.supertraits(&of_trait, &ty)?);
            let choice = solver.choose(&ty, &of_trait)?;
            if lists_runs {
                let by = match &choice {
                    Choice::Found { by, .. } => Some(by),
                    Choice::No | Choice::Maybe(_) => None,
                };
                self.steps_by(solver, (&ty, &of_trait), by, running)?;
            }
            if let Choice::Found {
                by: By::Impl(ImplKey::Std(key)),
                ..
            } = choice
                && let runs @ Runs::Package(_) = self.runs_outside(key)
            {
                let names = of.method_names();
                running.add(names.map(|name| method_outside(of.full_path(), name, runs.clone())));
                // What it runs in turn is code of packages too.
                if !can_be_ours {
                    continue;
                }
            }
            // `I: IntoIterator` promises that `I::IntoIter` has `next`.
            for name in of.assoc_names() {
                let value = AssocOf {
                    subject: ty.clone(),
                    of_trait: of_trait.clone(),
                    name: name.to_string(),
                };
                next.extend(known.assoc_bounds(id, &value));
            }
            match choice {
                Choice::Found { by, more, .. } => match by {
                    By::Impl(ImplKey::Own(id)) => self.all_of(id, &of.full_path(), running),
                    By::Bound if lists_runs => {}
                    By::Bound => self.all_open(id, running),
                    By::Language if known.is_function_trait(&of_trait.key) => match ty {
                        Ty::Code(code) => running.add([Method {
                            on: Ty::Code(code.clone()),
                            ..method_of_std("ops::FnOnce", "call_once", Runs::Code(code.id))
                        }]),
                        _ if lists_runs => {}
                        // A pointer: to which function, only the value says.
                        _ => self.all_open(id, running),
                    },
                    By::Impl(ImplKey::Std(_)) | By::Language => next.extend(more),
                },
                Choice::No => running.doubt([Doubt::NothingFits]),
                Choice::Maybe(doubts) => {
                    for id in self.own_fitting(solver, &ty, &of_trait)? {
                        self.all_of(id, &of.full_path(), running);
                    }
                    running.doubt(doubts);
                }
            }
        }
        Ok(())
    }

    /// The types of what the methods of a trait give to whoever calls them, as far as they come from the impl.
    fn made_by(&self, id: StdId, ty: &Ty, of_trait: &TraitRef) -> Vec<Ty> {
        let known = self.links.known;
        let own = ParamKey::SelfOf(Box::new(of_trait.key.clone()));
        let of = known.trait_of(id);
        let assoc = |name: &str| {
            Ty::Assoc(Box::new(AssocOf {
                subject: ty.clone(),
                of_trait: of_trait.clone(),
                name: name.to_string(),
            }))
        };
        // The list does not have all methods.
        if !known.is_whole() {
            return of.assoc_names().map(assoc).chain([ty.clone()]).collect();
        }
        let mut given = Vec::new();
        for at in 0..of.method_names().count() {
            let method = known.signature_of(StdItem::OfTrait(id, at as u32));
            self.owned(method.output, &mut given);
        }
        let has = |is: &dyn Fn(&Ty) -> bool| given.iter().any(|ty| ty.any(&mut |part| is(part)));
        let mut found = Vec::new();
        if has(&|part| matches!(part, Ty::Param(key) if *key == own)) {
            found.push(ty.clone());
        }
        let names = of.assoc_names().filter(|name| {
            has(&|part| matches!(part, Ty::Assoc(of) if of.name == **name && of.of_trait.key == of_trait.key))
        });
        found.extend(names.map(assoc));
        found
    }

    /// The impls of the package that can be the one of `of_trait` for `ty`.
    pub(super) fn own_fitting(
        &self,
        solver: &mut Solver<'_, 'a>,
        ty: &Ty,
        of_trait: &TraitRef,
    ) -> Result<Vec<ImplNodeId>, SynParserError> {
        let mut found = Vec::new();
        for def in self.own_about(&of_trait.key, ty) {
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
    pub(super) fn all_open(&self, id: StdId, running: &mut Running) {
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
                .map(|name| method_outside(of.full_path(), name, Runs::Open(key.clone()))),
        );
    }

    /// What a method of an impl runs that has no node.
    pub(super) fn runs_outside(&self, id: StdId) -> Runs {
        match id.package {
            PackageId::STD => Runs::Outside,
            package => Runs::Package(self.links.known.library_of(package).to_string()),
        }
    }

    /// Adds all methods of this impl of the trait at `path`, which is in another package.
    pub(super) fn all_of(&self, id: ImplNodeId, path: &[String], running: &mut Running) {
        let methods = self.links.impl_nodes[&id].methods.iter();
        running.add(methods.map(|method| {
            let runs = Runs::One(AssocId::Method(method.id));
            method_outside(path.to_vec(), &method.name, runs)
        }));
        running.doubt(self.unread.in_impls.get(&id).cloned());
    }
}
