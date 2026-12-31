// A name that comes only through several globs in a circle.
mod a { pub use crate::b::*; pub fn x() { println!("a::x") } }
mod b { pub use crate::a::*; pub fn y() { println!("b::y") } }
fn main() { a::y(); b::x(); e::a_only::z(); unused::a_only::z() }
mod c { pub mod a_only { pub fn z() { println!("z") } } }
mod d { pub use crate::c::*; }
mod e { pub use crate::d::*; }
mod a2 { }
pub mod unused { pub use crate::e::a_only; }
