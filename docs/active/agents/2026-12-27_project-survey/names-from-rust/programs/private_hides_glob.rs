// A private name of a module hides what the module's own glob brings, also for those who cannot see the private one.
mod inner { pub fn run() { println!("inner::run") } }
mod m {
    #[allow(dead_code)] fn run() { println!("m::run") }
    pub use crate::inner::*;
}
mod user {
    use super::*;          // brings the crate root's `run`
    use super::m::*;       // brings nothing named `run`
    pub fn start() { run() }
}
fn run() { println!("root::run") }
fn main() { user::start() }
