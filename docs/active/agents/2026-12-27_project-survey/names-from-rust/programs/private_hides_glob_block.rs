// As private_hides_glob, but the glob stands in a function: the outer `run` is meant.
mod inner { pub fn run() { println!("inner::run") } }
mod m {
    #[allow(dead_code)] fn run() { println!("m::run") }
    pub use crate::inner::*;
}
fn run() { println!("root::run") }
fn main() {
    use m::*;
    run()
}
