// edition: 2021
// A const of the same name in the module does not take the trait of a glob out of scope: another namespace.
mod m { pub trait Go { fn go(&self) { println!("m::Go"); } } impl Go for u8 {} }
use m::*;
#[allow(dead_code, non_upper_case_globals)] const Go: u8 = 1;
trait Soft { fn go(self: &&Self) { println!("Soft"); } }
impl Soft for u8 {}
fn main() { (&1u8).go(); }
