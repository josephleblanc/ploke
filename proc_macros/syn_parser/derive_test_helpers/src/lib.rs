//! `derive(ExpectedData)`: rows for tables of what tests expect of a node.
//!
//! For `ConstNode` it makes `ExpectedConstNode`, with a field for each field of the node. How a field is
//! compared follows from its type, through `syn_parser::parser::nodes::expected::HasExpected`; that module
//! documents the exceptions that a field can carry. All of it is compiled only with the feature `test_tables` of
//! `syn_parser`.

extern crate proc_macro;

use proc_macro::TokenStream;
use quote::{format_ident, quote};
use syn::parse::{Parse, ParseStream};
use syn::spanned::Spanned;
use syn::{
    parse_macro_input, Data, DeriveInput, Error, Field, Fields, Ident, LitStr, Path, Token, Type,
};

/// `#[expected(..)]` on a field.
enum Exception {
    /// `skip = "reason"`
    Skip,
    /// `text`, on the span
    Text,
    /// `hash`, on the hash of that text
    Hash,
    /// `name: Type = function`
    Derived {
        name: Ident,
        kind: Type,
        function: Path,
    },
}

impl Parse for Exception {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let name: Ident = input.parse()?;
        if name == "skip" {
            input.parse::<Token![=]>()?;
            let reason: LitStr = input.parse()?;
            if reason.value().trim().is_empty() {
                return Err(Error::new(reason.span(), "say why the field is skipped"));
            }
            return Ok(Self::Skip);
        }
        if input.is_empty() && name == "text" {
            return Ok(Self::Text);
        }
        if input.is_empty() && name == "hash" {
            return Ok(Self::Hash);
        }
        input.parse::<Token![:]>()?;
        let kind = input.parse()?;
        input.parse::<Token![=]>()?;
        let function = input.parse()?;
        Ok(Self::Derived {
            name,
            kind,
            function,
        })
    }
}

fn exception(field: &Field) -> syn::Result<Option<Exception>> {
    let mut found = field
        .attrs
        .iter()
        .filter(|attribute| attribute.path().is_ident("expected"));
    let exception = found.next().map(|attribute| attribute.parse_args());
    match found.next() {
        Some(second) => Err(Error::new(second.span(), "one `expected` for each field")),
        None => exception.transpose(),
    }
}

#[proc_macro_derive(ExpectedData, attributes(expected))]
pub fn derive_expected_data(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand(&input)
        .unwrap_or_else(|error| error.to_compile_error())
        .into()
}

fn expand(input: &DeriveInput) -> syn::Result<proc_macro2::TokenStream> {
    let node = &input.ident;
    let row = format_ident!("Expected{node}");
    let fields = match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(fields) => &fields.named,
            other => return Err(Error::new(other.span(), "only for named fields")),
        },
        _ => return Err(Error::new(input.span(), "only for structs")),
    };

    let rules = quote! { crate::parser::nodes::expected };
    let (mut columns, mut checks) = (Vec::new(), Vec::new());
    let (mut span, mut hash) = (None, quote! { None });
    for field in fields {
        let name = field.ident.as_ref().expect("a named field");
        let (column, kind, value) = match exception(field)? {
            Some(Exception::Skip) => continue,
            Some(Exception::Text) => {
                columns.push(quote! { pub text: #rules::ItemText });
                span = Some(name);
                continue;
            }
            Some(Exception::Hash) => {
                hash = quote! { Some(&self.#name) };
                continue;
            }
            Some(Exception::Derived {
                name: column,
                kind,
                function,
            }) => (column, kind, quote! { #function(&self.#name) }),
            None => (name.clone(), field.ty.clone(), quote! { self.#name }),
        };
        let place = column.to_string();
        columns.push(quote! { pub #column: <#kind as #rules::HasExpected>::Expected });
        checks.push(quote! {
            #rules::HasExpected::compare(
                &#value,
                &expected.#column,
                &#rules::field_at(at, #place),
                found,
            );
        });
    }

    let in_file = span.map(|span| {
        quote! {
            #[cfg(feature = "test_tables")]
            impl #rules::InFile for #node {
                fn span(&self) -> crate::parser::nodes::ItemSpan {
                    self.#span
                }

                fn hash(&self) -> Option<&Option<ploke_core::TrackingHash>> {
                    #hash
                }

                fn text(row: &#row) -> #rules::ItemText {
                    row.text
                }
            }
        }
    });

    Ok(quote! {
        #[cfg(feature = "test_tables")]
        #[derive(Debug, Clone, PartialEq)]
        pub struct #row {
            #(#columns),*
        }

        #in_file

        #[cfg(feature = "test_tables")]
        impl #rules::HasExpected for #node {
            type Expected = #row;

            fn compare(&self, expected: &#row, at: &str, found: &mut Vec<#rules::Mismatch>) {
                #(#checks)*
            }
        }

        #[cfg(feature = "test_tables")]
        impl #row {
            /// What differs between this row and `node`.
            pub fn mismatches(&self, node: &#node) -> Vec<#rules::Mismatch> {
                let mut found = Vec::new();
                #rules::HasExpected::compare(node, self, "", &mut found);
                found
            }
        }
    })
}
