// A private `use` of a name hides the glob, for others too: `m::run` is not there, and the outer `run` is meant.
mod x { pub fn run() { println!("x::run") } } mod y { pub fn run() { println!("y::run") } }
mod m { #[allow(unused_imports)] use crate::x::run; pub use crate::y::*; }
fn run() { println!("root::run") }
fn main() { { use m::*; run() } }
