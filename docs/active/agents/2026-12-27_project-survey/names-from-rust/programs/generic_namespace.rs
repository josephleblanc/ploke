// A type parameter is only a type, a const parameter only a value.
#[allow(non_snake_case)] fn T() { println!("fn T") }
#[allow(non_camel_case_types)] struct N; impl N { fn run() { println!("struct N") } }
fn ty<T>(_: T) { T() }
fn co<const N: usize>() { N::run(); println!("{}", N) }
fn main() { ty(1); co::<7>() }
