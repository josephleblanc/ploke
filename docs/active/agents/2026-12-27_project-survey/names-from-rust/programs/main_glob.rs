// `main` can come from a glob too.
mod a { pub fn main() { println!("a::main") } }
use a::*;
