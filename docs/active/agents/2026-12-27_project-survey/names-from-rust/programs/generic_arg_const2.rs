// The type wins even where only a const fits: an error, not the const.
#[allow(dead_code)] struct Both {} #[allow(non_upper_case_globals)] const Both: usize = 4;
fn len<const K: usize>() { println!("const {K}") }
fn main() { len::<Both>() }
