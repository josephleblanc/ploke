// `local_inner_macros`: `inner!` that the macro writes is the one of its package, `inner!` that the caller gives is the caller's.
macro_rules! inner { () => { println!("user inner!") } }
fn main() { dep::outer!(inner!();); }
