// A trait of an outer scope stays usable for methods when an inner scope gives its name to something else.
trait Shape { fn area(&self) { println!("Shape::area") } }
impl Shape for u8 {}
fn by_fn() { #[allow(non_snake_case)] fn Shape() {} Shape(); 1u8.area() }
fn by_struct() { struct Shape; let _ = Shape; 1u8.area() }
fn by_param<Shape>(_: Shape) { 1u8.area() }
fn by_trait() { trait Shape { fn other(&self) {} } impl Shape for u8 {} 1u8.other(); 1u8.area() }
fn main() { by_fn(); by_struct(); by_param(1); by_trait() }
