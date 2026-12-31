// `extern crate x as y` in the root gives a package name for all modules; elsewhere it is only an item of that module.
extern crate core as kern; extern crate self as me;
pub fn run() { println!("root::run") }
mod a { pub fn go() { println!("{}", kern::cmp::max(1, 2)); println!("{}", ::kern::cmp::max(1, 3)); ::me::run(); me::run() } }
fn main() { a::go() }
