// The same with a named import in a block: the module `thing` of the root is meant.
mod m {
    mod a { pub fn thing() { println!("m::a::thing, the fn") } pub(in crate::m) mod thing { #[allow(dead_code)] pub fn f() { println!("m::a::thing::f") } } }
    pub use self::a::thing;
}
mod thing { pub fn f() { println!("root::thing::f") } }
fn main() { use m::thing; thing(); thing::f() }
