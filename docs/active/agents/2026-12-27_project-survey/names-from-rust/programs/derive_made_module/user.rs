// A module that a derive macro makes sees the names of the module around it (an old exception, under a lint).
#![allow(proc_macro_derive_resolution_fallback)]
fn drop(_: u8) { println!("root::drop") }
#[derive(der::Make)] #[allow(dead_code)] struct S;
fn main() { made::go(); drop(1) }
