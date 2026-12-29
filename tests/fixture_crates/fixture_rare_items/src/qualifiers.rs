//! Lifetimes and constants in the generic parameters of an item.
#![allow(dead_code)]

/// Every kind of predicate.
pub struct Borrowed<'a, 'b, 'c, F>(&'a u8, &'b u8, &'c u8, F)
where
    'a: 'b + 'c,
    for<'x, 'y> F: Fn(&'x u8, &'y u8),
    for<> F: Clone,
    'b:,
    F: 'c;

pub struct Computed<const N: usize = { 1 + 2 }>([u8; N]);
