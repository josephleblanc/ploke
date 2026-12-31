// Labels and lifetimes are names of their own kind and never meet items.
fn main() { let r#loop = 1; 'run: loop { if r#loop == 1 { break 'run } } fn run<'run>(x: &'run str) { println!("{x}") } run("fn run") }
