// A variant through a type alias and through `Self` is found by its type, not by its path.
#[derive(Debug)] #[allow(dead_code)] enum E { A, B } type X = E;
trait T { #[allow(non_snake_case)] fn A() -> &'static str { "T::A" } } impl T for E {}
fn main() { println!("{:?} {:?} {}", X::A, E::B, <X as T>::A()) }
