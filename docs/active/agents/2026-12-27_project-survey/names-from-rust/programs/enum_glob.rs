// Variants by a glob, by `Self`, and by an alias of the enum.
#[derive(Debug)] enum E { A(u8), B } type Alias = E;
impl E { fn b() -> Self { Self::B } }
fn main() { use E::*; println!("{:?} {:?} {:?} {:?}", A(1), B, E::b(), Alias::A(2)) }
