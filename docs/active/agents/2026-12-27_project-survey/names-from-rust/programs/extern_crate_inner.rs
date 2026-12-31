mod a { pub extern crate core as kern; }
fn main() { println!("{}", a::kern::cmp::max(1, 2)); println!("{}", ::kern::cmp::max(1, 3)) }
