// In `impl a::Shape for X` the methods of `a::Shape` can be called with a dot, without a `use`. Outside of it they cannot.
mod a { pub trait Shape { fn area(&self) { println!("Shape::area") } fn go(&self); } }
mod b { pub trait Other { fn area(self: &&Self) { println!("Other::area, by reference") } } impl<T> Other for T {} }
use b::Other;
struct X;
impl a::Shape for X { fn go(&self) { self.area(); inner(self); fn inner(x: &X) { x.area() } } }
fn main() { a::Shape::go(&X); (&X).area(); }
