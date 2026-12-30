//! As `accepted.rs`, for what `expr` and `pat` mean in a macro of edition 2018.
#![crate_type = "lib"]
#![allow(unused)]

macro_rules! sink { ($($t:tt)*) => {}; }

macro_rules! or_token {
    ($e:expr) => { sink! { expr } };
    ($($t:tt)*) => { sink! { tokens } };
}
or_token! { a + b }
or_token! { _ }
or_token! { const { 1 } }

macro_rules! arms { ($($p:pat)|*) => { sink! { $([$p])* } }; }
arms! { a | Some(b) }
macro_rules! or_pattern {
    ($p:pat) => { sink! { pattern } };
    ($($t:tt)*) => { sink! { tokens } };
}
or_pattern! { | a }
or_pattern! { a }
