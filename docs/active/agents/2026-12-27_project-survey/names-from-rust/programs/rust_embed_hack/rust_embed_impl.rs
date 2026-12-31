extern crate proc_macro; use proc_macro::TokenStream;
#[proc_macro_derive(RustEmbed)] pub fn make(_: TokenStream) -> TokenStream { "fn made() { println!(\"derive RustEmbed\") }".parse().unwrap() }
