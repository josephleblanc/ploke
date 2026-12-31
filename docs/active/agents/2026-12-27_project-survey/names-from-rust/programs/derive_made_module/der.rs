extern crate proc_macro; use proc_macro::TokenStream;
#[proc_macro_derive(Make)] pub fn make(_: TokenStream) -> TokenStream { "pub mod made { pub fn go() { drop(1u8) } }".parse().unwrap() }
