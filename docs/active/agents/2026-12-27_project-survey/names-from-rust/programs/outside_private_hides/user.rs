// The private `run` of the package hides the public one behind the package's glob.
fn run() { println!("user::run") }
fn main() { use dep::*; run(); seen() }
