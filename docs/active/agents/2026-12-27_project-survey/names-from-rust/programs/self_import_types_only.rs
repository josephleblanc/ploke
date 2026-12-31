// `use m::thing::{self}` brings only the type side (here the module), not the function of the same name.
mod m { pub mod thing { pub fn f() { println!("mod thing") } } #[allow(dead_code)] pub fn thing() { println!("m::thing, a fn") } }
mod v { pub fn thing() { println!("v::thing") } }
use m::thing::{self}; use v::*;
fn main() { thing(); thing::f() }
