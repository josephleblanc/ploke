// `crate` that a macro writes is the crate of the user of the macro, `$crate` that of its definition (one crate here).
mod m { #[macro_export] macro_rules! both { () => { crate::run(); $crate::run(); self::run(); } } fn run() { println!("m::run") } pub fn go2() { both!(); } }
fn run() { println!("root::run") }
mod n { fn run() { println!("n::run") } pub fn go() { crate::m::go2(); } }
fn main() { n::go(); }
