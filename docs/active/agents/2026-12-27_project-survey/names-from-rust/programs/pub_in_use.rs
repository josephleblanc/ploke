// Reference: the path of `pub(in ..)` must name a module directly, not a name from a `use`.
mod a { pub mod b { pub(in crate::x) fn run() { println!("run") } pub fn go() { run() } } }
use a as x;
fn main() { a::b::go() }
