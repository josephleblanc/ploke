// edition: 2021
// Two globs bring a struct and a trait of one name. Do the methods of the trait work?
mod a { pub struct Foo; }
mod b { pub trait Foo { fn go(&self) { println!("b::Foo::go"); } } impl Foo for i32 {} }
mod first { use crate::a::*; use crate::b::*; pub fn f() { 1i32.go(); } }
mod last { use crate::b::*; use crate::a::*; pub fn f() { 1i32.go(); } }
fn main() { first::f(); last::f(); }
