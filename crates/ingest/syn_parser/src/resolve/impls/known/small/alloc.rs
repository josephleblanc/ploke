#![no_std]
//! The same for `alloc`.

pub mod alloc {
    pub unsafe trait Allocator {}
    pub struct Global;
    unsafe impl Allocator for Global {}
}

pub mod boxed {
    use crate::alloc::{Allocator, Global};
    pub struct Box<T: ?Sized, A: Allocator = Global>(*const T, A);
    impl<T: ?Sized, A: Allocator> core::ops::Deref for Box<T, A> {
        type Target = T;
        fn deref(&self) -> &T { loop {} }
    }
    impl<T, A: Allocator> Box<T, A> {
        pub fn into_inner(boxed: Self) -> T { loop {} }
    }
    impl<T: ?Sized + core::marker::Unsize<U>, U: ?Sized, A: Allocator>
        core::ops::CoerceUnsized<Box<U, A>> for Box<T, A> {}
    impl<I: Iterator + ?Sized, A: Allocator> Iterator for Box<I, A> {
        type Item = I::Item;
        fn next(&mut self) -> Option<I::Item> { None }
    }
}

pub mod vec {
    use crate::alloc::{Allocator, Global};
    pub struct Vec<T, A: Allocator = Global> {
        buf: *const T,
        len: usize,
        alloc: A,
    }
    impl<T> Vec<T> {
        pub const fn new() -> Self { loop {} }
    }
    impl<T, A: Allocator> Vec<T, A> {
        pub const fn len(&self) -> usize { self.len }
        pub fn push(&mut self, value: T) {}
        pub fn pop(&mut self) -> Option<T> { None }
    }
    impl<T, A: Allocator> core::ops::Deref for Vec<T, A> {
        type Target = [T];
        fn deref(&self) -> &[T] { loop {} }
    }
    pub struct IntoIter<T, A: Allocator = Global> {
        buf: *const T,
        alloc: A,
    }
    impl<T, A: Allocator> Iterator for IntoIter<T, A> {
        type Item = T;
        fn next(&mut self) -> Option<T> { None }
    }
    impl<T, A: Allocator> IntoIterator for Vec<T, A> {
        type Item = T;
        type IntoIter = IntoIter<T, A>;
        fn into_iter(self) -> IntoIter<T, A> { loop {} }
    }
    impl<'a, T, A: Allocator> IntoIterator for &'a Vec<T, A> {
        type Item = &'a T;
        type IntoIter = core::slice::Iter<'a, T>;
        fn into_iter(self) -> core::slice::Iter<'a, T> { loop {} }
    }
}

pub mod slice {
    use crate::{alloc::Allocator, boxed::Box, vec::Vec};
    pub use core::slice::*;
    impl<T> [T] {
        pub fn into_vec<A: Allocator>(self: Box<Self, A>) -> Vec<T, A> { loop {} }
        pub fn to_vec(&self) -> Vec<T> where T: Clone { loop {} }
    }
}
