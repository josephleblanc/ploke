// `#[macro_use]` brings also a macro that is not public (under a lint).
#![allow(private_macro_use)]
#[macro_use] extern crate dep;
fn main() { hidden!() }
