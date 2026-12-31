// edition: 2021
// After tests/ui/hygiene/hir-res-hygiene.rs: `for` and `?` do not look up names in scope.
#![allow(dead_code, unused_imports)]
mod own { pub trait IntoIterator { fn into_iter(self) -> std::vec::IntoIter<i32>; }
  impl IntoIterator for Vec<i32> { fn into_iter(self) -> std::vec::IntoIter<i32> { println!("own"); std::iter::IntoIterator::into_iter(vec![]) } } }
use own::IntoIterator;
enum Option<T> { Some(T), None }
use Option::*;
fn q() -> std::result::Result<i32, i32> { let v: std::result::Result<i32, i32> = std::result::Result::Ok(5); std::result::Result::Ok(v?) }
fn main() { for i in std::vec![7] { println!("loop {i}"); } println!("{:?}", q()); }
