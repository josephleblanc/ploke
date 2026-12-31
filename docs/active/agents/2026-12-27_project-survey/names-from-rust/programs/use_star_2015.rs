// edition: 2015
// `use *;` and `use {..}` in edition 2015: from the root.
mod a { use *; pub fn go() { run() } }
mod b { use {run as other}; pub fn go() { other() } }
fn run() { println!("root::run") }
fn main() { a::go(); b::go() }
