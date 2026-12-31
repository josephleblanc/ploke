// The same, where it decides which function runs: `run` in the pattern is the const, so `run()` after it is a call of the const.
fn a() { println!("a, through the const") }
fn b() { println!("b, through the variable") }
#[derive(PartialEq, Eq, Clone, Copy)] struct F;
impl std::ops::Deref for F { type Target = fn(); fn deref(&self) -> &fn() { &(a as fn()) } }
trait Go { fn go(&self); }
impl Go for F { fn go(&self) { a() } }
impl Go for fn() { fn go(&self) { b() } }
use F as item;
fn main() { let item = F; item.go(); }
