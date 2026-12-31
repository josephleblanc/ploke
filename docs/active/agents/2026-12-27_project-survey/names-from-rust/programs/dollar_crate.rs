// `$crate` is the crate of the macro. (With two crates: folder edition_2015.)
#[macro_export] macro_rules! go { () => { $crate::run() } }
pub fn run() { println!("crate::run") }
mod other { #[allow(dead_code)] fn run() { println!("other::run") } pub fn call() { crate::go!() } }
fn main() { other::call() }
