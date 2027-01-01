//! What code of the standard library itself runs: each call, operator and drop in it, as functions of `std`.
//!
//! Such code is read once, and its parameters stay open. What a `T` can run there, whoever gives the `T` says: for a call of
//! `sort::<Key>`, the impl of `Ord` for `Key` is a step of the caller, and `sort` itself has none for it. So each step here
//! is known, or hides behind a `dyn`, a pointer or an `impl Shape`.

use std::{cell::RefCell, collections::HashMap, collections::HashSet};

use super::{
    ImplKey, Impls,
    handed::Running,
    known::{Code, Known, StdItem, StdRecord},
    methods::{CodeSite, Declared, Method, Runs},
    signature::Signature,
    solve::{By, Choice, Solver},
    text::Text,
    ty::{Arg, Const, Doubt, Goal, Leaf, ParamKey, PutIn, StdId, TraitKey, TraitRef, Ty, TypeKey},
};
use crate::error::SynParserError;

type Found<T> = Result<T, SynParserError>;

/// Something that code of `std` runs, and that `std` has.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum StdRun {
    /// This function. Of a trait, the default.
    One(StdItem),
    /// Any method of this impl, and each default of the trait.
    Impl(StdId),
    /// A method of this trait, or the drop. What is behind the type, whoever made the value knows.
    Behind(Ty, StdId),
}

/// Whether another type stands behind it, which it does not name.
fn hides(ty: &Ty) -> bool {
    matches!(ty, Ty::Object(_) | Ty::Opaque(..) | Ty::Function { .. })
}

/// Whether whoever gives the type arguments knows what `ty` is.
fn is_of_caller(ty: &Ty) -> bool {
    match ty {
        Ty::Param(key) => *key != ParamKey::Object,
        Ty::Assoc(of) => is_of_caller(&of.subject),
        _ => false,
    }
}

impl StdRun {
    pub(super) fn as_method(self) -> Method {
        Method {
            declared: Declared::Outside(Vec::new()),
            of_std: None,
            runs: Runs::Std(self),
            by: Vec::new(),
            on: Ty::Open(None),
            of_trait: None,
            output: Ty::Open(None),
        }
    }
}

impl<'a> Impls<'a> {
    /// Whether the code that asks is that of `std`, so that it is listed what runs there.
    pub fn has_steps(&self) -> bool {
        self.links.known.is_for_itself()
    }

    /// The impls of `std` that `ty: of_trait` can mean once the parameters in it are known. Of several that fit, rustc takes the
    /// most special one then (`specialization_graph::assoc_def`, `rustc_trait_selection/src/traits/specialize`).
    fn std_fitting(
        &self,
        solver: &mut Solver<'_, 'a>,
        ty: &Ty,
        of_trait: &TraitRef,
    ) -> Found<Vec<StdId>> {
        let of_types: RefCell<HashSet<ParamKey>> = RefCell::default();
        let mut note = |part: &Ty| {
            if let Ty::Param(key) = part {
                of_types.borrow_mut().insert(key.clone());
            }
            false
        };
        ty.any(&mut note);
        of_trait.any(&mut note);
        let of_types = of_types.into_inner();

        let mark = solver.mark();
        let vars: RefCell<HashMap<ParamKey, Arg>> = RefCell::default();
        let found = {
            let with = RefCell::new(&mut *solver);
            let open = |leaf: Leaf<'_>| match leaf {
                Leaf::Param(key) => {
                    let mut vars = vars.borrow_mut();
                    let var = vars.entry(key.clone()).or_insert_with(|| {
                        let of = match of_types.contains(key) {
                            true => Arg::Type(Ty::Open(None)),
                            false => Arg::Const(Const::Param(key.clone())),
                        };
                        with.borrow_mut().new_var_for(&of)
                    });
                    Some(var.clone())
                }
                Leaf::Var(_) | Leaf::ConstVar(_) => None,
            };
            (ty.replace(&open), of_trait.replace(&open))
        };
        let (ty, of_trait) = found;
        let mut fitting = Vec::new();
        for def in self.of_trait(&of_trait.key, &ty) {
            let ImplKey::Std(id) = def.key else {
                continue;
            };
            let mark = solver.mark();
            if !def.is_negative && solver.fit(def, &ty, &of_trait)?.is_some() {
                fitting.push(id);
            }
            solver.undo(mark);
        }
        solver.undo(mark);
        Ok(fitting)
    }

    /// Adds what answers `ty: of_trait`, which is no bound of the code: with `by`, the impl that the types here mean.
    pub(super) fn steps_by(
        &self,
        solver: &mut Solver<'_, 'a>,
        (ty, of_trait): (&Ty, &TraitRef),
        by: Option<&By>,
        running: &mut Running,
    ) -> Found<()> {
        let TraitKey::Std(id) = of_trait.key else {
            return Ok(());
        };
        if hides(ty) && !matches!(by, Some(By::Impl(_))) {
            running.add([StdRun::Behind(ty.without_vars(), id).as_method()]);
            return Ok(());
        }
        if let Some(By::Bound | By::Language) = by {
            return Ok(());
        }
        for id in self.std_fitting(solver, ty, of_trait)? {
            running.add([StdRun::Impl(id).as_method()]);
        }
        Ok(())
    }

    /// Adds what a call of the method `at` of this trait of `std` runs. Returns what is still to be asked.
    pub(super) fn steps_of_method(
        &self,
        solver: &mut Solver<'_, 'a>,
        (ty, of_trait): (&Ty, &TraitRef),
        (id, at): (StdId, usize),
        running: &mut Running,
    ) -> Found<Vec<Goal>> {
        let known = self.links.known;
        let choice = solver.choose(ty, of_trait)?;
        let Choice::Found {
            by: By::Impl(ImplKey::Std(_)),
            more,
            ..
        } = choice
        else {
            return Ok(vec![ty.clone().has(of_trait.clone())]);
        };
        let name = known.trait_of(id).method_names().nth(at);
        let name = name.expect("the trait has it");
        for own in self.std_fitting(solver, ty, of_trait)? {
            match known.method_of_impl(own, name) {
                Some(item) => running.add([StdRun::One(item).as_method()]),
                // The default can run all else that the impl has.
                None => running.add(
                    [
                        StdRun::One(StdItem::OfTrait(id, at as u32)),
                        StdRun::Impl(own),
                    ]
                    .map(StdRun::as_method),
                ),
            }
        }
        Ok(more)
    }

    /// As `Impls::run_as`, of a call in `std`. Returns the types of what the caller alone knows that it can drop.
    pub(super) fn steps_of_call(
        &self,
        solver: &mut Solver<'_, 'a>,
        (item, of): (StdItem, &Signature),
        mut goals: Vec<Goal>,
        put: PutIn<'_>,
        running: &mut Running,
    ) -> Found<Vec<Ty>> {
        match (item, goals.first()) {
            (StdItem::OfTrait(id, at), Some(Goal::Has(ty, of_trait))) => {
                let (ty, of_trait) = (solver.normal(ty)?, of_trait.clone());
                let more =
                    self.steps_of_method(solver, (&ty, &of_trait), (id, at as usize), running)?;
                goals.splice(..1, more);
            }
            (StdItem::OfTrait(..), _) => running.doubt([Doubt::Signature(item)]),
            _ if item.is_const() => {}
            _ => running.add([StdRun::One(item).as_method()]),
        }
        self.through(solver, goals, running)?;

        let declared = self.links.known.signature_of(item);
        let written = declared.inputs.into_iter().flatten();
        let mut dropped = Vec::new();
        for ty in declared.receiver.into_iter().chain(written) {
            self.owned(ty, &mut dropped);
        }
        debug_assert_eq!(of.names.len(), of.values.len());
        dropped.retain(is_of_caller);
        let dropped = dropped.iter().map(|ty| ty.replace(put));
        Ok(dropped.chain(std::mem::take(&mut running.made)).collect())
    }

    /// What `a..=b` calls. All other ranges are made without a call (`LangItem::RangeInclusiveNew` of rustc).
    pub fn step_of_range(&self) -> Option<StdRun> {
        let known = self.links.known;
        let range = Some(TypeKey::Std(known.type_named("ops::RangeInclusive")));
        let own = known.std().impls.iter().filter(|def| {
            let of = match &def.self_type {
                Ty::Item(key, _) => Some(key.clone()),
                _ => None,
            };
            def.of_trait.is_none() && of == range
        });
        let mut items = own.filter_map(|def| match def.key {
            ImplKey::Std(id) => known.method_of_impl(id, "new"),
            ImplKey::Own(_) => None,
        });
        items.next().map(StdRun::One)
    }

    /// What the pattern `"a"` calls (`non_scalar_compare` of rustc). Other patterns are compared without a call.
    pub fn step_of_text(&self) -> Option<StdRun> {
        let known = self.links.known;
        let equal = TraitKey::Std(known.trait_named("cmp::PartialEq"));
        let text = Ty::Builtin("str");
        let mut own = known.std().impls.iter().filter(|def| {
            let of_trait = def.of_trait.as_ref();
            let is_equal =
                of_trait.is_some_and(|of| of.key == equal && of.args == [Arg::Type(text.clone())]);
            is_equal && def.self_type == text
        });
        own.find_map(|def| match def.key {
            ImplKey::Std(id) => known.method_of_impl(id, "eq").map(StdRun::One),
            ImplKey::Own(_) => None,
        })
    }

    /// The call of a value of this type, of which the type does not say whose code it has.
    pub fn call_behind(&self, ty: &Ty) -> StdRun {
        StdRun::Behind(
            ty.without_vars(),
            self.links.known.trait_named("ops::FnOnce"),
        )
    }

    /// What runs for these methods of `std`, and the doubts that only whoever gives the type arguments can settle are left out.
    pub fn std_runs<'m>(
        &self,
        methods: impl Iterator<Item = &'m Method>,
        doubts: impl Iterator<Item = &'m Doubt>,
    ) -> (Vec<StdRun>, Vec<Doubt>) {
        let mut runs: Vec<_> = methods
            .filter_map(|method| match &method.runs {
                Runs::Std(run) => Some(run.clone()),
                _ => None,
            })
            .collect();
        let drop = self.links.known.trait_named("ops::Drop");
        let mut gaps = Vec::new();
        for doubt in doubts {
            match doubt {
                Doubt::Dropped(ty) if is_of_caller(ty) => {}
                Doubt::Dropped(ty) if hides(ty) || matches!(ty, Ty::Item(..)) => {
                    runs.push(StdRun::Behind(ty.without_vars(), drop));
                }
                doubt => gaps.push(doubt.clone()),
            }
        }
        (runs, gaps)
    }
}

impl CodeSite<'_> {
    /// Whether whoever calls the function at this place answers the step, or it is none: a trait such as `Destruct` has nothing
    /// that runs.
    fn is_answered(&self, run: &StdRun, known: &Known) -> bool {
        let StdRun::Behind(ty, id) = run else {
            return false;
        };
        let mut ty = ty;
        while let Ty::Assoc(of) = ty {
            ty = &of.subject;
        }
        let of = known.trait_of(*id);
        matches!(ty, Ty::Opaque(id, _) if self.arguments.contains(id))
            || (of.std_path().starts_with("marker::") && of.method_names().next().is_none())
    }
}

impl Impls<'_> {
    /// Without those that the caller of the function at `site` answers.
    pub fn without_answered(&self, site: &CodeSite<'_>, runs: &mut Vec<StdRun>) {
        runs.retain(|run| !site.is_answered(run, self.links.known));
    }
}

impl StdRecord {
    /// The functions that a step means. None for one that hides behind a type.
    pub fn functions_of(&self, run: &StdRun) -> Vec<StdItem> {
        match run {
            StdRun::One(item) => vec![*item],
            StdRun::Impl(id) => self.0.methods_with_defaults(*id),
            StdRun::Behind(..) => Vec::new(),
        }
    }

    /// The methods of the trait of a [`StdRun::Behind`].
    pub fn names_behind(&self, run: &StdRun) -> Vec<String> {
        let StdRun::Behind(_, id) = run else {
            return Vec::new();
        };
        let names = self.0.trait_of(*id).method_names();
        names.map(str::to_string).collect()
    }

    /// The path of each type, and whether it has an own `Drop`.
    pub fn types_with_drop(&self) -> Vec<(&str, bool)> {
        let drop = self.0.trait_named("ops::Drop");
        let std = self.0.std();
        let impls = std.impls.iter().filter(|def| {
            let of = def.of_trait.as_ref().map(|of| &of.key);
            of == Some(&TraitKey::Std(drop))
        });
        let dropped = impls.filter_map(|def| match def.self_type {
            Ty::Item(TypeKey::Std(id), _) => Some(id.at()),
            _ => None,
        });
        let dropped: HashSet<_> = dropped.collect();
        let types = std.types.iter().enumerate();
        types
            .map(|(at, of)| (of.std_path(), dropped.contains(&at)))
            .collect()
    }

    /// What the function asks for of types that are no parameter: `Box<T>: Default`. Whoever calls it knows the impl. The
    /// type and the last name of the trait.
    pub fn asked_of_caller(&self, item: StdItem) -> Vec<(String, String)> {
        let known = &self.0;
        let around = match item {
            StdItem::OfImpl(id, _) | StdItem::ConstOfImpl(id, _) => &known.impl_of(id).asks[..],
            _ => &[],
        };
        let own = |_| "?".to_string();
        let asks = around.iter().chain(known.signature_of(item).asks);
        let asked = asks.filter_map(|goal| match goal {
            Goal::Has(ty, of_trait) if !matches!(ty, Ty::Param(_)) => {
                let TraitKey::Std(id) = of_trait.key else {
                    return None;
                };
                let name = known.trait_of(id).std_path().rsplit("::").next()?;
                Some((Text { known, own: &own }.ty(ty), name.to_string()))
            }
            _ => None,
        });
        asked.collect()
    }

    /// Whether the function has code: not one of C or of the compiler, nor one that each impl has to give.
    pub fn has_code(&self, item: StdItem) -> bool {
        self.0.code_of(item) == Some(Code::NotRead)
    }

    /// For whoever checks or shows a step.
    pub fn text_of(&self, run: &StdRun) -> String {
        let known = &self.0;
        let own = |_| "?".to_string();
        let text = |ty: &Ty| Text { known, own: &own }.ty(ty);
        match run {
            StdRun::One(item) => known.text_of_item(*item, &text),
            StdRun::Impl(id) => format!("{}::*", known.text_of_impl(*id, &text)),
            StdRun::Behind(ty, id) => {
                format!("{} behind {}", known.trait_of(*id).shown(), text(ty))
            }
        }
    }
}
