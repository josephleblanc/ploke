mod x { pub fn run() { println!("x::run") } } mod y { pub fn run() { println!("y::run") } }
pub use x::*; pub use y::*;
