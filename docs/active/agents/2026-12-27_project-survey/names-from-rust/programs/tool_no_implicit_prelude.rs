// Reference: `no_implicit_prelude` also takes the tool prelude away. rustc 1.101: it does not. Built-in types stay as well.
#![no_implicit_prelude]
#[rustfmt::skip] fn main() { let x: u8 = 3; ::std::println!("{}", x); }
