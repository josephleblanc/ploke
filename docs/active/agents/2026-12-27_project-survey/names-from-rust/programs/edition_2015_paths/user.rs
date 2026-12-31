// edition 2015: `use` paths and `::` start at the crate root; a package is a name of the root only through `extern crate`
extern crate dep;
mod a { use b::run; use dep; pub fn go() { run(); ::b::run(); ::dep::run(); dep::run(); } }
mod b { pub fn run() { println!("b::run") } }
fn main() { a::go() }
