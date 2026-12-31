mod a { pub fn run() {} pub fn same() { println!("a::same") } } mod b { pub fn run() {} pub use crate::a::same; }
use a::*; use b::*;
fn main() { same() }
