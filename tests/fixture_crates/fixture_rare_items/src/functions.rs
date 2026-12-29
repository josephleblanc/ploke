//! Rare forms of functions and their parameters.
#![allow(dead_code, unused_variables, unused_mut)]

use std::fmt::{Debug, Display};

/// Every kind of generic parameter, attributes and a condition.
///
/// A second paragraph.
#[inline]
#[must_use = "it is a count"]
#[cfg(not(feature = "absent"))]
pub(in crate::functions) fn generic<'a, 'b: 'a, T: Clone + 'a, const N: usize>(
    list: &'a [T; N],
    text: &'b str,
) -> usize
where
    T: Debug + Display,
    Option<T>: Clone,
    'b: 'a,
{
    N
}

/// Patterns, and a parameter that a condition switches off.
fn patterns(
    mut count: u8,
    (left, right): (u8, u8),
    _: u8,
    #[cfg(feature = "absent")] absent: u8,
    #[allow(unused)] whole @ [first, ..]: [u8; 2],
    ref last: u8,
) {
}

const unsafe extern "C" fn qualified(value: u8) -> u8 {
    value
}

async fn later() {}

#[cfg(not(feature = "absent"))]
unsafe extern "C" {
    /// A condition of its own, besides that of the block.
    #[link_name = "length_of_text"]
    #[cfg(not(feature = "missing"))]
    pub fn length(text: *const u8) -> usize;

    #[cfg(feature = "absent")]
    fn absent();

    fn printf(format: *const u8, ...) -> i32;

    safe fn abs(value: i32) -> i32;
}
