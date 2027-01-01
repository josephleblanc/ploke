#![no_core]
//! A few items as they are declared in `core`, without what stands around them.

extern crate self as core;

pub mod fmt {
    mod rt {
        pub struct Argument<'a> {
            of: &'a u8,
        }
        impl Argument<'_> {
            pub const fn new_display<T: crate::marker::Copy>(x: &T) -> Argument<'_> {}
            pub fn show(&self) {}
        }
    }
}

pub mod marker {
    #[lang = "sized"]
    #[rustc_deny_explicit_impl]
    pub trait Sized: MetaSized {}
    #[lang = "meta_sized"]
    #[rustc_deny_explicit_impl]
    pub trait MetaSized: PointeeSized {}
    #[lang = "pointee_sized"]
    #[rustc_deny_explicit_impl]
    pub trait PointeeSized {}
    pub trait Copy: Clone {}
    #[rustc_builtin_macro]
    pub macro Copy($item:item) {}
    pub unsafe auto trait Send {}
    pub unsafe auto trait Sync {}
    #[rustc_deny_explicit_impl]
    pub trait Tuple {}
    #[rustc_deny_explicit_impl]
    pub trait DiscriminantKind {
        type Discriminant: Copy;
    }
    pub trait StructuralPartialEq {}
    pub trait Unsize<T: PointeeSized>: PointeeSized {}
    impl<T: PointeeSized> !Send for *const T {}
    #[lang = "phantom_data"]
    pub struct PhantomData<T: PointeeSized>;
}

pub mod clone {
    #[rustc_builtin_macro]
    pub macro Clone($item:item) {}
    pub trait Clone: Sized {
        fn clone(&self) -> Self;
    }
    impl Clone for u8 {
        fn clone(&self) -> Self { *self }
    }
    impl<T: crate::marker::PointeeSized> Clone for &T {
        fn clone(&self) -> Self { *self }
    }
}

pub mod pin {
    pub macro pin($value:expr $(,)?) { $value }
}

pub mod cmp {
    pub trait PartialEq<Rhs: ?Sized = Self> {
        fn eq(&self, other: &Rhs) -> bool;
    }
}

pub mod ops {
    pub enum ControlFlow<B, C = ()> { Continue(C), Break(B) }
    pub struct RangeInclusive<Idx> { start: Idx, end: Idx }
    impl<Idx> RangeInclusive<Idx> {
        pub const fn new(start: Idx, end: Idx) -> Self { Self { start, end } }
    }
    pub trait Try: FromResidual {
        type Output;
        type Residual;
        fn from_output(output: Self::Output) -> Self;
        fn branch(self) -> ControlFlow<Self::Residual, Self::Output>;
    }
    pub trait FromResidual<R = <Self as Try>::Residual> {
        fn from_residual(residual: R) -> Self;
    }
    pub trait Drop {
        fn drop(&mut self);
    }
    pub trait Deref {
        type Target: ?Sized;
        fn deref(&self) -> &Self::Target;
    }
    #[lang = "deref_mut"]
    pub trait DerefMut: Deref {
        fn deref_mut(&mut self) -> &mut Self::Target;
    }
    impl<T: ?Sized> Deref for &T {
        type Target = T;
        fn deref(&self) -> &T { *self }
    }
    impl<T: ?Sized> Deref for &mut T {
        type Target = T;
        fn deref(&self) -> &T { *self }
    }
    pub trait Index<Idx: ?Sized> {
        type Output: ?Sized;
        fn index(&self, index: Idx) -> &Self::Output;
    }
    pub trait FnOnce<Args: crate::marker::Tuple> {
        type Output;
        extern "rust-call" fn call_once(self, args: Args) -> Self::Output;
    }
    pub trait FnMut<Args: crate::marker::Tuple>: FnOnce<Args> {
        extern "rust-call" fn call_mut(&mut self, args: Args) -> Self::Output;
    }
    pub trait Fn<Args: crate::marker::Tuple>: FnMut<Args> {
        extern "rust-call" fn call(&self, args: Args) -> Self::Output;
    }
    pub struct Range<Idx> {
        pub start: Idx,
        pub end: Idx,
    }
    impl Iterator for Range<usize> {
        type Item = usize;
        fn next(&mut self) -> Option<usize> { None }
    }
    pub trait CoerceUnsized<T: crate::marker::PointeeSized> {}
}

pub mod range {
    pub struct Range<Idx> {
        pub start: Idx,
        pub end: Idx,
    }
}

pub mod option {
    pub enum Option<T> {
        None,
        Some(T),
    }
    impl<T> Option<T> {
        pub const fn is_some(&self) -> bool { true }
        pub fn map<U, F: FnOnce(T) -> U>(self, f: F) -> Option<U> { None }
        pub fn as_deref(&self) -> Option<&T::Target> where T: crate::ops::Deref { None }
        pub fn unwrap(self) -> T { loop {} }
        #[unstable(feature = "option_reference_flattening", issue = "149221")]
        pub fn flatten_all(self) -> u8 { 0 }
        fn hidden(&self) -> u8 { 0 }
    }
    impl<T: Clone> Option<&T> {
        pub fn cloned(self) -> Option<T> { None }
    }
}

pub mod future {
    pub trait Future {
        type Output;
    }
    pub trait IntoFuture {
        type Output;
        type IntoFuture: Future<Output = Self::Output>;
        fn into_future(self) -> Self::IntoFuture;
    }
    impl<F: Future> IntoFuture for F {
        type Output = F::Output;
        type IntoFuture = F;
        fn into_future(self) -> Self::IntoFuture { self }
    }
    pub struct Ready<T>(Option<T>);
    impl<T> Future for Ready<T> {
        type Output = T;
    }
}

pub mod result {
    pub enum Result<T, E> {
        Ok(T),
        Err(E),
    }
    impl<T, E> Result<T, E> {
        pub fn ok(self) -> Option<T> { None }
        pub const fn as_ref(&self) -> Result<&T, &E> { loop {} }
    }
}

pub mod iter {
    pub struct Map<I, F> {
        iter: I,
        f: F,
    }
    pub struct Rev<T> {
        iter: T,
    }
    pub struct Enumerate<I> {
        iter: I,
        count: usize,
    }
    impl<I: Iterator> Iterator for Enumerate<I> {
        type Item = (usize, <I as Iterator>::Item);
        fn next(&mut self) -> Option<(usize, <I as Iterator>::Item)> { None }
    }
    pub trait Iterator {
        type Item;
        fn next(&mut self) -> Option<Self::Item>;
        fn count(self) -> usize where Self: Sized { 0 }
        fn enumerate(self) -> Enumerate<Self> where Self: Sized { loop {} }
        fn rev(self) -> Rev<Self> where Self: Sized { loop {} }
        fn map<B, F>(self, f: F) -> Map<Self, F> where Self: Sized, F: FnMut(Self::Item) -> B { loop {} }
        #[unstable(feature = "iter_intersperse", issue = "79524")]
        fn intersperse(self, separator: Self::Item) -> Rev<Self> where Self: Sized { loop {} }
    }
    impl<I: Iterator + ?Sized> Iterator for &mut I {
        type Item = I::Item;
        fn next(&mut self) -> Option<I::Item> { None }
    }
    #[rustc_skip_during_method_dispatch(array, boxed_slice)]
    pub trait IntoIterator {
        type Item;
        type IntoIter: Iterator<Item = Self::Item>;
        fn into_iter(self) -> Self::IntoIter;
    }
    impl<I: Iterator> IntoIterator for I {
        type Item = I::Item;
        type IntoIter = I;
        fn into_iter(self) -> I { self }
    }
}

pub mod slice {
    pub struct Iter<'a, T: 'a> {
        end: *const T,
        marker: &'a T,
    }
    impl<'a, T> Iterator for Iter<'a, T> {
        type Item = &'a T;
        fn next(&mut self) -> Option<&'a T> { None }
    }
    pub trait SliceIndex<T: ?Sized> {
        type Output: ?Sized;
    }
    impl<T> SliceIndex<[T]> for usize {
        type Output = T;
    }
    impl<T> SliceIndex<[T]> for crate::ops::Range<usize> {
        type Output = [T];
    }
    impl<T> SliceIndex<[T]> for crate::range::Range<usize> {
        type Output = [T];
    }
    impl<T, I: SliceIndex<[T]>> crate::ops::Index<I> for [T] {
        type Output = I::Output;
        fn index(&self, index: I) -> &I::Output { loop {} }
    }
    impl<T> [T] {
        pub const fn len(&self) -> usize { 0 }
        pub fn iter(&self) -> Iter<'_, T> { loop {} }
        pub fn first(&self) -> Option<&T> { None }
    }
    impl<'a, T> IntoIterator for &'a [T] {
        type Item = &'a T;
        type IntoIter = Iter<'a, T>;
        fn into_iter(self) -> Iter<'a, T> { self.iter() }
    }
    impl<T> crate::ops::Index<usize> for [T] {
        type Output = T;
        fn index(&self, index: usize) -> &T { loop {} }
    }
}

pub mod array {
    pub struct IntoIter<T, const N: usize> {
        data: [T; N],
    }
    impl<T, const N: usize> Iterator for IntoIter<T, N> {
        type Item = T;
        fn next(&mut self) -> Option<T> { None }
    }
    impl<T, const N: usize> IntoIterator for [T; N] {
        type Item = T;
        type IntoIter = IntoIter<T, N>;
        fn into_iter(self) -> IntoIter<T, N> { loop {} }
    }
    impl<'a, T, const N: usize> IntoIterator for &'a [T; N] {
        type Item = &'a T;
        type IntoIter = crate::slice::Iter<'a, T>;
        fn into_iter(self) -> crate::slice::Iter<'a, T> { loop {} }
    }
}

pub mod str {
    pub trait FromStr: Sized {
        type Err;
        fn from_str(s: &str) -> Result<Self, Self::Err>;
    }
    pub struct ParseBoolError {
        _priv: (),
    }
    impl FromStr for bool {
        type Err = ParseBoolError;
        fn from_str(s: &str) -> Result<bool, ParseBoolError> { loop {} }
    }
    impl str {
        pub const fn len(&self) -> usize { 0 }
        pub fn parse<F: FromStr>(&self) -> Result<F, F::Err> { loop {} }
        pub fn trim(&self) -> &str { self }
    }
}

pub mod ptr {
    #[rustc_deny_explicit_impl]
    pub trait Pointee: crate::marker::PointeeSized {
        type Metadata: Copy;
    }
    pub struct DynMetadata<Dyn: ?Sized>(crate::marker::PhantomData<Dyn>);
    pub struct NonNull<T: ?Sized> {
        pointer: crate::pattern_type!(*const T is !null),
    }
    impl<T: ?Sized> Clone for NonNull<T> {
        fn clone(&self) -> Self { loop {} }
    }
}


pub mod num {
    impl u8 {
        pub const MAX: Self = 255;
        pub const fn leading_zeros(self) -> u32 { 0 }
    }
}

pub mod ffi {
    pub type c_int = i32;
}

pub mod mem {
    pub const fn swap<T>(x: &mut T, y: &mut T) {}
    /// Not in the real one. For `impl` in an input.
    pub fn count_all(items: &mut impl Iterator<Item = u8>) -> usize { 0 }
}

pub mod prelude {
    pub mod rust_2015 {
        pub use super::rust_2024::*;
    }
    pub mod rust_2018 {
        pub use super::rust_2024::*;
    }
    pub mod rust_2021 {
        pub use super::rust_2024::*;
    }
    pub mod rust_2024 {
        pub use crate::clone::Clone;
        pub use crate::iter::{IntoIterator, Iterator};
        pub use crate::marker::{Copy, Send, Sized, Sync};
        pub use crate::ops::{Drop, Fn, FnMut, FnOnce};
        pub use crate::option::Option::{self, None, Some};
        pub use crate::result::Result::{self, Err, Ok};
    }
}
