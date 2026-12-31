// `no_implicit_prelude` in edition 2021: also macros of an own `#[macro_use] extern crate` are gone.
#![no_implicit_prelude]
#[macro_use] extern crate dep;
fn main() { go!() }
