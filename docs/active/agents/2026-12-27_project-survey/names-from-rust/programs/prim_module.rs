// A module with the name of a built-in type: the type is still meant where a type or a function of the type is asked.
use std::u8;
use std::str;
mod i32 { pub fn abs() { println!("mod i32::abs") } }
fn give() -> u8 { u8::max_value() }
fn main() {
    println!("{} {}", give(), str::len("four"));
    i32::abs();                         // in the module: the module's
    println!("{}", i32::pow(2, 5));     // not in the module: the type's
    println!("{:?}", str::from_utf8(b"x"));
}
