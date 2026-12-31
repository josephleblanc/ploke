// edition: 2024
// Names of `if let` in a chain, and of `if let` in a guard, hold in the rest of the condition and in the body.
fn run() -> Option<fn() -> bool> { println!("root::run"); Some(a) }
fn a() -> bool { println!("a"); true }
fn main() {
    if let Some(run) = run() && run() { run(); } else { run(); }
    match 1 { _ if let Some(run) = run() && run() => { run(); } _ => {} }
    run();
}
