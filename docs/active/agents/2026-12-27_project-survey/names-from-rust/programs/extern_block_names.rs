// A function in an `extern` block is a name of the module, private like others.
mod m { extern "C" { pub fn abs(x: i32) -> i32; } }
mod other { pub fn abs(x: i32) -> i32 { println!("other::abs"); x } }
use other::*;
fn main() { println!("{}", unsafe { m::abs(-3) }); { use m::abs; println!("{}", unsafe { abs(-4) }) } abs(1); }
