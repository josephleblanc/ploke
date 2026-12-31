// The same item by two globs with different visibility: one item, seen with the wider one.
mod a { pub fn run() { println!("a::run") } }
mod m { use crate::a::*; pub use crate::a::*; pub fn go() { run() } }
fn main() { m::go(); m::run() }
