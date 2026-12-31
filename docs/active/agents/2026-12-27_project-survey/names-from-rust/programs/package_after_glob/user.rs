// A module that a glob brings comes before the package of the same name. `::dep` is always the package.
mod m { pub mod dep { pub fn run() { println!("m::dep::run") } } }
use m::*;
mod other { pub fn go() { dep::run() } }
fn main() { dep::run(); ::dep::run(); other::go() }
