// As trait_two_globs with the method of the second trait.
mod a { pub trait Shape { fn area(&self) { println!("a::Shape") } } impl Shape for u8 {} }
mod b { pub trait Shape { fn size(&self) { println!("b::Shape") } } impl Shape for u8 {} }
use a::*; use b::*;
fn main() { 1u8.size(); }
