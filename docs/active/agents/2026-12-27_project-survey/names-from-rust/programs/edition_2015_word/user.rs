// edition 2021: `::run` written by a macro of edition 2015 starts at the root of the crate that calls it
fn run() { println!("user root::run") }
fn main() { old::go!(); old::dep!(); mod_::f() }
mod mod_ { pub fn f() { old::go!() } }
