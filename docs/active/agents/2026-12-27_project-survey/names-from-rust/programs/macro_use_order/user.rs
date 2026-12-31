// `#[macro_use] extern crate` is below the names of modules and above the prelude.
#[macro_use] extern crate dep;
mod m { macro_rules! go_ { () => { println!("own go") } } pub(crate) use go_ as go; }
mod a { use crate::m::go; pub fn f() { go!() } }
mod b { pub fn f() { go!(); println2!(); println!("{}", vec!()) } }
fn main() { a::f(); b::f() }
