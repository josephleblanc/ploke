// A generic parameter that a macro writes is seen by the caller's words; a variable is not.
const N: usize = 1;
macro_rules! f { ($e:expr) => { fn param<const N: usize>() -> usize { $e } fn local() -> usize { let N2 = 7; let _ = N2; $e } } }
f!(N);
macro_rules! g { ($e:expr) => { fn var(n: usize) -> usize { let _ = n; $e } } }
fn n() -> usize { 3 }
g!(n());
fn main() { println!("{} {} {}", param::<2>(), local(), var(9)); }
