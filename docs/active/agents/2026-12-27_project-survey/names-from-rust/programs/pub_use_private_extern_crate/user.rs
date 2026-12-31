// The `extern crate` is private, `pub use` of it is seen outside all the same (an old exception, under a lint).
fn main() { println!("{}", dep::inside::cmp::max(1, 2)) }
