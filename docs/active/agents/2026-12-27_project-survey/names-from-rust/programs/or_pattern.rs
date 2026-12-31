// One variable in all parts of an or-pattern; a const in one is compared.
const ZERO: u8 = 0;
fn main() { for x in [(0, 5), (7, 6)] { match x { (ZERO, n) | (n, 6) => println!("n = {n}"), _ => {} } } }
