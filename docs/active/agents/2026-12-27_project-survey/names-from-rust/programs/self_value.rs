// `Self` as type, as constructor and as start of a path.
struct S(&'static str);
impl S {
    fn new() -> Self { Self("S(..)") }
    fn run() { println!("S::run") }
    fn go() { Self::run(); println!("{}", Self::new().0); struct S; impl S { fn run() { println!("inner S::run") } } Self::run(); S::run(); }
}
trait T { fn run() { println!("T::run") } fn go() { Self::run() } }
struct U; impl T for U { fn run() { println!("U::run") } }
fn main() { S::go(); U::go(); }
