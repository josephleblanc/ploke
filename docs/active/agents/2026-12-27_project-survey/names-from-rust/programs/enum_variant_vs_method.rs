// A variant before a function of the enum; a variant with braces is not a value, so the function is meant.
#[allow(dead_code, non_camel_case_types)] enum E { run {}, go() }
impl E { fn run() { println!("fn E::run") } #[allow(dead_code)] fn go() { println!("fn E::go") } }
fn main() { E::run(); let _: E = E::go(); println!("E::go is the variant") }
