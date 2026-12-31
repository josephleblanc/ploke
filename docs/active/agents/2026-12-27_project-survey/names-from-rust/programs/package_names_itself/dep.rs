pub fn run() { println!("dep::run") } pub mod sub { pub use crate::run as _run; pub use crate as root; }
