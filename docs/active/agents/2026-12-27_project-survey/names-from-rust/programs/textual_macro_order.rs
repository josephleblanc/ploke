// Textual macros: the last one before the call, and before those of a `use`.
macro_rules! go { () => { println!("first") } }
fn one() { go!() }
macro_rules! go { () => { println!("second") } }
mod m { macro_rules! inner { () => { println!("inner") } } pub(crate) use inner as go2; }
use m::go2;
fn main() { one(); go!(); { macro_rules! go { () => { println!("block") } } go!(); } go!(); go2!(); macro_rules! println { ($($t:tt)*) => { std::println!("own println") } } println!("x") }
