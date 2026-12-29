//! Items and types that no other fixture has, so that every variant in
//! `syn_parser/tests/uuid_phase2_partial_graphs/variants.rs` occurs. The files besides `blocks.rs` and `types.rs` have
//! the rare forms of values for the tables of `ploke-test-tables`. A package with procedural macros exports only those.

use proc_macro::TokenStream;

mod blocks;
mod bounds;
mod functions;
mod imports;
mod macro_calls;
mod modules;
#[path = "placed/elsewhere.rs"]
mod mounted;
mod nested_blocks;
mod parts;
mod qualifiers;
mod traits;
mod type_arguments;
mod types;
mod values;

#[proc_macro]
pub fn call_like(input: TokenStream) -> TokenStream {
    input
}

#[proc_macro_attribute]
pub fn attribute(_arguments: TokenStream, item: TokenStream) -> TokenStream {
    item
}

#[proc_macro_derive(Derived)]
pub fn derive(_item: TokenStream) -> TokenStream {
    TokenStream::new()
}
