// A word in a macro looks for locals where the macro stands, and for items where it is called.
mod m { macro_rules! go { () => { run() } } pub(crate) use go; #[allow(dead_code)] pub fn run() { println!("m::run") } }
fn run() { println!("root::run") }
fn main() { #[allow(unused)] let other = 1; m::go!(); { fn run() { println!("block run") } m::go!(); } }
