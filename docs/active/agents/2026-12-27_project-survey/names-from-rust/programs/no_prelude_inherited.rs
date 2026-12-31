// `no_implicit_prelude` on a module holds for the modules in it.
fn drop(_: u8) { println!("root::drop") }
#[no_implicit_prelude] mod a { pub mod b { use super::super::*; pub fn go() { drop(1) } } pub mod c { pub fn go() { drop(1) } } }
fn main() { a::b::go() }
