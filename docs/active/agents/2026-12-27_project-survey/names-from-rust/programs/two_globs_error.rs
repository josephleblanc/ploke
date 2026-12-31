// Two globs, two different items, and the name is used: an error. The same item twice is no problem.
mod a { pub fn run() {} pub fn same() { println!("same") } } mod b { pub fn run() {} pub use crate::a::same; }
use a::*; use b::*;
fn main() { same(); run() }
