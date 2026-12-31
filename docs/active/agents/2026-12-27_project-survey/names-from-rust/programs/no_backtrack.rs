// The first part of a path is decided alone. No second try further out if the rest is not there.
mod a { pub fn run() { println!("a::run") } }
mod b { mod a {} pub fn go() { a::run() } }
fn main() { b::go(); a::run() }
