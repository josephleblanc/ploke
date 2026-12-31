mod inner { pub fn run() { println!("dep::inner::run") } pub fn seen() { println!("dep::inner::seen") } }
#[allow(dead_code)] fn run() {}
pub use inner::*;
