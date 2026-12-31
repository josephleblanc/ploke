// Two packages give the same macro name by `#[macro_use]`: the later line wins, also for calls before it.
mod early { pub fn f() { go!() } }
#[macro_use] extern crate one; #[macro_use] extern crate two;
fn main() { early::f(); go!() }
