// A name in the text of `format!` is looked up like any other value.
const A: i32 = 1; static B: i32 = 2;
fn main() { println!("{A} {B}"); let A2 = 5; { const A: i32 = 9; println!("{A} {A2}") } struct P { x: i32 } let x = 4; let p = P { x }; println!("{}", p.x) }
