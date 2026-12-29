//! Rare forms of traits and type aliases.
#![allow(dead_code, type_alias_bounds)]

use std::fmt::{Debug, Display};

/// Every kind of generic parameter and of item, attributes and a condition.
#[must_use]
#[allow(unused)]
#[cfg(not(feature = "absent"))]
pub(in crate::traits) unsafe trait Full<'a, 'b: 'a, T: Clone + 'a = u8, const N: usize = 2>:
    Debug + Send + 'a
where
    T: Debug + Display,
    Option<T>: Clone,
    'b: 'a,
{
    const FIRST: u8;
    const SECOND: u8 = 2;
    #[cfg(feature = "absent")]
    const ABSENT: u8;

    type One;
    type Two: Clone;
    #[cfg(feature = "absent")]
    type Absent;

    fn first(&self);
    fn second(&self) {}
    #[cfg(feature = "absent")]
    fn absent(&self);
}

trait Marker {}

/// Every kind of generic parameter, an attribute and a condition.
#[deprecated]
#[cfg(not(feature = "absent"))]
pub(in crate::traits) type Pair<'a, 'b: 'a, T: Clone + 'a = u8, const N: usize = 2>
where
    T: Debug + Display,
    Option<T>: Clone,
    'b: 'a,
= (&'a [T; N], &'b str);
