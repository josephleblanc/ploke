// Items of a trait are as visible as the trait; variants as the enum.
mod m { pub trait T { fn run() { println!("T::run") } } pub enum E { A } impl T for E {} impl E { fn run() { println!("E::run, private") } pub fn go(self) { Self::run() } } }
use m::T;
fn main() { m::E::A.go(); <m::E as T>::run() }
