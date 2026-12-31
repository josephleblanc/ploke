// `Self` in the arguments of the trait of an impl is the type of the impl, and in a trait the one that implements it.
trait Conv<X> { fn run() -> &'static str; }
struct S; impl Conv<Self> for S { fn run() -> &'static str { "Conv<S>" } } impl Conv<u8> for S { fn run() -> &'static str { "Conv<u8>" } }
fn main() { println!("{}", <S as Conv<S>>::run()) }
