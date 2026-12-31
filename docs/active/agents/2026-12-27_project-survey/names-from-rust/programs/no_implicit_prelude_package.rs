// `no_implicit_prelude` takes away the names of packages too: only `::std` is left.
#![no_implicit_prelude]
fn main() { ::std::println!("::std is there"); let _ = std::cmp::max(1, 2); }
