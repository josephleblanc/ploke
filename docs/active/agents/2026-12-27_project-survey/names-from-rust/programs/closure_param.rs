// Parameters of functions and closures: only in the body. A type is looked up apart from them.
fn run() -> u8 { println!("root::run"); 1 }
fn a(run: u8, x: [u8; { const fn run() -> usize { 2 } run() }]) -> usize { let _ = run; x.len() }
fn main() { println!("{}", a(run(), [0, 0])); let f = |run: u8| run; println!("{}", f(run())); }
