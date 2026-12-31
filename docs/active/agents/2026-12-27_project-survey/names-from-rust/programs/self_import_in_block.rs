// edition: 2021
// `use x::{self}` inside of a function brings only the module, as outside of one.
mod v { pub fn thing() { println!("v::thing"); } }
mod m { pub mod thing { pub fn inner() { println!("m::thing::inner"); } } pub fn thing() { println!("m::thing"); } }
fn main() {
    use v::*;
    use m::thing::{self};
    thing();
    thing::inner();
}
