// The module has its own `Shape`, a macro and a function. The trait `Shape` of the glob is still in scope for methods.
mod shapes { pub trait Shape { fn area(&self) { println!("Shape::area") } } impl Shape for u8 {} }
mod a { use dep::Shape; use crate::shapes::*; pub fn go() { Shape!(); 1u8.area() } }
mod b { use crate::shapes::*; #[allow(non_snake_case, dead_code)] fn Shape() {} pub fn go() { 2u8.area() } }
fn main() { a::go(); b::go() }
