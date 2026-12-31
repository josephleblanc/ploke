// Hygiene: a local that a macro writes is only for the macro's code, an item that it writes is for all.
fn run() { println!("root::run") }
fn a() { println!("a") }
macro_rules! make { () => { let run = a; run(); } }
macro_rules! item { () => { fn shown() { println!("shown") } } }
macro_rules! call { ($f:ident) => { let run = a; run(); $f() } }
fn main() { make!(); run(); item!(); shown(); call!(run); }
