// A single word as generic argument is a type first, and a const only if there is no type.
const N: usize = 3;
#[allow(dead_code)] struct Both {} #[allow(non_upper_case_globals)] const Both: usize = 4;
fn len<const K: usize>() { println!("const {K}") }
fn ty<T>() { println!("type {}", std::any::type_name::<T>()) }
fn main() { len::<N>(); ty::<Both>(); len::<{ Both }>() }
