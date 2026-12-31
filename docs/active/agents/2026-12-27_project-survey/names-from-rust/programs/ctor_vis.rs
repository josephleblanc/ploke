// A tuple struct with a private field has a constructor that only its module sees. The function of the glob is meant.
mod a { pub struct Lamp(#[allow(dead_code)] u8); pub fn new() -> Lamp { Lamp(1) } }
#[allow(non_snake_case)] mod b { pub fn Lamp(_: u8) { println!("b::Lamp, the fn") } }
use a::*; use b::*;
fn main() { let _x: a::Lamp = new(); Lamp(1) }
