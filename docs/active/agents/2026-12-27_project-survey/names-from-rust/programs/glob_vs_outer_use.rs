// In a body a glob of the block goes before the module around it.
mod m { pub fn run() { println!("m::run") } } fn run() { println!("root::run") }
fn main() { run(); { use m::*; run() } }
