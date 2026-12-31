// `self`, `super`, `crate`, chains, and from inside of a block with its own items.
fn run() { println!("root::run") }
mod a {
    pub fn run() { println!("a::run") }
    pub mod b {
        pub fn run() { println!("a::b::run") }
        pub fn go() {
            #[allow(dead_code)] fn run() { println!("block run") }
            self::run(); super::run(); super::super::run(); self::super::run(); crate::run(); crate::a::b::run(); run();
        }
    }
}
fn main() { a::b::go() }
