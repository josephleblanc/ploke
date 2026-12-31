// Both packages are there. The root gives `one` the name `two`.
extern crate one as two;
mod a { pub fn go() { two::run(); ::two::run(); one::run() } }
fn main() { a::go() }
