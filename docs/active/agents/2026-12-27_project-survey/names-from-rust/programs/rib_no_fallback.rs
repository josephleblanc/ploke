// A variable that an inner function cannot use still hides the item outside.
fn run() { println!("root::run") }
fn main() { let run = 1; let _ = run; fn inner() { run() } inner() }
