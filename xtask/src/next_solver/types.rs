//! The types that the solver works with. Each is stored once in a table of this thread and passed around as a reference,
//! which is what makes them `Copy` and quick to compare. Nothing is freed: the program ends after one package.

use std::cell::RefCell;
use std::collections::HashSet;
use std::fmt::{self, Debug};
use std::hash::{Hash, Hasher};
use std::ops::Deref;

use rustc_type_ir::error::{ExpectedFound, TypeError};
use rustc_type_ir::inherent::{self, IntoKind, SliceLike};
use rustc_type_ir::intern::Interned;
use rustc_type_ir::predicates::Clause;
use rustc_type_ir::relate::{Relate, RelateResult, TypeRelation, relate_args_invariantly};
use rustc_type_ir::{
    self as ty, Binder, CollectAndApply, Const, DebruijnIndex, FallibleTypeFolder, Flags,
    GenericArgKind, Interner as _, Mutability, Region, RegionKind, TermKind, TyKind, TypeFlags,
    TypeFoldable, TypeFolder, TypeSuperFoldable, TypeSuperVisitable, TypeVisitable, TypeVisitor,
    VisitorResult, WithCachedTypeInfo, try_visit,
};

use super::interner::Cx;

/// A value in a table. Two are the same if they are at the same place.
pub struct In<T: 'static>(pub &'static T);

impl<T> Clone for In<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for In<T> {}
impl<T> PartialEq for In<T> {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.0, other.0)
    }
}
impl<T> Eq for In<T> {}
impl<T> Hash for In<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::ptr::hash(self.0, state);
    }
}
impl<T: Debug> Debug for In<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl<T> Deref for In<T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.0
    }
}
impl<T: Copy> Interned<Cx> for In<T> {
    type Value = T;
    fn get(self) -> T {
        *self.0
    }
}

/// A list in a table.
pub struct List<T: 'static>(pub &'static [T]);

impl<T> List<T> {
    fn place(&self) -> (usize, usize) {
        match self.0.len() {
            0 => (0, 0),
            len => (self.0.as_ptr() as usize, len),
        }
    }
}
impl<T> Clone for List<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for List<T> {}
impl<T> PartialEq for List<T> {
    fn eq(&self, other: &Self) -> bool {
        self.place() == other.place()
    }
}
impl<T> Eq for List<T> {}
impl<T> Hash for List<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.place().hash(state);
    }
}
impl<T> Default for List<T> {
    fn default() -> Self {
        Self(&[])
    }
}
impl<T: Debug> Debug for List<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl<T: Copy> SliceLike for List<T> {
    type Item = T;
    type IntoIter = std::iter::Copied<std::slice::Iter<'static, T>>;
    fn iter(self) -> Self::IntoIter {
        self.0.iter().copied()
    }
    fn as_slice(&self) -> &[T] {
        self.0
    }
}

type Table<T> = RefCell<HashSet<&'static T, std::hash::BuildHasherDefault<Fast>>>;

/// The hash of `rustc-hash`, as the solver uses it for its own tables.
#[derive(Default)]
pub struct Fast(u64);

impl Hasher for Fast {
    fn finish(&self) -> u64 {
        self.0.rotate_left(26)
    }
    fn write(&mut self, bytes: &[u8]) {
        for part in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..part.len()].copy_from_slice(part);
            self.write_u64(u64::from_le_bytes(word));
        }
    }
    fn write_u8(&mut self, value: u8) {
        self.write_u64(value as u64);
    }
    fn write_u32(&mut self, value: u32) {
        self.write_u64(value as u64);
    }
    fn write_u64(&mut self, value: u64) {
        self.0 = (self.0.wrapping_add(value)).wrapping_mul(0xf135_7aea_2e62_a9c5);
    }
    fn write_usize(&mut self, value: usize) {
        self.write_u64(value as u64);
    }
}

/// What has a table.
pub trait Stored: Hash + Eq + Sized + 'static {
    fn with_table<R>(act: impl FnOnce(&Table<Self>) -> R) -> R;

    fn stored(self) -> In<Self> {
        Self::with_table(|table| {
            if let Some(known) = table.borrow().get(&self) {
                return In(*known);
            }
            let new: &'static Self = Box::leak(Box::new(self));
            table.borrow_mut().insert(new);
            In(new)
        })
    }
}

/// What has a table of lists.
pub trait Listed: Hash + Eq + Clone + 'static {
    fn with_lists<R>(act: impl FnOnce(&Table<[Self]>) -> R) -> R;
}

pub fn list<T: Listed>(all: &[T]) -> List<T> {
    if all.is_empty() {
        return List::default();
    }
    T::with_lists(|table| {
        if let Some(known) = table.borrow().get(all) {
            return List(known);
        }
        let new: &'static [T] = Box::leak(all.to_vec().into_boxed_slice());
        table.borrow_mut().insert(new);
        List(new)
    })
}

macro_rules! stored {
    ($($ty:ty),* $(,)?) => {$(
        impl Stored for $ty {
            fn with_table<R>(act: impl FnOnce(&Table<Self>) -> R) -> R {
                thread_local!(static TABLE: Table<$ty> = Table::default());
                TABLE.with(act)
            }
        }
    )*};
}
macro_rules! listed {
    ($($ty:ty),* $(,)?) => {$(
        impl Listed for $ty {
            fn with_lists<R>(act: impl FnOnce(&Table<[Self]>) -> R) -> R {
                thread_local!(static TABLE: Table<[$ty]> = Table::default());
                TABLE.with(act)
            }
        }
    )*};
}

pub type Held = WithCachedTypeInfo<ty::Binder<Cx, ty::PredicateKind<Cx>>>;
pub type Existential = Binder<Cx, ty::ExistentialPredicate<Cx>>;
pub type HiddenOpaque = (ty::OpaqueTypeKey<Cx>, Ty);
pub type Outlives = ty::OutlivesClause<Cx, GenericArg>;

stored!(
    WithCachedTypeInfo<TyKind<Cx>>,
    WithCachedTypeInfo<ty::ConstKind<Cx>>,
    WithCachedTypeInfo<List<Clause<Cx>>>,
    Held,
    RegionKind<Cx>,
    ty::solve::ExternalConstraintsData<Cx>,
    ty::solve::CanonicalInputData<Cx>,
);
listed!(
    Ty,
    GenericArg,
    Clause<Cx>,
    Existential,
    HiddenOpaque,
    Outlives,
    Const<Cx>,
    Nothing,
    Def,
    ty::CanonicalVarKind<Cx>,
    ty::BoundVariableKind<Cx>,
);

/// Types without a type in them.
macro_rules! leaves {
    ($($ty:ty),* $(,)?) => {$(
        impl TypeFoldable<Cx> for $ty {
            fn try_fold_with<F: FallibleTypeFolder<Cx>>(self, _: &mut F) -> Result<Self, F::Error> {
                Ok(self)
            }
            fn fold_with<F: TypeFolder<Cx>>(self, _: &mut F) -> Self {
                self
            }
        }
        impl TypeVisitable<Cx> for $ty {
            fn visit_with<V: TypeVisitor<Cx>>(&self, _: &mut V) -> V::Result {
                V::Result::output()
            }
        }
    )*};
}
leaves!(Nothing, Def, Leaf);

impl<T: TypeVisitable<Cx> + Copy> TypeVisitable<Cx> for List<T> {
    fn visit_with<V: TypeVisitor<Cx>>(&self, visitor: &mut V) -> V::Result {
        for one in self.0 {
            try_visit!(one.visit_with(visitor));
        }
        V::Result::output()
    }
}
impl<T: TypeFoldable<Cx> + Listed + Copy> TypeFoldable<Cx> for List<T> {
    fn try_fold_with<F: FallibleTypeFolder<Cx>>(self, folder: &mut F) -> Result<Self, F::Error> {
        let mut new = Vec::with_capacity(self.0.len());
        for one in self.0 {
            new.push((*one).try_fold_with(folder)?);
        }
        Ok(if new == self.0 { self } else { list(&new) })
    }
    fn fold_with<F: TypeFolder<Cx>>(self, folder: &mut F) -> Self {
        let new: Vec<_> = self.0.iter().map(|one| (*one).fold_with(folder)).collect();
        if new == self.0 { self } else { list(&new) }
    }
}

/// Stands for all that our questions never have: errors, places, features and patterns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Nothing;

impl inherent::Span<Cx> for Nothing {
    fn dummy() -> Self {
        Self
    }
}
impl inherent::ObligationCause<Cx> for Nothing {
    fn misc(_: Nothing, _: Def) -> Self {
        Self
    }
}
impl inherent::OpaqueTypeStorageEntries for Nothing {
    fn needs_reevaluation(self, _: usize) -> bool {
        false
    }
}
impl inherent::TypingEnv<Cx> for Nothing {
    fn fully_monomorphized() -> Self {
        Self
    }
    fn layout_size(self, _: Cx, _: Ty) -> rustc_abi::Size {
        unreachable!("no constant is computed")
    }
    fn post_analysis_no_rigid_aliases(_: Cx, _: Def) -> Self {
        Self
    }
}
impl inherent::Features<Cx> for Nothing {
    fn generic_const_exprs(self) -> bool {
        false
    }
    fn gca_const_items(self) -> bool {
        false
    }
    fn coroutine_clone(self) -> bool {
        false
    }
    fn move_trait(self) -> bool {
        false
    }
    /// A clause about a feature is how an answer stays open: see [`super::program`].
    fn feature_bound_holds_in_crate(self, _: Symbol) -> bool {
        false
    }
}
impl Relate<Cx> for Nothing {
    fn relate<R: TypeRelation<Cx>>(_: &mut R, a: Self, _: Self) -> RelateResult<Cx, Self> {
        Ok(a)
    }
}
impl Flags for Nothing {
    fn flags(&self) -> TypeFlags {
        TypeFlags::empty()
    }
    fn outer_exclusive_binder(&self) -> DebruijnIndex {
        ty::INNERMOST
    }
}
impl IntoKind for Nothing {
    type Kind = ty::PatternKind<Cx>;
    fn kind(self) -> Self::Kind {
        unreachable!("no pattern types")
    }
}
impl inherent::ExprConst<Cx> for Nothing {
    fn args(self) -> List<GenericArg> {
        List::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IsSafe(pub bool);

impl inherent::Safety<Cx> for IsSafe {
    fn safe() -> Self {
        Self(true)
    }
    fn unsafe_mode() -> Self {
        Self(false)
    }
    fn is_safe(self) -> bool {
        self.0
    }
    fn prefix_str(self) -> &'static str {
        if self.0 { "" } else { "unsafe " }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Symbol(pub &'static str);

impl inherent::Symbol<Cx> for Symbol {
    const KW_UNDERSCORE_LIFETIME: Self = Self("'_");
    const KW_STATIC_LIFETIME: Self = Self("'static");
    const SYM_ANON: Self = Self("");
}

/// The one ID type for all that is declared. The solver wants one for each kind, and any of them can be this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Def {
    Type(u32),
    Trait(u32),
    Impl(u32),
    /// An associated type, as the trait with this number declares it.
    Assoc(u32, u32),
    /// The same as the impl with this number gives it.
    Given(u32, u32),
    Opaque(u32),
    /// A constant that is written as an expression.
    Expression(u32),
}

impl inherent::DefId<Cx> for Def {
    fn is_local(self) -> bool {
        true
    }
    fn as_local(self) -> Option<Def> {
        Some(self)
    }
}

/// A parameter by its place among those of the item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Param(pub u32);

impl inherent::ParamLike for Param {
    fn index(self) -> u32 {
        self.0
    }
}
impl inherent::RegionName<Cx> for Param {
    fn get_name(&self, _: Cx) -> Option<Symbol> {
        None
    }
    fn is_named(&self, _: Cx) -> bool {
        false
    }
}
impl inherent::DefIdGetter<Cx> for Param {
    fn get_def_id(self) -> Option<Def> {
        None
    }
}

/// The value of a constant as it is written, without the name of its type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Leaf(pub Symbol);

impl IntoKind for Leaf {
    type Kind = ty::ValTreeKind<Cx>;
    fn kind(self) -> Self::Kind {
        ty::ValTreeKind::Leaf(self)
    }
}
impl inherent::ScalarInt<Cx> for Leaf {
    fn to_scalar(self) -> Self {
        self
    }
    fn try_from_uint(_: impl Into<u128>, _: rustc_abi::Size) -> Option<Self> {
        unreachable!("no constant is computed")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Value {
    pub ty: Ty,
    pub leaf: Leaf,
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.leaf.0.0)
    }
}
impl inherent::ValueConst<Cx> for Value {
    fn new(ty: Ty, leaf: Leaf) -> Self {
        Self { ty, leaf }
    }
    fn ty(self) -> Ty {
        self.ty
    }
    fn valtree(self) -> Leaf {
        self.leaf
    }
    fn try_to_target_usize(self, _: Cx) -> Option<u64> {
        self.leaf.0.0.parse().ok()
    }
}
impl TypeFoldable<Cx> for Value {
    fn try_fold_with<F: FallibleTypeFolder<Cx>>(self, folder: &mut F) -> Result<Self, F::Error> {
        let ty = self.ty.try_fold_with(folder)?;
        Ok(Self { ty, ..self })
    }
    fn fold_with<F: TypeFolder<Cx>>(self, folder: &mut F) -> Self {
        let ty = self.ty.fold_with(folder);
        Self { ty, ..self }
    }
}
impl TypeVisitable<Cx> for Value {
    fn visit_with<V: TypeVisitor<Cx>>(&self, visitor: &mut V) -> V::Result {
        self.ty.visit_with(visitor)
    }
}

// ---- Types ----

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Ty(In<WithCachedTypeInfo<TyKind<Cx>>>);

impl Ty {
    pub fn new(kind: TyKind<Cx>) -> Self {
        let flags = ty::FlagComputation::for_kind(&kind);
        let held = WithCachedTypeInfo {
            internee: kind,
            flags: flags.flags,
            outer_exclusive_binder: flags.outer_exclusive_binder,
        };
        Self(held.stored())
    }
}
impl Debug for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.internee.fmt(f)
    }
}
impl IntoKind for Ty {
    type Kind = TyKind<Cx>;
    fn kind(self) -> TyKind<Cx> {
        self.0.internee
    }
}
impl Flags for Ty {
    fn flags(&self) -> TypeFlags {
        self.0.flags
    }
    fn outer_exclusive_binder(&self) -> DebruijnIndex {
        self.0.outer_exclusive_binder
    }
}
impl TypeVisitable<Cx> for Ty {
    fn visit_with<V: TypeVisitor<Cx>>(&self, visitor: &mut V) -> V::Result {
        visitor.visit_ty(*self)
    }
}
impl TypeFoldable<Cx> for Ty {
    fn try_fold_with<F: FallibleTypeFolder<Cx>>(self, folder: &mut F) -> Result<Self, F::Error> {
        folder.try_fold_ty(self)
    }
    fn fold_with<F: TypeFolder<Cx>>(self, folder: &mut F) -> Self {
        folder.fold_ty(self)
    }
}
impl TypeSuperVisitable<Cx> for Ty {
    fn super_visit_with<V: TypeVisitor<Cx>>(&self, visitor: &mut V) -> V::Result {
        match self.kind() {
            TyKind::RawPtr(ty, _) | TyKind::Slice(ty) => ty.visit_with(visitor),
            TyKind::Array(ty, len) => {
                try_visit!(ty.visit_with(visitor));
                len.visit_with(visitor)
            }
            TyKind::Adt(_, args) => args.visit_with(visitor),
            TyKind::Dynamic(bounds, region) => {
                try_visit!(bounds.visit_with(visitor));
                region.visit_with(visitor)
            }
            TyKind::Tuple(parts) => parts.visit_with(visitor),
            TyKind::FnPtr(parts, _) => parts.visit_with(visitor),
            TyKind::Ref(region, ty, _) => {
                try_visit!(region.visit_with(visitor));
                ty.visit_with(visitor)
            }
            TyKind::Alias(_, alias) => alias.visit_with(visitor),
            TyKind::Error(error) => visitor.visit_error(error),
            _ => V::Result::output(),
        }
    }
}
impl TypeSuperFoldable<Cx> for Ty {
    fn try_super_fold_with<F: FallibleTypeFolder<Cx>>(
        self,
        folder: &mut F,
    ) -> Result<Self, F::Error> {
        let kind = match self.kind() {
            TyKind::RawPtr(ty, change) => TyKind::RawPtr(ty.try_fold_with(folder)?, change),
            TyKind::Slice(ty) => TyKind::Slice(ty.try_fold_with(folder)?),
            TyKind::Array(ty, len) => {
                TyKind::Array(ty.try_fold_with(folder)?, len.try_fold_with(folder)?)
            }
            TyKind::Adt(def, args) => TyKind::Adt(def, args.try_fold_with(folder)?),
            TyKind::Dynamic(bounds, region) => {
                TyKind::Dynamic(bounds.try_fold_with(folder)?, region.try_fold_with(folder)?)
            }
            TyKind::Tuple(parts) => TyKind::Tuple(parts.try_fold_with(folder)?),
            TyKind::FnPtr(parts, header) => TyKind::FnPtr(parts.try_fold_with(folder)?, header),
            TyKind::Ref(region, ty, change) => TyKind::Ref(
                region.try_fold_with(folder)?,
                ty.try_fold_with(folder)?,
                change,
            ),
            TyKind::Alias(rigid, alias) => TyKind::Alias(rigid, alias.try_fold_with(folder)?),
            _ => return Ok(self),
        };
        Ok(if kind == self.kind() {
            self
        } else {
            Self::new(kind)
        })
    }
    fn super_fold_with<F: TypeFolder<Cx>>(self, folder: &mut F) -> Self {
        let kind = match self.kind() {
            TyKind::RawPtr(ty, change) => TyKind::RawPtr(ty.fold_with(folder), change),
            TyKind::Slice(ty) => TyKind::Slice(ty.fold_with(folder)),
            TyKind::Array(ty, len) => TyKind::Array(ty.fold_with(folder), len.fold_with(folder)),
            TyKind::Adt(def, args) => TyKind::Adt(def, args.fold_with(folder)),
            TyKind::Dynamic(bounds, region) => {
                TyKind::Dynamic(bounds.fold_with(folder), region.fold_with(folder))
            }
            TyKind::Tuple(parts) => TyKind::Tuple(parts.fold_with(folder)),
            TyKind::FnPtr(parts, header) => TyKind::FnPtr(parts.fold_with(folder), header),
            TyKind::Ref(region, ty, change) => {
                TyKind::Ref(region.fold_with(folder), ty.fold_with(folder), change)
            }
            TyKind::Alias(rigid, alias) => TyKind::Alias(rigid, alias.fold_with(folder)),
            _ => return self,
        };
        if kind == self.kind() {
            self
        } else {
            Self::new(kind)
        }
    }
}
impl Relate<Cx> for Ty {
    fn relate<R: TypeRelation<Cx>>(relation: &mut R, a: Self, b: Self) -> RelateResult<Cx, Self> {
        relation.tys(a, b)
    }
}

impl inherent::Ty<Cx> for Ty {
    fn new_unit(_: Cx) -> Self {
        Self::new(TyKind::Tuple(List::default()))
    }
    fn new_bool(_: Cx) -> Self {
        Self::new(TyKind::Bool)
    }
    fn new_u8(_: Cx) -> Self {
        Self::new(TyKind::Uint(ty::UintTy::U8))
    }
    fn new_usize(_: Cx) -> Self {
        Self::new(TyKind::Uint(ty::UintTy::Usize))
    }
    fn new_infer(_: Cx, var: ty::InferTy) -> Self {
        Self::new(TyKind::Infer(var))
    }
    fn new_var(_: Cx, var: ty::TyVid) -> Self {
        Self::new(TyKind::Infer(ty::InferTy::TyVar(var)))
    }
    fn new_param(_: Cx, param: Param) -> Self {
        Self::new(TyKind::Param(param))
    }
    fn new_placeholder(_: Cx, param: ty::PlaceholderType<Cx>) -> Self {
        Self::new(TyKind::Placeholder(param))
    }
    fn new_bound(_: Cx, binder: DebruijnIndex, var: ty::BoundTy<Cx>) -> Self {
        Self::new(TyKind::Bound(ty::BoundVarIndexKind::Bound(binder), var))
    }
    fn new_anon_bound(cx: Cx, binder: DebruijnIndex, var: ty::BoundVar) -> Self {
        let kind = ty::BoundTyKind::Anon;
        Self::new_bound(cx, binder, ty::BoundTy { var, kind })
    }
    fn new_canonical_bound(_: Cx, var: ty::BoundVar) -> Self {
        let kind = ty::BoundTyKind::Anon;
        let var = ty::BoundTy { var, kind };
        Self::new(TyKind::Bound(ty::BoundVarIndexKind::Canonical, var))
    }
    fn new_alias(_: Cx, is_rigid: ty::IsRigid, alias: ty::AliasTy<Cx>) -> Self {
        Self::new(TyKind::Alias(is_rigid, alias))
    }
    fn new_error(_: Cx, error: Nothing) -> Self {
        Self::new(TyKind::Error(error))
    }
    fn new_adt(_: Cx, def: super::program::Adt, args: List<GenericArg>) -> Self {
        Self::new(TyKind::Adt(def, args))
    }
    fn new_view(_: Cx, _: super::program::Adt, _: List<GenericArg>, _: Ty) -> Self {
        unreachable!("no view types")
    }
    fn new_foreign(_: Cx, def: Def) -> Self {
        Self::new(TyKind::Foreign(def))
    }
    fn new_dynamic(_: Cx, bounds: List<Existential>, region: Region<Cx>) -> Self {
        Self::new(TyKind::Dynamic(bounds, region))
    }
    fn new_coroutine(_: Cx, _: Def, _: List<GenericArg>) -> Self {
        unreachable!("no coroutines")
    }
    fn new_coroutine_closure(_: Cx, _: Def, _: List<GenericArg>) -> Self {
        unreachable!("no coroutines")
    }
    fn new_closure(_: Cx, _: Def, _: List<GenericArg>) -> Self {
        unreachable!("no closures")
    }
    fn new_coroutine_witness(_: Cx, _: Def, _: List<GenericArg>) -> Self {
        unreachable!("no coroutines")
    }
    fn new_coroutine_witness_for_coroutine(_: Cx, _: Def, _: List<GenericArg>) -> Self {
        unreachable!("no coroutines")
    }
    fn new_ptr(_: Cx, ty: Self, change: Mutability) -> Self {
        Self::new(TyKind::RawPtr(ty, change))
    }
    fn new_ref(_: Cx, region: Region<Cx>, ty: Self, change: Mutability) -> Self {
        Self::new(TyKind::Ref(region, ty, change))
    }
    fn new_array_with_const_len(_: Cx, ty: Self, len: Const<Cx>) -> Self {
        Self::new(TyKind::Array(ty, len))
    }
    fn new_slice(_: Cx, ty: Self) -> Self {
        Self::new(TyKind::Slice(ty))
    }
    fn new_tup(_: Cx, parts: &[Ty]) -> Self {
        Self::new(TyKind::Tuple(list(parts)))
    }
    fn new_tup_from_iter<It, T>(cx: Cx, parts: It) -> T::Output
    where
        It: Iterator<Item = T>,
        T: CollectAndApply<Self, Self>,
    {
        T::collect_and_apply(parts, |parts| Self::new_tup(cx, parts))
    }
    fn new_fn_def(_: Cx, _: Def, _: Binder<Cx, List<GenericArg>>) -> Self {
        unreachable!("no types of functions")
    }
    fn new_fn_ptr(_: Cx, sig: Binder<Cx, ty::FnSig<Cx>>) -> Self {
        let (parts, header) = sig.split();
        Self::new(TyKind::FnPtr(parts, header))
    }
    fn new_pat(_: Cx, _: Self, _: Nothing) -> Self {
        unreachable!("no pattern types")
    }
    fn new_unsafe_binder(_: Cx, _: Binder<Cx, Ty>) -> Self {
        unreachable!("no unsafe binders")
    }
    fn tuple_fields(self) -> List<Ty> {
        match self.kind() {
            TyKind::Tuple(parts) => parts,
            other => panic!("not a tuple: {other:?}"),
        }
    }
    fn to_opt_closure_kind(self) -> Option<ty::ClosureKind> {
        None
    }
    fn from_closure_kind(_: Cx, _: ty::ClosureKind) -> Self {
        unreachable!("no closures")
    }
    fn from_coroutine_closure_kind(_: Cx, _: ty::ClosureKind) -> Self {
        unreachable!("no coroutines")
    }
    fn has_unsafe_fields(self) -> bool {
        false
    }
    fn discriminant_ty(self, _: Cx) -> Ty {
        unreachable!("no discriminants")
    }
}

impl inherent::Tys<Cx> for List<Ty> {
    fn inputs(self) -> &'static [Ty] {
        self.0.split_last().map_or(&[], |(_, inputs)| inputs)
    }
    fn output(self) -> Ty {
        *self.0.last().expect("a function gives something")
    }
}

// ---- Arguments ----

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum GenericArg {
    Type(Ty),
    Region(Region<Cx>),
    Const(Const<Cx>),
}

impl Debug for GenericArg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Type(ty) => ty.fmt(f),
            Self::Region(region) => region.fmt(f),
            Self::Const(value) => value.fmt(f),
        }
    }
}
impl From<Ty> for GenericArg {
    fn from(ty: Ty) -> Self {
        Self::Type(ty)
    }
}
impl From<Region<Cx>> for GenericArg {
    fn from(region: Region<Cx>) -> Self {
        Self::Region(region)
    }
}
impl From<Const<Cx>> for GenericArg {
    fn from(value: Const<Cx>) -> Self {
        Self::Const(value)
    }
}
impl From<Term> for GenericArg {
    fn from(term: Term) -> Self {
        match term {
            Term::Type(ty) => Self::Type(ty),
            Term::Const(value) => Self::Const(value),
        }
    }
}
impl IntoKind for GenericArg {
    type Kind = GenericArgKind<Cx>;
    fn kind(self) -> Self::Kind {
        match self {
            Self::Type(ty) => GenericArgKind::Type(ty),
            Self::Region(region) => GenericArgKind::Lifetime(region),
            Self::Const(value) => GenericArgKind::Const(value),
        }
    }
}
impl TypeVisitable<Cx> for GenericArg {
    fn visit_with<V: TypeVisitor<Cx>>(&self, visitor: &mut V) -> V::Result {
        match self {
            Self::Type(ty) => ty.visit_with(visitor),
            Self::Region(region) => region.visit_with(visitor),
            Self::Const(value) => value.visit_with(visitor),
        }
    }
}
impl TypeFoldable<Cx> for GenericArg {
    fn try_fold_with<F: FallibleTypeFolder<Cx>>(self, folder: &mut F) -> Result<Self, F::Error> {
        Ok(match self {
            Self::Type(ty) => Self::Type(ty.try_fold_with(folder)?),
            Self::Region(region) => Self::Region(region.try_fold_with(folder)?),
            Self::Const(value) => Self::Const(value.try_fold_with(folder)?),
        })
    }
    fn fold_with<F: TypeFolder<Cx>>(self, folder: &mut F) -> Self {
        match self {
            Self::Type(ty) => Self::Type(ty.fold_with(folder)),
            Self::Region(region) => Self::Region(region.fold_with(folder)),
            Self::Const(value) => Self::Const(value.fold_with(folder)),
        }
    }
}
impl Relate<Cx> for GenericArg {
    fn relate<R: TypeRelation<Cx>>(relation: &mut R, a: Self, b: Self) -> RelateResult<Cx, Self> {
        Ok(match (a, b) {
            (Self::Type(a), Self::Type(b)) => Self::Type(relation.relate(a, b)?),
            (Self::Region(a), Self::Region(b)) => Self::Region(relation.relate(a, b)?),
            (Self::Const(a), Self::Const(b)) => Self::Const(relation.relate(a, b)?),
            (a, b) => panic!("arguments of two kinds: {a:?} and {b:?}"),
        })
    }
}
impl inherent::GenericArg<Cx> for GenericArg {}

impl Relate<Cx> for List<GenericArg> {
    fn relate<R: TypeRelation<Cx>>(relation: &mut R, a: Self, b: Self) -> RelateResult<Cx, Self> {
        relate_args_invariantly(relation, a, b)
    }
}
impl inherent::GenericArgs<Cx> for List<GenericArg> {
    fn rebase_onto(self, cx: Cx, of: Def, target: Self) -> Self {
        let above = inherent::GenericsOf::count(&cx.generics_of(of));
        let all: Vec<_> = target.iter().chain(self.iter().skip(above)).collect();
        list(&all)
    }
    fn type_at(self, at: usize) -> Ty {
        match self.0[at] {
            GenericArg::Type(ty) => ty,
            other => panic!("not a type: {other:?}"),
        }
    }
    fn region_at(self, _: usize) -> Region<Cx> {
        unreachable!("lifetimes are no arguments here")
    }
    fn const_at(self, at: usize) -> Const<Cx> {
        match self.0[at] {
            GenericArg::Const(value) => value,
            other => panic!("not a constant: {other:?}"),
        }
    }
    fn identity_for_item(cx: Cx, def: Def) -> Self {
        cx.identity_of(def)
    }
    fn extend_with_error(_: Cx, _: Def, args: &[GenericArg]) -> Self {
        list(args)
    }
    fn split_closure_args(&self) -> ty::ClosureArgsParts<'_, Cx> {
        unreachable!("no closures")
    }
    fn split_coroutine_closure_args(&self) -> ty::CoroutineClosureArgsParts<'_, Cx> {
        unreachable!("no coroutines")
    }
    fn split_coroutine_args(&self) -> ty::CoroutineArgsParts<'_, Cx> {
        unreachable!("no coroutines")
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Term {
    Type(Ty),
    Const(Const<Cx>),
}

impl Debug for Term {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        GenericArg::from(*self).fmt(f)
    }
}
impl From<Ty> for Term {
    fn from(ty: Ty) -> Self {
        Self::Type(ty)
    }
}
impl From<Const<Cx>> for Term {
    fn from(value: Const<Cx>) -> Self {
        Self::Const(value)
    }
}
impl IntoKind for Term {
    type Kind = TermKind<Cx>;
    fn kind(self) -> Self::Kind {
        match self {
            Self::Type(ty) => TermKind::Ty(ty),
            Self::Const(value) => TermKind::Const(value),
        }
    }
}
impl TypeVisitable<Cx> for Term {
    fn visit_with<V: TypeVisitor<Cx>>(&self, visitor: &mut V) -> V::Result {
        GenericArg::from(*self).visit_with(visitor)
    }
}
impl TypeFoldable<Cx> for Term {
    fn try_fold_with<F: FallibleTypeFolder<Cx>>(self, folder: &mut F) -> Result<Self, F::Error> {
        Ok(match self {
            Self::Type(ty) => Self::Type(ty.try_fold_with(folder)?),
            Self::Const(value) => Self::Const(value.try_fold_with(folder)?),
        })
    }
    fn fold_with<F: TypeFolder<Cx>>(self, folder: &mut F) -> Self {
        match self {
            Self::Type(ty) => Self::Type(ty.fold_with(folder)),
            Self::Const(value) => Self::Const(value.fold_with(folder)),
        }
    }
}
impl Relate<Cx> for Term {
    fn relate<R: TypeRelation<Cx>>(relation: &mut R, a: Self, b: Self) -> RelateResult<Cx, Self> {
        Ok(match (a, b) {
            (Self::Type(a), Self::Type(b)) => Self::Type(relation.relate(a, b)?),
            (Self::Const(a), Self::Const(b)) => Self::Const(relation.relate(a, b)?),
            (a, b) => panic!("terms of two kinds: {a:?} and {b:?}"),
        })
    }
}
impl inherent::Term<Cx> for Term {}

// ---- Bounds ----

impl inherent::BoundVarKinds<Cx> for List<ty::BoundVariableKind<Cx>> {
    fn from_vars(_: Cx, vars: impl IntoIterator<Item = ty::BoundVariableKind<Cx>>) -> Self {
        list(&vars.into_iter().collect::<Vec<_>>())
    }
}

/// The first is the trait that is no auto trait, if there is one.
impl inherent::BoundExistentialPredicates<Cx> for List<Existential> {
    fn principal_def_id(self) -> Option<Def> {
        Some(self.principal()?.skip_binder().def_id)
    }
    fn principal(self) -> Option<Binder<Cx, ty::ExistentialTraitRef<Cx>>> {
        let first = self.0.first()?;
        match first.skip_binder() {
            ty::ExistentialPredicate::Trait(of) => Some(first.rebind(of)),
            _ => None,
        }
    }
    fn auto_traits(self) -> impl IntoIterator<Item = Def> {
        self.iter().filter_map(|one| match one.skip_binder() {
            ty::ExistentialPredicate::AutoTrait(def) => Some(def),
            _ => None,
        })
    }
    fn projection_bounds(
        self,
    ) -> impl IntoIterator<Item = Binder<Cx, ty::ExistentialProjection<Cx>>> {
        self.iter().filter_map(|one| match one.skip_binder() {
            ty::ExistentialPredicate::Projection(of) => Some(one.rebind(of)),
            _ => None,
        })
    }
}
impl Relate<Cx> for List<Existential> {
    fn relate<R: TypeRelation<Cx>>(relation: &mut R, a: Self, b: Self) -> RelateResult<Cx, Self> {
        use ty::ExistentialPredicate::{AutoTrait, Projection, Trait};
        let unlike = || TypeError::ExistentialMismatch(ExpectedFound::new(a, b));
        if a.0.len() != b.0.len() {
            return Err(unlike());
        }
        let mut all = Vec::new();
        for (one, other) in a.iter().zip(b.iter()) {
            let same = match (one.skip_binder(), other.skip_binder()) {
                (Trait(a), Trait(b)) => Trait(
                    relation
                        .relate(one.rebind(a), other.rebind(b))?
                        .skip_binder(),
                ),
                (Projection(a), Projection(b)) => Projection(
                    relation
                        .relate(one.rebind(a), other.rebind(b))?
                        .skip_binder(),
                ),
                (AutoTrait(a), AutoTrait(b)) if a == b => AutoTrait(a),
                _ => return Err(unlike()),
            };
            all.push(one.rebind(same));
        }
        Ok(list(&all))
    }
}

/// What holds around a question, or what a trait or impl asks.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Clauses(In<WithCachedTypeInfo<List<Clause<Cx>>>>);

impl Clauses {
    pub fn new(all: &[Clause<Cx>]) -> Self {
        let flags = ty::FlagComputation::for_clauses(all);
        let held = WithCachedTypeInfo {
            internee: list(all),
            flags: flags.flags,
            outer_exclusive_binder: flags.outer_exclusive_binder,
        };
        Self(held.stored())
    }
}
impl Debug for Clauses {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.internee.fmt(f)
    }
}
impl Flags for Clauses {
    fn flags(&self) -> TypeFlags {
        self.0.flags
    }
    fn outer_exclusive_binder(&self) -> DebruijnIndex {
        self.0.outer_exclusive_binder
    }
}
impl SliceLike for Clauses {
    type Item = Clause<Cx>;
    type IntoIter = std::iter::Copied<std::slice::Iter<'static, Clause<Cx>>>;
    fn iter(self) -> Self::IntoIter {
        self.0.internee.iter()
    }
    fn as_slice(&self) -> &[Clause<Cx>] {
        self.0.internee.0
    }
}
impl TypeVisitable<Cx> for Clauses {
    fn visit_with<V: TypeVisitor<Cx>>(&self, visitor: &mut V) -> V::Result {
        visitor.visit_clauses(*self)
    }
}
impl TypeSuperVisitable<Cx> for Clauses {
    fn super_visit_with<V: TypeVisitor<Cx>>(&self, visitor: &mut V) -> V::Result {
        self.0.internee.visit_with(visitor)
    }
}
impl TypeFoldable<Cx> for Clauses {
    fn try_fold_with<F: FallibleTypeFolder<Cx>>(self, folder: &mut F) -> Result<Self, F::Error> {
        folder.try_fold_clauses(self)
    }
    fn fold_with<F: TypeFolder<Cx>>(self, folder: &mut F) -> Self {
        folder.fold_clauses(self)
    }
}
impl TypeSuperFoldable<Cx> for Clauses {
    fn try_super_fold_with<F: FallibleTypeFolder<Cx>>(
        self,
        folder: &mut F,
    ) -> Result<Self, F::Error> {
        let new = self.0.internee.try_fold_with(folder)?;
        Ok(if new == self.0.internee {
            self
        } else {
            Self::new(new.0)
        })
    }
    fn super_fold_with<F: TypeFolder<Cx>>(self, folder: &mut F) -> Self {
        let new = self.0.internee.fold_with(folder);
        if new == self.0.internee {
            self
        } else {
            Self::new(new.0)
        }
    }
}
impl inherent::Clauses<Cx> for Clauses {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Env(pub Clauses);

impl TypeVisitable<Cx> for Env {
    fn visit_with<V: TypeVisitor<Cx>>(&self, visitor: &mut V) -> V::Result {
        self.0.visit_with(visitor)
    }
}
impl TypeFoldable<Cx> for Env {
    fn try_fold_with<F: FallibleTypeFolder<Cx>>(self, folder: &mut F) -> Result<Self, F::Error> {
        Ok(Self(self.0.try_fold_with(folder)?))
    }
    fn fold_with<F: TypeFolder<Cx>>(self, folder: &mut F) -> Self {
        Self(self.0.fold_with(folder))
    }
}
impl inherent::ParamEnv<Cx> for Env {
    fn caller_bounds(
        self,
    ) -> ty::CallerBoundsAccessor<Cx, impl Iterator<Item = Clause<Cx>>, ty::NoClauses> {
        ty::CallerBoundsAccessor::new(self.0.iter())
    }
}

// ---- What the solver keeps ----

impl TypeVisitable<Cx> for In<ty::solve::ExternalConstraintsData<Cx>> {
    fn visit_with<V: TypeVisitor<Cx>>(&self, visitor: &mut V) -> V::Result {
        self.0.visit_with(visitor)
    }
}
impl TypeFoldable<Cx> for In<ty::solve::ExternalConstraintsData<Cx>> {
    fn try_fold_with<F: FallibleTypeFolder<Cx>>(self, folder: &mut F) -> Result<Self, F::Error> {
        if self.0.is_empty() {
            return Ok(self);
        }
        Ok(self.0.clone().try_fold_with(folder)?.stored())
    }
    fn fold_with<F: TypeFolder<Cx>>(self, folder: &mut F) -> Self {
        if self.0.is_empty() {
            return self;
        }
        self.0.clone().fold_with(folder).stored()
    }
}
impl std::borrow::Borrow<ty::solve::inspect::Probe<Cx>> for In<ty::solve::inspect::Probe<Cx>> {
    fn borrow(&self) -> &ty::solve::inspect::Probe<Cx> {
        self.0
    }
}
