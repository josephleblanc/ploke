// edition: 2021
// A glob in a function does not bring the traits that are private in the module, nor those it only imports for itself.
mod h { pub trait Imported { fn two(&self) { println!("h::Imported"); } } impl Imported for u8 {} }
mod m {
    #[allow(unused_imports)] use crate::h::Imported;
    #[allow(dead_code)] trait Own { fn one(&self) { println!("m::Own"); } }
    impl Own for u8 {}
}
trait Soft { fn one(self: &&Self) { println!("Soft::one"); } fn two(self: &&Self) { println!("Soft::two"); } }
impl Soft for u8 {}
fn main() { #[allow(unused_imports)] use m::*; (&1u8).one(); (&1u8).two(); }
