// The same with a named import: `use a::Lamp` brings the type alone, so the function of the glob is meant.
mod a { pub struct Lamp(#[allow(dead_code)] u8); pub fn new() -> Lamp { Lamp(1) } }
#[allow(non_snake_case)] mod b { pub fn Lamp(_: u8) { println!("b::Lamp, the fn") } }
use a::Lamp; use b::*;
fn main() { let _x: Lamp = a::new(); Lamp(1) }
