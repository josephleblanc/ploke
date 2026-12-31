// A `macro_rules!` with the name of an attribute: `name!` and `#[name]` do not meet.
macro_rules! inline { () => { println!("inline!") } }
#[inline] fn a() { println!("a") }
fn main() { a(); inline!() }
