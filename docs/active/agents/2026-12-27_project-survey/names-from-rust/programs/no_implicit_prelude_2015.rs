// edition: 2015
// `no_implicit_prelude` in edition 2015: the macros of std stay, `drop` does not.
#![no_implicit_prelude]
fn drop(_: u8) { println!("root::drop") }
mod a { pub fn go() { println!("{}", 1) } }
fn main() { a::go(); drop(1) }
