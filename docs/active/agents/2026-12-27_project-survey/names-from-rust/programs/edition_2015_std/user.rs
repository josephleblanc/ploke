// Edition 2015: `use std::..` and `::std::..` start at the root; `std` is a name there.
mod a { use std::cmp::max; pub fn go() { println!("{} {}", max(1, 2), ::std::cmp::max(1, 3)) } }
fn main() { a::go(); println!("{}", std::cmp::max(1, 4)) }
