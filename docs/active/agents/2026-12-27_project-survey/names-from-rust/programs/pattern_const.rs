// A bare word in a pattern: a const, unit struct or unit variant of that name is compared, else it is a new variable.
const LIMIT: i32 = 3;
use Color::Red;
#[derive(PartialEq, Eq)] enum Color { Red, Blue }
#[derive(PartialEq, Eq)] struct Unit;
use Unit as small;               // a lower case name for a unit struct
const TWO: i32 = 2; use TWO as two;
fn run() { println!("fn run") }
fn main() {
    println!("{}", match 5 { LIMIT => "const LIMIT", _ => "other" });
    println!("{}", match Color::Blue { Red => "variant Red", _ => "other" });
    println!("{}", match 5 { two => "two: matched", _ => "two is the const" });
    let small = Unit;            // no variable: the unit struct
    let _ = small;
    match 1 { run => println!("a variable `run` = {run}") }   // a fn does not stop a new variable
    run();
}
