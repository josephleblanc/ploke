// `no_implicit_prelude` in edition 2015: macros of an own `#[macro_use] extern crate` stay.
#![no_implicit_prelude]
#[macro_use] extern crate dep;
fn main() { go!() }
