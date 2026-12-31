// A bare word in a pattern that two globs bring as two different consts.
mod a { pub const X: u8 = 1; } mod b { pub const X: u8 = 2; }
use a::*; use b::*;
fn main() { match 5u8 { X => println!("taken"), } }
