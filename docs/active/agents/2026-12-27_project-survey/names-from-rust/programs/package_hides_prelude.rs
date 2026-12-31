// edition: 2021
// After tests/ui/resolve/extern-prelude.rs: a package name goes before the prelude.
extern crate std as Vec;
mod m { pub fn f() { let x = Vec::cmp::max(1, 2); println!("Vec is the package: {x}"); } }
fn main() { m::f(); }
