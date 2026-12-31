// One `pub use` brings a public fn and a module that is only visible in `m`. Outside of `m` only the fn is there.
mod m {
    mod a { pub fn thing() { println!("m::a::thing, the fn") } pub(in crate::m) mod thing { #[allow(dead_code)] pub fn f() { println!("m::a::thing::f") } } }
    pub use self::a::thing;
}
mod other { pub mod thing { pub fn f() { println!("other::thing::f") } } }
use m::*; use other::*;
fn main() { thing(); thing::f() }
