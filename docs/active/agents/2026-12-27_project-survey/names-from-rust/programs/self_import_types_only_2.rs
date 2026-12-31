// The same with `P::self` and with a rename.
mod m { pub mod thing { pub fn f() { println!("mod thing") } } #[allow(dead_code)] pub fn thing() { println!("m::thing, a fn") } }
fn other() { println!("root::other") }
fn main() { { use m::thing::self as other; other::f(); other() } }
