// A `mod` in a function sees nothing of the function. `super` in it is the module of the function.
fn run() { println!("root::run") }
fn drop(_: u8) { println!("root::drop") }
fn main() { #[allow(dead_code)] fn run() { println!("block::run") } mod m { pub fn go() { super::run(); drop(1u8) } } m::go(); drop(1) }
