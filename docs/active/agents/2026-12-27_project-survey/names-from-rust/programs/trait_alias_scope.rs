// Inner function: generic parameters of the outer one do not hold, a const item in between neither.
struct T; impl T { fn run() { println!("struct T") } }
fn outer<T>() { fn inner() { T::run() } inner() }
fn main() { outer::<u8>() }
