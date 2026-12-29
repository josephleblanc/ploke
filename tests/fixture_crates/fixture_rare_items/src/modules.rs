//! Rare forms of modules. This file has a condition.
//!
//! A second paragraph.
#![cfg(not(feature = "absent"))]
#![allow(dead_code)]

/// Attributes and conditions outside,
#[allow(unused)]
#[cfg(not(feature = "missing"))]
pub(in crate::modules) mod inline {
    //! and docs inside.
    #![allow(clippy::all)]
    const INSIDE: u8 = 1;
}
