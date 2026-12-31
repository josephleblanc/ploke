// A struct with braces has no name among the values.
#[allow(dead_code)] struct Run {} 
#[allow(non_snake_case)] fn Run() { println!("fn Run") }
mod m { pub struct Go(#[allow(dead_code)] u8); }
#[allow(non_snake_case)] fn Go() { println!("root Go") }
fn main() { Run(); let _ = Run {}; use m::*; Go(); let _: Option<Go> = None; }
