// `use dep::run` brings only a type. The function comes from the glob.
mod b { pub fn run() { println!("b::run") } }
use dep::run; use b::*;
fn main() { run(); let _ = run {}; }
