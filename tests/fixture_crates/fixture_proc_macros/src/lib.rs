//! The three kinds of procedural macros.

use proc_macro::TokenStream;

/// Called as `same!(..)`.
#[proc_macro]
pub fn same(input: TokenStream) -> TokenStream {
    input
}

#[proc_macro_derive(Nothing, attributes(helper))]
pub fn derive_nothing(_item: TokenStream) -> TokenStream {
    TokenStream::new()
}

#[proc_macro_attribute]
pub fn unchanged(_arguments: TokenStream, item: TokenStream) -> TokenStream {
    item
}
