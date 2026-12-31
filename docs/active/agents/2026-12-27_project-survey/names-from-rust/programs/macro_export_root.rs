// `#[macro_export]` puts the macro into the root of the crate, whatever module it stands in.
mod deep { pub mod er { #[macro_export] macro_rules! go { () => { println!("go from the root") } } } }
mod user { pub fn f() { crate::go!() } }
fn main() { user::f() }
