// The items of a trait or enum are not names in its bodies.
fn run() { println!("root::run") }
trait T { fn run() { println!("T::run") } fn go() { run() } }
struct S; impl T for S {}
fn main() { S::go() }
