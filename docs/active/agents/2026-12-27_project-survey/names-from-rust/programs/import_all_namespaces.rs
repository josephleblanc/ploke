// One `use` brings the name in each namespace in which it is there; each can come from another place.
mod m { pub mod thing { pub fn f() { println!("mod thing") } } pub fn thing() { println!("fn thing") } }
mod t { #[allow(non_camel_case_types, dead_code)] pub struct part {} } mod v { pub fn part() { println!("v::part") } }
use m::thing; use t::part; use v::*;
fn main() { thing(); thing::f(); part(); let _ = part {}; }
