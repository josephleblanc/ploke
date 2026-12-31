// A struct with the name of a built-in type hides it, also when the function is not there.
#[allow(non_camel_case_types)] struct u8;
fn main() { println!("{}", u8::max_value()); }
