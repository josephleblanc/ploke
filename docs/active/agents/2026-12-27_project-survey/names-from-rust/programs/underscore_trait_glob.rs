// `use T as _` gives no name, but the trait's methods; a glob carries it on.
mod t { pub trait Say { fn say(&self) { println!("Say::say") } } impl Say for u8 {} }
mod pre { pub use crate::t::Say as _; }
mod user { use crate::pre::*; pub fn go() { 1u8.say() } }
fn main() { user::go(); { use t::Say as _; 2u8.say() } }
