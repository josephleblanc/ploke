//! Rare forms of enums, unions, impls and associated items, and of their parts. Every value that a table compares
//! occurs here with something in it.
#![allow(dead_code, unused_variables, unused_mut)]

use std::fmt::{Debug, Display};

const LIMIT: i8 = 40;

/// Discriminants that are more than a number.
#[repr(i8)]
pub enum Discriminants {
    Negative = -1,
    Shifted = 1 << 2,
    Named = LIMIT,
    Next,
}

/// Generic parameters, conditions and attributes, on the enum, its variants and their fields.
#[derive(Clone)]
#[non_exhaustive]
#[cfg(not(feature = "absent"))]
pub enum Parts<'a, 'b: 'a, T: Clone + 'a = u8, const N: usize = 2>
where
    T: Debug + Display,
    Option<T>: Clone,
    'b: 'a,
{
    #[deprecated(note = "use `Second`")]
    #[cfg(not(feature = "absent"))]
    First(
        #[cfg(feature = "absent")] u8,
        #[cfg(not(feature = "absent"))]
        #[allow(unused)]
        &'a T,
        &'b str,
    ),
    #[cfg(feature = "absent")]
    Absent,
    Second {
        #[cfg(not(feature = "absent"))]
        #[allow(unused)]
        list: [T; N],
        size: u8,
    },
    Third,
}

/// Generic parameters, conditions and attributes, on the union and its fields.
#[repr(C)]
#[cfg(not(feature = "absent"))]
pub union Overlay<T: Copy, const N: usize>
where
    T: Debug,
{
    #[cfg(not(feature = "absent"))]
    #[allow(unused)]
    pub(crate) list: [T; N],
    #[cfg(feature = "absent")]
    absent: u8,
    pub(in crate::parts) first: T,
}

pub struct Holder<'a, T, const N: usize>(&'a [T; N]);

pub trait Shape {
    /// With a default.
    #[allow(unused)]
    #[cfg(not(feature = "absent"))]
    const CORNERS: u32 = 2 + 2;

    /// With parameters of its own.
    #[allow(unused)]
    #[cfg(not(feature = "absent"))]
    type Part<'p, U: Clone>: Debug
    where
        Self: 'p,
        U: Display;

    fn part<'p, U: Clone + Display>(&'p self, unit: U) -> Self::Part<'p, U>;
}

#[cfg(not(feature = "absent"))]
impl<'a, T: Debug, const N: usize> Shape for Holder<'a, T, N>
where
    T: Clone,
    Vec<T>: Clone,
{
    #[cfg(not(feature = "absent"))]
    const CORNERS: u32 = 3;

    type Part<'p, U: Clone>
        = Option<&'p T>
    where
        Self: 'p,
        U: Display;

    fn part<'p, U: Clone + Display>(&'p self, unit: U) -> Self::Part<'p, U> {
        self.0.first()
    }
}

impl<'a, T, const N: usize> Holder<'a, T, N> {
    /// Attributes, a condition, and every kind of generic parameter.
    #[inline]
    #[must_use = "it is a count"]
    #[cfg(not(feature = "absent"))]
    pub(in crate::parts) fn generic<'b: 'a, U: Into<u8> + 'b, const M: usize>(
        &'b self,
        unit: U,
    ) -> usize
    where
        U: Clone,
        Option<U>: Clone,
        'b: 'a,
    {
        M
    }

    /// Patterns, and a parameter that a condition switches off.
    fn patterns(
        &self,
        mut count: u8,
        (left, right): (u8, u8),
        _: u8,
        #[cfg(feature = "absent")] absent: u8,
        ref last: u8,
    ) {
    }

    fn by_value(mut self) {}

    fn boxed(self: Box<Self>) {}

    /// The same receiver, short and in full.
    fn short(&mut self) {}

    fn in_full(self: &mut Self) {}
}
