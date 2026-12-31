// `Self` in the head of a struct is that struct.
use std::marker::PhantomData;
trait Has { const N: u8; } impl Has for S { const N: u8 = 7; }
#[allow(dead_code)] struct S where Self: Has { x: PhantomData<fn() -> Self>, y: [u8; 1] }
trait Is<T> { fn run() { println!("S is S") } } impl<T> Is<T> for T {}
fn is<T, U>(_: fn(S) -> PhantomData<fn() -> T>) where T: Is<U> { <T as Is<U>>::run() }
fn main() { is::<_, S>(|s| s.x); println!("{}", S::N) }
