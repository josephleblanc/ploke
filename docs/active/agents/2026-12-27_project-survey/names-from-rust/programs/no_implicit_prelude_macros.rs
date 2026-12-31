// `no_implicit_prelude`: the macros built into the compiler stay, `println!` does not.
#![no_implicit_prelude]
fn main() { assert!(line!() > 0); ::std::println!("{}", stringify!(a b)) }
