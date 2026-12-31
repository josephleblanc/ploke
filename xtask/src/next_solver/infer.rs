//! The unknowns while a question is answered. Lifetimes are all `'static`: none of our questions is about them.

use std::cell::RefCell;
use std::fmt::Debug;
use std::ops::Deref;
use std::range::RangeInclusive;

use rustc_next_trait_solver::delegate::SolverDelegate;
use rustc_type_ir::error::TypeError;
use rustc_type_ir::inherent::{IntoKind, SliceLike, Ty as _};
use rustc_type_ir::predicates::Predicate;
use rustc_type_ir::region_constraint::{Assumptions, RegionConstraint};
use rustc_type_ir::relate::RelateResult;
use rustc_type_ir::relate::combine::PredicateEmittingRelation;
use rustc_type_ir::solve::{
    ComputeGoalFastPathOutcome, FetchEligibleAssocItemResponse, Goal, NoSolution,
    TyOrConstInferVar, VisibleForLeakCheck,
};
use rustc_type_ir::{
    self as ty, Binder, Const, ConstKind, Flags as _, InferConst, InferCtxtLike, InferTy, Region,
    TyKind, TypeFlags, TypeFoldable, TypeFolder, TypeSuperFoldable, TypeVisitableExt as _,
    TypingMode, UniverseIndex,
};

use super::interner::Cx;
use super::program::static_region;
use super::types::*;

/// What is known of the unknown with this number.
#[derive(Debug, Clone, Copy)]
enum Known {
    Nothing,
    Is(GenericArg),
}

pub struct Unknowns {
    known: RefCell<Vec<Known>>,
    /// The numbers that were given a value, in their order.
    changed: RefCell<Vec<u32>>,
    mode: TypingMode<Cx>,
}

impl Unknowns {
    fn new(mode: TypingMode<Cx>) -> Self {
        Self {
            known: RefCell::default(),
            changed: RefCell::default(),
            mode,
        }
    }

    fn next(&self) -> u32 {
        let mut known = self.known.borrow_mut();
        known.push(Known::Nothing);
        known.len() as u32 - 1
    }

    fn set(&self, at: u32, value: GenericArg) {
        let mut known = self.known.borrow_mut();
        debug_assert!(matches!(known[at as usize], Known::Nothing));
        known[at as usize] = Known::Is(value);
        self.changed.borrow_mut().push(at);
    }

    fn back_to(&self, (count, changed): (usize, usize)) {
        let mut known = self.known.borrow_mut();
        for at in self.changed.borrow_mut().drain(changed..) {
            known[at as usize] = Known::Nothing;
        }
        known.truncate(count);
    }

    fn place(&self) -> (usize, usize) {
        (self.known.borrow().len(), self.changed.borrow().len())
    }

    fn ty_of(&self, var: ty::TyVid) -> Ty {
        let mut var = var;
        loop {
            match self.known.borrow()[var.as_usize()] {
                Known::Is(GenericArg::Type(ty)) => match ty.kind() {
                    TyKind::Infer(InferTy::TyVar(next)) => var = next,
                    _ => return ty,
                },
                Known::Is(other) => unreachable!("not a type: {other:?}"),
                Known::Nothing => return Ty::new_var(Cx, var),
            }
        }
    }

    fn const_of(&self, var: ty::ConstVid) -> Const<Cx> {
        let mut var = var;
        loop {
            match self.known.borrow()[var.as_usize()] {
                Known::Is(GenericArg::Const(value)) => match value.kind() {
                    ConstKind::Infer(InferConst::Var(next)) => var = next,
                    _ => return value,
                },
                Known::Is(other) => unreachable!("not a constant: {other:?}"),
                Known::Nothing => return Const::new_var(Cx, var),
            }
        }
    }
}

/// Puts the values in place of the variables of a stored answer.
struct Put<'v> {
    values: &'v [GenericArg],
}

impl TypeFolder<Cx> for Put<'_> {
    fn cx(&self) -> Cx {
        Cx
    }
    fn fold_ty(&mut self, ty: Ty) -> Ty {
        match ty.kind() {
            TyKind::Bound(ty::BoundVarIndexKind::Canonical, bound) => {
                match self.values[bound.var.as_usize()] {
                    GenericArg::Type(ty) => ty,
                    other => unreachable!("not a type: {other:?}"),
                }
            }
            _ if ty.flags().intersects(TypeFlags::HAS_CANONICAL_BOUND) => ty.super_fold_with(self),
            _ => ty,
        }
    }
    fn fold_region(&mut self, _: Region<Cx>) -> Region<Cx> {
        static_region()
    }
    fn fold_const(&mut self, value: Const<Cx>) -> Const<Cx> {
        match value.kind() {
            ConstKind::Bound(ty::BoundVarIndexKind::Canonical, bound) => {
                match self.values[bound.var.as_usize()] {
                    GenericArg::Const(value) => value,
                    other => unreachable!("not a constant: {other:?}"),
                }
            }
            _ => value.super_fold_with(self),
        }
    }
}

/// Finds whether an unknown is within the value that it would get.
///
/// Inside of an associated type that is not looked up yet that is no contradiction: `?x == <Vec<?x> as Iterator>::Item`
/// can hold. Such a part becomes a new unknown with a goal of its own.
struct Within<'s> {
    unknowns: &'s Unknowns,
    var: u32,
    is_found: bool,
    later: Vec<(ty::AliasTerm<Cx>, Term)>,
}

impl TypeFolder<Cx> for Within<'_> {
    fn cx(&self) -> Cx {
        Cx
    }
    fn fold_ty(&mut self, ty: Ty) -> Ty {
        match ty.kind() {
            TyKind::Infer(InferTy::TyVar(var)) => {
                self.is_found |= var.as_u32() == self.var;
                ty
            }
            TyKind::Alias(ty::IsRigid::No, alias) => {
                let before = std::mem::take(&mut self.is_found);
                let same = ty.super_fold_with(self);
                if std::mem::replace(&mut self.is_found, before) {
                    let new = self.unknowns.next_ty_infer();
                    self.later.push((alias.into(), new.into()));
                    return new;
                }
                same
            }
            _ if ty.has_infer() => ty.super_fold_with(self),
            _ => ty,
        }
    }
    fn fold_const(&mut self, value: Const<Cx>) -> Const<Cx> {
        if let ConstKind::Infer(InferConst::Var(var)) = value.kind() {
            self.is_found |= var.as_u32() == self.var;
            return value;
        }
        value.super_fold_with(self)
    }
}

pub struct Solver(Unknowns);

impl Solver {
    pub fn new() -> Self {
        Self(Unknowns::new(TypingMode::non_body_analysis()))
    }
}

impl Deref for Solver {
    type Target = Unknowns;
    fn deref(&self) -> &Unknowns {
        &self.0
    }
}

impl InferCtxtLike for Unknowns {
    type Interner = Cx;
    fn cx(&self) -> Cx {
        Cx
    }
    fn enable_next_solver_overflow_fcw(&self) -> bool {
        false
    }
    fn disable_trait_solver_fast_paths(&self) -> bool {
        false
    }
    fn typing_mode_raw(&self) -> TypingMode<Cx> {
        self.mode
    }
    fn universe(&self) -> UniverseIndex {
        UniverseIndex::ROOT
    }
    fn create_next_universe(&self) -> UniverseIndex {
        UniverseIndex::ROOT
    }
    fn insert_placeholder_assumptions(&self, _: UniverseIndex, _: Assumptions<Cx>) {}
    fn get_placeholder_assumptions(&self, _: UniverseIndex) -> Assumptions<Cx> {
        Assumptions::empty()
    }
    fn has_placeholder_assumptions(&self, _: RangeInclusive<UniverseIndex>) -> bool {
        true
    }
    fn get_solver_region_constraint(&self) -> RegionConstraint<Cx> {
        RegionConstraint::new_true()
    }
    fn overwrite_solver_region_constraint(&self, _: RegionConstraint<Cx>, _: Nothing) {}
    fn universe_of_ty(&self, var: ty::TyVid) -> Option<UniverseIndex> {
        self.ty_of_is_open(var).then_some(UniverseIndex::ROOT)
    }
    fn universe_of_region(&self, _: ty::RegionVid) -> Option<UniverseIndex> {
        None
    }
    fn universe_of_const(&self, var: ty::ConstVid) -> Option<UniverseIndex> {
        let is_open = matches!(self.known.borrow()[var.as_usize()], Known::Nothing);
        is_open.then_some(UniverseIndex::ROOT)
    }
    fn root_ty_var(&self, var: ty::TyVid) -> ty::TyVid {
        match self.ty_of(var).kind() {
            TyKind::Infer(InferTy::TyVar(root)) => root,
            _ => var,
        }
    }
    fn sub_unification_table_root_var(&self, var: ty::TyVid) -> ty::TyVid {
        self.root_ty_var(var)
    }
    fn is_sub_unification_table_root_var(&self, var: ty::TyVid) -> bool {
        self.root_ty_var(var) == var
    }
    fn root_const_var(&self, var: ty::ConstVid) -> ty::ConstVid {
        match self.const_of(var).kind() {
            ConstKind::Infer(InferConst::Var(root)) => root,
            _ => var,
        }
    }
    fn shallow_resolve_ty_var(&self, var: ty::TyVid) -> Ty {
        self.ty_of(var)
    }
    fn shallow_resolve_int_var(&self, _: ty::IntVid) -> Ty {
        unreachable!("no number without a type")
    }
    fn shallow_resolve_float_var(&self, _: ty::FloatVid) -> Ty {
        unreachable!("no number without a type")
    }
    fn shallow_resolve_const_var(&self, var: ty::ConstVid) -> Const<Cx> {
        self.const_of(var)
    }
    fn shallow_resolve_region_var(&self, _: ty::RegionVid) -> Region<Cx> {
        static_region()
    }
    fn ty_or_const_infer_var_changed(&self, var: TyOrConstInferVar) -> bool {
        let at = match var {
            TyOrConstInferVar::Ty(var) => var.as_usize(),
            TyOrConstInferVar::Const(var) => var.as_usize(),
            _ => unreachable!("no number without a type"),
        };
        matches!(self.known.borrow()[at], Known::Is(_))
    }
    fn next_region_infer(&self) -> Region<Cx> {
        static_region()
    }
    fn next_ty_infer(&self) -> Ty {
        Ty::new_var(Cx, ty::TyVid::from_u32(self.next()))
    }
    fn next_const_infer(&self) -> Const<Cx> {
        Const::new_var(Cx, ty::ConstVid::from_u32(self.next()))
    }
    fn fresh_args_for_item(&self, def: Def) -> List<GenericArg> {
        let params = Cx.identity_of(def);
        let args = params.iter().map(|param| self.fresh(param));
        list(&args.collect::<Vec<_>>())
    }
    fn instantiate_binder_with_infer<T: TypeFoldable<Cx> + Copy>(&self, value: Binder<Cx, T>) -> T {
        plain(value)
    }
    fn enter_forall_without_assumptions<T: TypeFoldable<Cx>, U>(
        &self,
        value: Binder<Cx, T>,
        act: impl FnOnce(T) -> U,
    ) -> U {
        act(plain(value))
    }
    fn enter_forall_with_empty_assumptions<T: TypeFoldable<Cx>, U>(
        &self,
        value: Binder<Cx, T>,
        act: impl FnOnce(T) -> U,
    ) -> U {
        act(plain(value))
    }
    fn equate_ty_vids_raw(&self, a: ty::TyVid, b: ty::TyVid) {
        let (a, b) = (self.root_ty_var(a), self.root_ty_var(b));
        if a != b {
            // The younger one points to the older one.
            let (old, new) = (a.min(b), a.max(b));
            self.set(new.as_u32(), Ty::new_var(Cx, old).into());
        }
    }
    fn sub_unify_ty_vids_raw(&self, _: ty::TyVid, _: ty::TyVid) {}
    fn equate_int_vids_raw(&self, _: ty::IntVid, _: ty::IntVid) {
        unreachable!("no number without a type")
    }
    fn equate_float_vids_raw(&self, _: ty::FloatVid, _: ty::FloatVid) {
        unreachable!("no number without a type")
    }
    fn equate_const_vids_raw(&self, a: ty::ConstVid, b: ty::ConstVid) {
        let (a, b) = (self.root_const_var(a), self.root_const_var(b));
        if a != b {
            let (old, new) = (a.min(b), a.max(b));
            self.set(new.as_u32(), Const::new_var(Cx, old).into());
        }
    }
    fn instantiate_ty_var_raw(&self, var: ty::TyVid, ty: Ty) {
        self.set(self.root_ty_var(var).as_u32(), ty.into());
    }
    fn instantiate_const_var_raw(&self, var: ty::ConstVid, value: Const<Cx>) {
        self.set(self.root_const_var(var).as_u32(), value.into());
    }
    fn instantiate_ty_var<R: PredicateEmittingRelation<Self>>(
        &self,
        relation: &mut R,
        _: bool,
        target: ty::TyVid,
        _: ty::Variance,
        source: Ty,
    ) -> RelateResult<Cx, ()> {
        let source = self.deeply_resolve_ignoring_regions(source);
        let target = self.root_ty_var(target);
        let mut within = Within {
            unknowns: self,
            var: target.as_u32(),
            is_found: false,
            later: Vec::new(),
        };
        let value = match source.kind() {
            // The whole of it is an associated type: only what is inside is replaced.
            TyKind::Alias(ty::IsRigid::No, _) => {
                let same = source.super_fold_with(&mut within);
                if within.is_found {
                    // `?x == <?x as Trait>::Name` says nothing yet, but it is a goal.
                    let TyKind::Alias(_, alias) = source.kind() else {
                        unreachable!("just seen");
                    };
                    let clause = ty::ProjectionClause {
                        projection_term: alias.into(),
                        term: Ty::new_var(Cx, target).into(),
                    };
                    relation.register_predicates([ty::ClauseKind::Projection(clause)]);
                    return Ok(());
                }
                same
            }
            _ => source.fold_with(&mut within),
        };
        if within.is_found {
            return Err(TypeError::CyclicTy(source));
        }
        let later = within.later.into_iter().map(|(projection_term, term)| {
            ty::ClauseKind::Projection(ty::ProjectionClause {
                projection_term,
                term,
            })
        });
        relation.register_predicates(later);
        self.set(target.as_u32(), value.into());
        Ok(())
    }
    fn instantiate_int_var_raw(&self, _: ty::IntVid, _: ty::IntVarValue) {
        unreachable!("no number without a type")
    }
    fn instantiate_float_var_raw(&self, _: ty::FloatVid, _: ty::FloatVarValue) {
        unreachable!("no number without a type")
    }
    fn instantiate_const_var<R: PredicateEmittingRelation<Self>>(
        &self,
        _: &mut R,
        _: bool,
        target: ty::ConstVid,
        source: Const<Cx>,
    ) -> RelateResult<Cx, ()> {
        let source = self.deeply_resolve_ignoring_regions(source);
        self.instantiate_const_var_raw(target, source);
        Ok(())
    }
    fn set_tainted_by_errors(&self, _: Nothing) {
        Cx.program().lose("an error of the solver");
    }
    fn shallow_resolve(&self, ty: Ty) -> Ty {
        match ty.kind() {
            TyKind::Infer(InferTy::TyVar(var)) => self.ty_of(var),
            _ => ty,
        }
    }
    fn shallow_resolve_const(&self, value: Const<Cx>) -> Const<Cx> {
        match value.kind() {
            ConstKind::Infer(InferConst::Var(var)) => self.const_of(var),
            _ => value,
        }
    }
    fn deeply_resolve_ignoring_regions<T: TypeFoldable<Cx>>(&self, value: T) -> T {
        self.deeply_resolve_via_unification_table(value)
    }
    fn probe<T>(&self, act: impl FnOnce() -> T) -> T {
        let place = self.place();
        let result = act();
        self.back_to(place);
        result
    }
    fn commit_if_ok<T, E>(&self, act: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
        let place = self.place();
        let result = act();
        if result.is_err() {
            self.back_to(place);
        }
        result
    }
    fn sub_regions(&self, _: Region<Cx>, _: Region<Cx>, _: VisibleForLeakCheck, _: Nothing) {}
    fn equate_regions(&self, _: Region<Cx>, _: Region<Cx>, _: VisibleForLeakCheck, _: Nothing) {}
    fn register_solver_region_constraint(
        &self,
        _: RegionConstraint<Cx>,
        _: VisibleForLeakCheck,
        _: Nothing,
    ) {
    }
    fn register_ty_outlives(&self, _: Ty, _: Region<Cx>, _: Nothing) {}
    type OpaqueTypeStorageEntries = Nothing;
    fn opaque_types_storage_num_entries(&self) -> Nothing {
        Nothing
    }
    fn clone_opaque_types_lookup_table(&self) -> Vec<HiddenOpaque> {
        Vec::new()
    }
    fn clone_duplicate_opaque_types(&self) -> Vec<HiddenOpaque> {
        Vec::new()
    }
    fn clone_opaque_types_added_since(&self, _: Nothing) -> Vec<HiddenOpaque> {
        Vec::new()
    }
    fn opaques_with_sub_unified_hidden_type(&self, _: ty::TyVid) -> Vec<ty::OpaqueAliasTy<Cx>> {
        Vec::new()
    }
    fn register_hidden_type_in_storage(
        &self,
        _: ty::OpaqueTypeKey<Cx>,
        _: Ty,
        _: Nothing,
    ) -> Option<Ty> {
        unreachable!("no `impl Trait` gets its type here")
    }
    fn add_duplicate_opaque_type(&self, _: ty::OpaqueTypeKey<Cx>, _: Ty, _: Nothing) {
        unreachable!("no `impl Trait` gets its type here")
    }
    fn reset_opaque_types(&self) {}
}

/// Our binders bind nothing, as lifetimes are left out.
fn plain<T: TypeFoldable<Cx>>(value: Binder<Cx, T>) -> T {
    let value = value.skip_binder();
    debug_assert!(!value.has_escaping_bound_vars());
    value
}

impl Unknowns {
    fn ty_of_is_open(&self, var: ty::TyVid) -> bool {
        matches!(self.known.borrow()[var.as_usize()], Known::Nothing)
    }

    fn fresh(&self, like: GenericArg) -> GenericArg {
        match like {
            GenericArg::Type(_) => self.next_ty_infer().into(),
            GenericArg::Region(_) => static_region().into(),
            GenericArg::Const(_) => self.next_const_infer().into(),
        }
    }
}

impl SolverDelegate for Solver {
    type Infcx = Unknowns;
    type Interner = Cx;

    fn build_with_canonical<V: TypeFoldable<Cx>>(
        cx: Cx,
        input: &ty::CanonicalQueryInput<Cx, V>,
    ) -> (Self, V, ty::CanonicalVarValues<Cx>) {
        let own = Self(Unknowns::new(input.typing_mode.0));
        let kinds = input.canonical.var_kinds;
        let values = ty::CanonicalVarValues::instantiate(cx, kinds, |before, kind| {
            own.instantiate_canonical_var(kind, Nothing, before, |universe| universe)
        });
        let value = own.instantiate_canonical(input.canonical.clone(), values);
        (own, value, values)
    }
    fn compute_goal_fast_path(
        &self,
        _: Goal<Cx, Predicate<Cx>>,
        _: Nothing,
    ) -> ComputeGoalFastPathOutcome {
        ComputeGoalFastPathOutcome::NoFastPath
    }
    fn fresh_var_for_kind(&self, arg: GenericArg, _: Nothing, _: UniverseIndex) -> GenericArg {
        self.fresh(arg)
    }
    fn leak_check(&self, _: UniverseIndex) -> Result<(), NoSolution> {
        Ok(())
    }
    /// Nothing is computed, so whether it is the same as another constant stays open.
    fn evaluate_const<E: Debug>(
        &self,
        _: Env,
        _: ty::AliasConst<Cx>,
        _: impl FnOnce(ty::Unnormalized<Cx, Ty>) -> Result<Ty, E>,
    ) -> Result<Option<Const<Cx>>, E> {
        Ok(None)
    }
    fn well_formed_goals(&self, _: Env, _: Term) -> Option<Vec<Goal<Cx, Predicate<Cx>>>> {
        // The types are written in a program that compiles.
        Some(Vec::new())
    }
    fn make_deduplicated_region_constraints(
        &self,
    ) -> Vec<(ty::RegionConstraint<Cx>, VisibleForLeakCheck)> {
        Vec::new()
    }
    fn instantiate_value<V: TypeFoldable<Cx>>(
        &self,
        value: ty::Canonicalized<V>,
        values: ty::CanonicalVarValues<Cx>,
    ) -> V {
        value.into_uninstantiated().fold_with(&mut Put {
            values: values.var_values.0,
        })
    }
    fn instantiate_canonical<V: TypeFoldable<Cx>>(
        &self,
        canonical: ty::Canonical<Cx, V>,
        values: ty::CanonicalVarValues<Cx>,
    ) -> V {
        canonical.value.fold_with(&mut Put {
            values: values.var_values.0,
        })
    }
    fn instantiate_canonical_var(
        &self,
        kind: ty::CanonicalVarKind<Cx>,
        _: Nothing,
        before: &[GenericArg],
        _: impl Fn(UniverseIndex) -> UniverseIndex,
    ) -> GenericArg {
        use ty::CanonicalVarKind as Kind;
        match kind {
            Kind::Ty { sub_root, .. } => {
                let _ = before.get(sub_root.as_usize());
                self.next_ty_infer().into()
            }
            Kind::Const(_) => self.next_const_infer().into(),
            Kind::Region(_) | Kind::PlaceholderRegion(_) => static_region().into(),
            Kind::PlaceholderTy(of) => Ty::new_placeholder(Cx, of).into(),
            Kind::PlaceholderConst(of) => Const::new_placeholder(Cx, of).into(),
            Kind::Int | Kind::Float => unreachable!("no number without a type"),
        }
    }
    fn add_item_bounds_for_hidden_type(
        &self,
        _: Def,
        _: List<GenericArg>,
        _: Env,
        _: Ty,
        _: &mut Vec<Goal<Cx, Predicate<Cx>>>,
    ) {
        unreachable!("no `impl Trait` gets its type here")
    }
    fn fetch_eligible_assoc_item(
        &self,
        _: ty::TraitRef<Cx>,
        assoc: Def,
        def: Def,
    ) -> FetchEligibleAssocItemResponse<Cx> {
        let (Def::Assoc(_, wanted), Def::Impl(number)) = (assoc, def) else {
            unreachable!("an associated type of an impl, and not {assoc:?} of {def:?}");
        };
        let program = Cx.program();
        let of = program.impl_at(number);
        if of.is_hidden {
            // Nobody knows its value: ambiguous, without a value.
            return FetchEligibleAssocItemResponse::NotFound(TypingMode::Coherence);
        }
        if let Some(at) = of.assoc.iter().position(|(own, _)| *own == wanted) {
            return FetchEligibleAssocItemResponse::Found(Def::Given(number, at as u32));
        }
        if <Cx as rustc_type_ir::Interner>::has_item_definition(Cx, assoc) {
            return FetchEligibleAssocItemResponse::Found(assoc);
        }
        program.lose("an impl without a value for an associated type");
        FetchEligibleAssocItemResponse::NotFound(TypingMode::Coherence)
    }
    fn is_transmutable(
        &self,
        _: Ty,
        _: Ty,
        _: Const<Cx>,
    ) -> Result<rustc_type_ir::transmute::Answer<Region<Cx>, Ty>, NoSolution> {
        unreachable!("no question about bytes")
    }
    fn emit_next_solver_overflow_fcw(&self, _: Goal<Cx, Predicate<Cx>>, _: Nothing) {}
    fn report_normalization_overflow(&self, alias: ty::AliasTerm<Cx>) -> ! {
        panic!("too deep: {:?}", alias.args)
    }
}
