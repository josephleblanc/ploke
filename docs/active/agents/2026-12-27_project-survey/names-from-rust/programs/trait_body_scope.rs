// A body in a trait or an impl sees the module around, not the other functions of the trait.
fn run() { println!("root::run") }
trait T { fn run(&self) {} fn go(&self) { run(); fn inner() { run() } inner() } } impl T for u8 {}
fn main() { 1u8.go() }
