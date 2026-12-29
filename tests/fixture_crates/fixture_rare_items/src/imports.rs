//! Rare forms of imports.
#![allow(unused_imports)]

use ::std::sync::{self};
#[cfg(not(feature = "absent"))]
pub(in crate::imports) use std::{
    fmt::{self as format, Write as _},
    io::*,
};

#[cfg(not(feature = "absent"))]
extern crate core as base;
extern crate self as own;
