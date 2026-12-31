// A glob brings everything that the importing module may use, not only what is `pub`.
mod a { fn private() { println!("a::private") } pub(super) fn half() { println!("a::half") } pub mod b { use super::*; pub fn go() { private(); half() } } }
fn main() { a::b::go(); use a::*; half(); }
