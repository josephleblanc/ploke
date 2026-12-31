//! What the solver asks of the program. The numbers of [`Def`] lead into [`Program`].

use std::cell::{Cell, RefCell};
use std::fmt;

use rustc_index::bit_set::DenseBitSet;
use rustc_next_trait_solver::solve::evaluate_root_goal_for_proof_tree_raw_provider;
use rustc_type_ir::inherent::{self, SliceLike};
use rustc_type_ir::ir_print::IrPrint;
use rustc_type_ir::lang_items::{
    SolverAdtLangItem, SolverProjectionLangItem, SolverTraitLangItem as Lang,
};
use rustc_type_ir::predicates::{Clause, Predicate};
use rustc_type_ir::search_graph::{GlobalCache, RequiredDepth};
use rustc_type_ir::solve::{CanonicalInputData, ExternalConstraintsData, QueryResult, inspect};
use rustc_type_ir::{
    self as ty, Binder, CanonicalParamEnvCache, CollectAndApply, Const, EarlyBinder,
    FlagComputation, IncludeSizedImplicitBounds, Interner, Movability, Region, RegionKind,
    TypeFoldable, VisitorResult, WithCachedTypeInfo,
};

use super::infer::Solver;
use super::program::{Adt, Program, static_region};
use super::types::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Cx;

#[derive(Default)]
struct Caches {
    /// The answers, without and with the impls that were not read.
    goals: [RefCell<GlobalCache<Cx>>; 2],
    envs: RefCell<CanonicalParamEnvCache<Cx>>,
}

thread_local! {
    static PROGRAM: Cell<Option<&'static Program>> = const { Cell::new(None) };
    static CACHES: Caches = Caches::default();
}

impl Cx {
    pub fn program(self) -> &'static Program {
        PROGRAM.get().expect("a program is set before any question")
    }

    pub fn set(self, program: &'static Program) {
        PROGRAM.set(Some(program));
        CACHES.with(|own| own.envs.take());
        self.forget();
    }

    /// Without the answers so far, for the time of a single question.
    pub fn forget(self) {
        CACHES.with(|own| {
            own.goals[0].take();
            own.goals[1].take();
        });
    }

    pub fn identity_of(self, def: Def) -> List<GenericArg> {
        self.program().params_of(def)
    }
}

impl<T> IrPrint<T> for Cx {
    fn print(_: &T, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(std::any::type_name::<T>())
    }
    fn print_debug(value: &T, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        Self::print(value, f)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Generics(usize);

impl inherent::GenericsOf<Cx> for Generics {
    fn count(&self) -> usize {
        self.0
    }
    fn param_region_def_id(self, _: Cx, _: Param) -> Def {
        unreachable!("lifetimes are no parameters here")
    }
}

const INVARIANT: [ty::Variance; 64] = [ty::Variance::Invariant; 64];

type Clauses2 = List<Clause<Cx>>;

fn early<T>(value: T) -> EarlyBinder<Cx, T> {
    EarlyBinder::bind_unchecked(value)
}

impl Interner for Cx {
    type DefId = Def;
    type LocalDefId = Def;
    type TraitId = Def;
    type ForeignId = Def;
    type FunctionId = Def;
    type ClosureId = Def;
    type CoroutineClosureId = Def;
    type CoroutineId = Def;
    type AdtId = Def;
    type ImplId = Def;
    type AnonConstId = Def;
    type TraitAssocTyId = Def;
    type TraitAssocConstId = Def;
    type TraitAssocTermId = Def;
    type OpaqueTyId = Def;
    type LocalOpaqueTyId = Def;
    type FreeTyAliasId = Def;
    type FreeConstAliasId = Def;
    type FreeTermAliasId = Def;
    type ImplOrTraitAssocTyId = Def;
    type ImplOrTraitAssocConstId = Def;
    type ImplOrTraitAssocTermId = Def;
    type InherentAssocTyId = Def;
    type InherentAssocConstId = Def;
    type InherentAssocTermId = Def;
    type Span = Nothing;
    type ObligationCause = Nothing;
    type GenericArgs = List<GenericArg>;
    type GenericArgsSlice<'a> = &'a [GenericArg];
    type GenericArg = GenericArg;
    type Term = Term;
    type BoundVarKinds = List<ty::BoundVariableKind<Cx>>;
    type TypingEnv = Nothing;
    type PredefinedOpaques = List<HiddenOpaque>;
    fn mk_predefined_opaques_in_body(self, data: &[HiddenOpaque]) -> List<HiddenOpaque> {
        list(data)
    }
    type LocalDefIds = List<Def>;
    type CanonicalVarKinds = List<ty::CanonicalVarKind<Cx>>;
    fn mk_canonical_var_kinds(
        self,
        kinds: &[ty::CanonicalVarKind<Cx>],
    ) -> List<ty::CanonicalVarKind<Cx>> {
        list(kinds)
    }
    type ExternalConstraints = In<ExternalConstraintsData<Cx>>;
    fn mk_external_constraints(
        self,
        data: ExternalConstraintsData<Cx>,
    ) -> Self::ExternalConstraints {
        data.stored()
    }
    type DepNodeIndex = ();
    type Tracked<T: fmt::Debug + Clone> = T;
    fn mk_tracked<T: fmt::Debug + Clone>(self, data: T, (): ()) -> T {
        data
    }
    fn get_tracked<T: fmt::Debug + Clone>(self, tracked: &T) -> T {
        tracked.clone()
    }
    fn with_cached_task<T>(self, task: impl FnOnce() -> T) -> (T, ()) {
        (task(), ())
    }
    type Ty = Ty;
    type Tys = List<Ty>;
    type FnInputTys = &'static [Ty];
    type ParamTy = Param;
    type Symbol = Symbol;
    type ErrorGuaranteed = Nothing;
    type BoundExistentialPredicates = List<Existential>;
    type AllocId = Nothing;
    type Pat = Nothing;
    type PatList = List<Nothing>;
    type Safety = IsSafe;
    type Consts = List<Const<Cx>>;
    type ParamConst = Param;
    type ValueConst = Value;
    type ExprConst = Nothing;
    type ValTree = Leaf;
    type ScalarInt = Leaf;
    type Scalar = Leaf;
    type EarlyParamRegion = Param;
    type LateParamRegionKind = Param;
    type InternedRegionKind = In<RegionKind<Cx>>;
    type InternedConstKind = In<WithCachedTypeInfo<ty::ConstKind<Cx>>>;
    type InternedPredicateKind = In<Held>;
    type RegionAssumptions = List<Outlives>;
    type ParamEnv = Env;
    type Clauses = Clauses;
    fn intern_predicate(self, predicate: Binder<Cx, ty::PredicateKind<Cx>>) -> Predicate<Cx> {
        let flags = FlagComputation::for_predicate(predicate);
        let held = WithCachedTypeInfo {
            internee: predicate,
            flags: flags.flags,
            outer_exclusive_binder: flags.outer_exclusive_binder,
        };
        Predicate(held.stored())
    }
    fn with_global_cache<R>(self, act: impl FnOnce(&mut GlobalCache<Cx>) -> R) -> R {
        let at = self.program().has_hidden.get() as usize;
        CACHES.with(|own| act(&mut own.goals[at].borrow_mut()))
    }
    fn with_canonical_param_env_cache<R>(
        self,
        act: impl FnOnce(&mut CanonicalParamEnvCache<Cx>) -> R,
    ) -> R {
        CACHES.with(|own| act(&mut own.envs.borrow_mut()))
    }
    fn assert_evaluation_is_concurrent(&self) {
        unreachable!("one thread")
    }
    fn expand_abstract_consts<T: TypeFoldable<Cx>>(self, value: T) -> T {
        value
    }
    type GenericsOf = Generics;
    fn generics_of(self, def: Def) -> Generics {
        Generics(self.identity_of(def).len())
    }
    type VariancesOf = &'static [ty::Variance];
    fn variances_of(self, def: Def) -> &'static [ty::Variance] {
        &INVARIANT[..self.identity_of(def).len()]
    }
    fn opt_alias_variances(
        self,
        kind: impl Into<ty::AliasTermKind<Cx>>,
    ) -> Option<&'static [ty::Variance]> {
        match kind.into() {
            ty::AliasTermKind::OpaqueTy { def_id } => Some(self.variances_of(def_id)),
            _ => None,
        }
    }
    fn type_of(self, def: Def) -> EarlyBinder<Cx, Ty> {
        let program = self.program();
        early(match def {
            Def::Assoc(of, at) => {
                let assoc = program.trait_at(of).assoc.borrow()[at as usize];
                let default = assoc.default.get().copied().flatten();
                default.expect("asked only for a default that is there")
            }
            Def::Given(of, at) => program.impl_at(of).assoc[at as usize].1,
            // What stands behind an `impl Trait` is not looked at: its goals are answered from its bounds.
            Def::Opaque(_) => program.open_type(program.symbol("the type behind an `impl`"), 0),
            other => unreachable!("no type of {other:?}"),
        })
    }
    fn type_of_opaque_hir_typeck(self, def: Def) -> EarlyBinder<Cx, Ty> {
        self.type_of(def)
    }
    fn is_direct_const(self, _: ty::AliasConstKind<Cx>) -> bool {
        false
    }
    fn const_of_item(self, _: ty::AliasConstKind<Cx>) -> Option<EarlyBinder<Cx, Const<Cx>>> {
        None
    }
    fn anon_const_kind(self, _: Def) -> ty::AnonConstKind {
        ty::AnonConstKind::NonTypeSystemAnon
    }
    fn def_span(self, _: Def) -> Nothing {
        Nothing
    }
    type AdtDef = Adt;
    fn adt_def(self, def: Def) -> Adt {
        match def {
            Def::Type(number) => Adt(self.program().type_at(number)),
            other => unreachable!("not a type: {other:?}"),
        }
    }
    fn trait_ref_and_own_args_for_alias<'a>(
        self,
        def: Def,
        args: &'a List<GenericArg>,
    ) -> (ty::TraitRef<Cx>, &'a [GenericArg]) {
        let of = self.projection_parent(def);
        (ty::TraitRef::new_from_args(self, of, *args), &[])
    }
    fn mk_args(self, args: &[GenericArg]) -> List<GenericArg> {
        list(args)
    }
    fn mk_args_from_iter<I, T>(self, args: I) -> T::Output
    where
        I: Iterator<Item = T>,
        T: CollectAndApply<GenericArg, List<GenericArg>>,
    {
        T::collect_and_apply(args, list)
    }
    fn check_alias_term_args_compatible(
        self,
        _: ty::AliasTermKind<Cx>,
        _: List<GenericArg>,
    ) -> bool {
        true
    }
    fn debug_assert_args_compatible(self, _: Def, _: List<GenericArg>) {}
    fn debug_assert_alias_term_args_compatible(
        self,
        _: ty::AliasTermKind<Cx>,
        _: List<GenericArg>,
    ) {
    }
    fn debug_assert_existential_args_compatible(self, _: Def, _: List<GenericArg>) {}
    fn mk_type_list_from_iter<I, T>(self, args: I) -> T::Output
    where
        I: Iterator<Item = T>,
        T: CollectAndApply<Ty, List<Ty>>,
    {
        T::collect_and_apply(args, list)
    }
    fn mk_ct_from_kind(self, kind: ty::ConstKind<Cx>) -> Const<Cx> {
        let flags = FlagComputation::for_const_kind(&kind);
        let held = WithCachedTypeInfo {
            internee: kind,
            flags: flags.flags,
            outer_exclusive_binder: flags.outer_exclusive_binder,
        };
        Const(held.stored())
    }
    fn projection_parent(self, def: Def) -> Def {
        match def {
            Def::Assoc(of, _) => Def::Trait(of),
            other => unreachable!("not an associated type: {other:?}"),
        }
    }
    fn impl_or_trait_assoc_term_parent(self, def: Def) -> Def {
        match def {
            Def::Given(of, _) => Def::Impl(of),
            other => self.projection_parent(other),
        }
    }
    fn inherent_alias_term_parent(self, _: Def) -> Def {
        unreachable!("no associated types without a trait")
    }
    fn recursion_limit(self) -> usize {
        128
    }
    type Features = Nothing;
    fn features(self) -> Nothing {
        Nothing
    }
    fn assumptions_on_binders_any(self) -> bool {
        false
    }
    fn assumptions_on_binders_full(self) -> bool {
        false
    }
    fn assumptions_on_binders_min_coroutines(self) -> bool {
        false
    }
    fn renormalize_rigid_aliases(self) -> bool {
        false
    }
    fn erase_and_anonymize_regions<T: TypeFoldable<Cx>>(self, value: T) -> T {
        value
    }
    fn const_eval_resolve_for_typeck(
        self,
        _: Nothing,
        _: ty::AliasConst<Cx>,
        _: Nothing,
    ) -> ty::ConstEvalResult<Cx> {
        // The answer stays open.
        Err(ty::ConstEvalErr::TooGeneric)
    }
    fn coroutine_hidden_types(
        self,
        _: Def,
    ) -> EarlyBinder<Cx, Binder<Cx, ty::CoroutineWitnessTypes<Cx>>> {
        unreachable!("no coroutines")
    }
    fn fn_sig(self, _: Def) -> EarlyBinder<Cx, Binder<Cx, ty::FnSig<Cx>>> {
        unreachable!("no types of functions")
    }
    fn coroutine_movability(self, _: Def) -> Movability {
        unreachable!("no coroutines")
    }
    fn coroutine_for_closure(self, _: Def) -> Def {
        unreachable!("no coroutines")
    }
    fn generics_require_sized_self(self, _: Def) -> bool {
        false
    }
    /// The bounds of an associated type or of an `impl Trait`.
    fn item_bounds(self, def: Def) -> EarlyBinder<Cx, impl IntoIterator<Item = Clause<Cx>>> {
        early(self.item_self_bounds(def).skip_binder().into_iter())
    }
    fn item_self_bounds(self, def: Def) -> EarlyBinder<Cx, impl IntoIterator<Item = Clause<Cx>>> {
        let program = self.program();
        let bounds: Clauses2 = match def {
            Def::Assoc(of, at) => {
                let assoc = program.trait_at(of).assoc.borrow()[at as usize];
                assoc.bounds.get().copied().unwrap_or_default()
            }
            Def::Opaque(of) => program
                .opaque_at(of)
                .bounds
                .get()
                .copied()
                .unwrap_or_default(),
            other => unreachable!("no bounds of {other:?}"),
        };
        let all = rustc_type_ir::elaborate::elaborate(self, bounds.iter());
        early(all.collect::<Vec<_>>())
    }
    fn item_non_self_bounds(self, _: Def) -> EarlyBinder<Cx, impl IntoIterator<Item = Clause<Cx>>> {
        early(Clauses2::default().iter())
    }
    fn clauses_of(self, def: Def) -> EarlyBinder<Cx, impl IntoIterator<Item = Clause<Cx>>> {
        self.own_clauses_of(def)
    }
    fn own_clauses_of(self, def: Def) -> EarlyBinder<Cx, impl IntoIterator<Item = Clause<Cx>>> {
        let program = self.program();
        early(match def {
            Def::Impl(of) => program.impl_at(of).asks.iter(),
            Def::Trait(of) => {
                let above = program.trait_at(of).above.get().copied();
                above.unwrap_or_default().iter()
            }
            Def::Assoc(..) | Def::Given(..) | Def::Opaque(_) | Def::Type(_) => {
                Clauses2::default().iter()
            }
            other => unreachable!("no clauses of {other:?}"),
        })
    }
    fn explicit_super_clauses_of(
        self,
        def: Def,
    ) -> EarlyBinder<Cx, impl IntoIterator<Item = (Clause<Cx>, Nothing)>> {
        self.explicit_implied_clauses_of(def)
    }
    fn explicit_implied_clauses_of(
        self,
        def: Def,
    ) -> EarlyBinder<Cx, impl IntoIterator<Item = (Clause<Cx>, Nothing)>> {
        let above = self.program().trait_of(def).above.get().copied();
        early(
            above
                .unwrap_or_default()
                .iter()
                .map(|clause| (clause, Nothing)),
        )
    }
    fn impl_super_outlives(self, _: Def) -> EarlyBinder<Cx, impl IntoIterator<Item = Clause<Cx>>> {
        early(Clauses2::default().iter())
    }
    fn supertrait_def_ids(self, def: Def) -> impl Iterator<Item = Def> {
        let mut all = vec![def];
        let mut next = 0;
        while let Some(def) = all.get(next) {
            next += 1;
            let above = self.program().trait_of(*def).above.get().copied();
            for clause in above.unwrap_or_default().iter() {
                if let ty::ClauseKind::Trait(of) = clause.kind().skip_binder()
                    && !all.contains(&of.def_id())
                {
                    all.push(of.def_id());
                }
            }
        }
        all.into_iter()
    }
    fn impl_is_const(self, _: Def) -> bool {
        false
    }
    fn fn_is_const(self, _: Def) -> bool {
        false
    }
    fn closure_is_const(self, _: Def) -> bool {
        false
    }
    fn alias_has_const_conditions(self, _: Def) -> bool {
        false
    }
    fn const_conditions(
        self,
        _: Def,
    ) -> EarlyBinder<Cx, impl IntoIterator<Item = Binder<Cx, ty::TraitRef<Cx>>>> {
        early(None)
    }
    fn explicit_implied_const_bounds(
        self,
        _: Def,
    ) -> EarlyBinder<Cx, impl IntoIterator<Item = Binder<Cx, ty::TraitRef<Cx>>>> {
        early(None)
    }
    fn impl_self_is_guaranteed_unsized(self, _: Def) -> bool {
        false
    }
    fn has_target_features(self, _: Def) -> bool {
        false
    }
    fn require_projection_lang_item(self, item: SolverProjectionLangItem) -> Def {
        unreachable!("no question about {item:?}")
    }
    fn require_trait_lang_item(self, item: Lang) -> Def {
        self.program().lang(item)
    }
    fn require_adt_lang_item(self, item: SolverAdtLangItem) -> Def {
        unreachable!("no question about {item:?}")
    }
    fn is_projection_lang_item(self, _: Def, _: SolverProjectionLangItem) -> bool {
        false
    }
    fn is_trait_lang_item(self, def: Def, item: Lang) -> bool {
        self.as_trait_lang_item(def) == Some(item)
    }
    fn is_default_trait(self, def: Def) -> bool {
        self.is_sizedness_trait(def)
    }
    fn is_implicit_trait(self, def: Def, sized: IncludeSizedImplicitBounds) -> bool {
        matches!(sized, IncludeSizedImplicitBounds::Yes) && self.is_sizedness_trait(def)
    }
    fn is_sizedness_trait(self, def: Def) -> bool {
        matches!(
            self.as_trait_lang_item(def),
            Some(Lang::Sized | Lang::MetaSized)
        )
    }
    fn as_projection_lang_item(self, _: Def) -> Option<SolverProjectionLangItem> {
        None
    }
    fn as_trait_lang_item(self, def: Def) -> Option<Lang> {
        self.program().trait_of(def).lang
    }
    fn as_adt_lang_item(self, _: Def) -> Option<SolverAdtLangItem> {
        None
    }
    fn associated_type_def_ids(self, def: Def) -> impl IntoIterator<Item = Def> {
        let Def::Trait(of) = def else {
            unreachable!("not a trait: {def:?}")
        };
        let count = self.program().trait_at(of).assoc.borrow().len() as u32;
        (0..count).map(move |at| Def::Assoc(of, at))
    }
    fn for_each_impl_reject_via_simplified_self_ty<R: VisitorResult>(
        self,
        of: ty::TraitRef<Cx>,
        mut act: impl FnMut(Def) -> R,
    ) -> R {
        for def in self.program().each_impl(of) {
            rustc_type_ir::try_visit!(act(def));
        }
        R::output()
    }
    fn for_each_blanket_impl<R: VisitorResult>(self, def: Def, mut act: impl FnMut(Def) -> R) -> R {
        let all = self.program().trait_of(def).blanket.borrow().clone();
        for def in all {
            rustc_type_ir::try_visit!(act(def));
        }
        R::output()
    }
    fn has_item_definition(self, def: Def) -> bool {
        match def {
            Def::Given(..) => true,
            Def::Assoc(of, at) => {
                let assoc = self.program().trait_at(of).assoc.borrow()[at as usize];
                assoc.default.get().copied().flatten().is_some()
            }
            other => unreachable!("not an associated type: {other:?}"),
        }
    }
    /// The only two impls that can be about the same type in a program that compiles, without `specialization`.
    fn impl_specializes(self, _: Def, _: Def) -> bool {
        false
    }
    fn impl_is_default(self, _: Def) -> bool {
        false
    }
    fn impl_trait_ref(self, def: Def) -> EarlyBinder<Cx, ty::TraitRef<Cx>> {
        early(self.program().impl_of(def).header)
    }
    fn impl_polarity(self, def: Def) -> ty::ImplPolarity {
        match self.program().impl_of(def).is_negative {
            true => ty::ImplPolarity::Negative,
            false => ty::ImplPolarity::Positive,
        }
    }
    fn is_fully_generic_for_reflection(self, _: Def) -> bool {
        false
    }
    fn trait_is_auto(self, def: Def) -> bool {
        self.program().trait_of(def).is_auto
    }
    fn trait_is_marker(self, _: Def) -> bool {
        false
    }
    fn trait_is_coinductive(self, def: Def) -> bool {
        self.trait_is_auto(def) || self.is_sizedness_trait(def)
    }
    fn trait_is_alias(self, _: Def) -> bool {
        false
    }
    fn trait_is_dyn_compatible(self, _: Def) -> bool {
        // Each `dyn` is written in a program that compiles.
        true
    }
    fn trait_is_fundamental(self, _: Def) -> bool {
        false
    }
    fn trait_is_unsafe(self, _: Def) -> bool {
        false
    }
    fn delay_bug(self, text: impl ToString) -> Nothing {
        self.program().lose(&text.to_string());
        Nothing
    }
    fn span_delayed_bug(self, _: Nothing, text: impl ToString) -> Nothing {
        self.delay_bug(text)
    }
    fn is_general_coroutine(self, _: Def) -> bool {
        false
    }
    fn coroutine_is_async(self, _: Def) -> bool {
        false
    }
    fn coroutine_is_gen(self, _: Def) -> bool {
        false
    }
    fn coroutine_is_async_gen(self, _: Def) -> bool {
        false
    }
    type UnsizingParams = Box<DenseBitSet<u32>>;
    fn unsizing_params_for_adt(self, _: Def) -> Box<DenseBitSet<u32>> {
        unreachable!("no question about unsizing")
    }
    fn anonymize_bound_vars<T: TypeFoldable<Cx>>(self, value: Binder<Cx, T>) -> Binder<Cx, T> {
        value
    }
    fn opaque_types_defined_by(self, _: Def) -> List<Def> {
        List::default()
    }
    fn opaque_types_and_coroutines_defined_by(self, _: Def) -> List<Def> {
        List::default()
    }
    type Probe = In<inspect::Probe<Cx>>;
    fn mk_probe(self, probe: inspect::Probe<Cx>) -> Self::Probe {
        In(Box::leak(Box::new(probe)))
    }
    fn evaluate_root_goal_for_proof_tree_raw(
        self,
        goal: Self::CanonicalInput,
        depth: usize,
    ) -> (QueryResult<Cx>, Self::Probe, RequiredDepth) {
        evaluate_root_goal_for_proof_tree_raw_provider::<Solver, Cx>(self, goal, depth)
    }
    fn item_name(self, _: Def) -> Symbol {
        Symbol("")
    }
    fn get_re_static_lifetime(self) -> Region<Cx> {
        static_region()
    }
    fn intern_re_var(self, var: ty::RegionVid) -> Region<Cx> {
        Region(RegionKind::ReVar(var).stored())
    }
    fn intern_region(self, kind: RegionKind<Cx>) -> Region<Cx> {
        Region(kind.stored())
    }
    fn intern_bound_region(
        self,
        binder: ty::DebruijnIndex,
        region: ty::BoundRegion<Cx>,
    ) -> Region<Cx> {
        Region(RegionKind::ReBound(ty::BoundVarIndexKind::Bound(binder), region).stored())
    }
    fn intern_canonical_bound(self, var: ty::BoundVar) -> Region<Cx> {
        let kind = ty::BoundRegionKind::Anon;
        let region = ty::BoundRegion { var, kind };
        Region(RegionKind::ReBound(ty::BoundVarIndexKind::Canonical, region).stored())
    }
    fn intern_valtree(self, kind: ty::ValTreeKind<Cx>) -> Leaf {
        match kind {
            ty::ValTreeKind::Leaf(leaf) => leaf,
            ty::ValTreeKind::Branch(_) => unreachable!("only plain values"),
        }
    }
    type CanonicalInput = In<CanonicalInputData<Cx>>;
    fn mk_canonical_input(self, data: CanonicalInputData<Cx>) -> Self::CanonicalInput {
        data.stored()
    }
    fn const_zst(self) -> Leaf {
        unreachable!("only plain values")
    }
}
