// After tests/ui/modules/mod_dir_path_multi.rs: one file as two modules, with different meanings of `super`.
mod a { pub fn run() { println!("a::run"); } #[path = "../shared.rs"] pub mod part; }
mod b { pub fn run() { println!("b::run"); } #[path = "../shared.rs"] pub mod part; }
fn main() { a::part::go(); b::part::go(); }
