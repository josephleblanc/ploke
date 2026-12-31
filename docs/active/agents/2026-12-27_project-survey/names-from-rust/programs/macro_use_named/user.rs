// `#[macro_use(name)]` brings only that name.
#[macro_use] extern crate one; #[macro_use(go)] extern crate two;
fn main() { go!(); other!() }
