// The prelude is below everything in modules, also below globs.
mod m { pub fn drop(_: u8) { println!("m::drop") } #[allow(dead_code)] pub enum Option { None } }
use m::*;
fn main() { drop(1); let _ = Option::None; let _ = Some(1); }
