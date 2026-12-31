// Up to where a variable reaches.
fn run() -> Option<fn()> { println!("root::run"); Some(a) }
fn a() { println!("a") }
fn b() -> Option<fn()> { println!("b"); None }
fn main() {
    let Some(run) = run() else { run(); return };   // the right side and `else` see the outer one
    run();
    { let run = b; if let Some(run) = run() { run() } else { run(); } }  // `else` does not see the new one
    let run = b;
    let f = |run: fn()| run(); f(a); run();
    for run in [a as fn()] { run() } run();
    match Some(a as fn()) { Some(run) if { run(); true } => run(), _ => {} }
    while let Some(run) = Some(a as fn()) { run(); break }
    run();
}
