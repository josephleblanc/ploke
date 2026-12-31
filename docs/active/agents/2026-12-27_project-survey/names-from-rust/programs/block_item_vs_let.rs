// In one block: a `let` that stands before hides the item of the block, after it the item is meant.
fn run() { println!("root::run") }
fn other() { println!("other") }
fn main() {
    run();                       // the item of this block, also before its line
    let run = other;
    run();                       // the variable
    { fn run() { println!("inner block") } run(); }   // an inner item hides the outer variable
    fn run() { println!("block::run") }
}
