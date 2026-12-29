//! `#[derive(ExpectedData)]` makes the row type for the node tables of the `syn_parser` tests, and the
//! comparison of a row with a parsed node.
//!
//! For `StructNode` it writes `ExpectedStructNode`, with one field for each field of the node, and
//! `impl Expect for StructNode`. What a row holds and how it is compared comes from the *type* of the field,
//! through the trait `syn_parser::parser::expect::Expect`. A type without a rule does not compile, so a new
//! field cannot be forgotten. The exceptions are marked on the field:
//!
//! | Mark | In the row | Use |
//! |---|---|---|
//! | none | the value | the normal case |
//! | `#[expected(checked_by = TypeSlots)]` | the outline | another test checks the value: a variant of `CheckedBy` |
//! | `#[expected(todo = outline)]` | the outline | not compared by value **yet** |
//! | `#[expected(todo = ignored)]` | nothing | not compared at all **yet** |
//!
//! The outline of a `Vec` is its length, as `{field}_count`. That of an `Option` is whether there is a value, as
//! `{field}_is_some`. Any other type has none; a single type ID is only checked to be synthetic.
//!
//! `grep -rn 'expected(todo' crates/ingest/syn_parser/src` lists what is left to do.

extern crate proc_macro;

use proc_macro::TokenStream;
use proc_macro_error::{abort, proc_macro_error};
use quote::{format_ident, quote};
use syn::{parse_macro_input, spanned::Spanned, Data, DeriveInput, Field, Fields, Ident, Type};

enum Mark {
    CheckedBy(Ident),
    Outline,
    Ignored,
}

fn mark(field: &Field) -> Option<Mark> {
    let mut marks = Vec::new();
    for attribute in &field.attrs {
        if !attribute.path().is_ident("expected") {
            continue;
        }
        let parsed = attribute.parse_nested_meta(|meta| {
            let value: Ident = meta.value()?.parse()?;
            marks.push(if meta.path.is_ident("checked_by") {
                Mark::CheckedBy(value)
            } else if meta.path.is_ident("todo") && value == "outline" {
                Mark::Outline
            } else if meta.path.is_ident("todo") && value == "ignored" {
                Mark::Ignored
            } else {
                let known = "`checked_by = ..`, `todo = outline` or `todo = ignored`";
                return Err(meta.error(format!("expected {known}")));
            });
            Ok(())
        });
        if let Err(error) = parsed {
            abort!(error.span(), "{}", error);
        }
    }
    if marks.len() > 1 {
        abort!(field.span(), "a field takes one `expected` mark");
    }
    marks.pop()
}

/// The part of a value that a row keeps if the value itself is not compared.
enum Outline {
    Count,
    IsSome,
}

fn outline(ty: &Type) -> Option<Outline> {
    let Type::Path(path) = ty else { return None };
    match path.path.segments.last()?.ident.to_string().as_str() {
        "Vec" => Some(Outline::Count),
        "Option" => Some(Outline::IsSome),
        _ => None,
    }
}

#[proc_macro_error]
#[proc_macro_derive(ExpectedData, attributes(expected))]
pub fn derive_expected_data(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    let fields = match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(fields) => &fields.named,
            _ => abort!(input.span(), "ExpectedData needs named fields"),
        },
        _ => abort!(input.span(), "ExpectedData only supports structs"),
    };

    let mut row_fields = Vec::new();
    let mut checks = Vec::new();
    for field in fields {
        let name = field.ident.as_ref().expect("the fields are named");
        let ty = &field.ty;
        let mark = mark(field);
        let Some(mark) = mark else {
            row_fields.push(quote! { pub #name: <#ty as crate::parser::expect::Expect>::Want });
            checks.push(quote! {
                <#ty as crate::parser::expect::Expect>::diff(
                    &want.#name, &got.#name, cx, &crate::parser::expect::field(at, stringify!(#name)), out,
                );
            });
            continue;
        };
        let has_outline = !matches!(mark, Mark::Ignored);
        if let Mark::CheckedBy(by) = mark {
            // Does not compile if there is no such variant.
            checks.push(quote! { let _ = crate::parser::expect::CheckedBy::#by; });
            if by == "TypeSlots" && outline(ty).is_none() {
                checks.push(quote! {
                    crate::parser::expect::synthetic(
                        &got.#name, &crate::parser::expect::field(at, stringify!(#name)), out,
                    );
                });
            }
        }
        let (row_field, value, row_type) = match outline(ty) {
            Some(Outline::Count) if has_outline => (
                format_ident!("{}_count", name),
                quote! { got.#name.len() },
                quote! { usize },
            ),
            Some(Outline::IsSome) if has_outline => (
                format_ident!("{}_is_some", name),
                quote! { got.#name.is_some() },
                quote! { bool },
            ),
            _ => continue,
        };
        row_fields.push(quote! { pub #row_field: #row_type });
        checks.push(quote! {
            crate::parser::expect::equal(
                &want.#row_field, &#value, &crate::parser::expect::field(at, stringify!(#name)), out,
            );
        });
    }

    let node = &input.ident;
    let row = format_ident!("Expected{}", node);
    let doc = format!("A row of a test table for [`{node}`], written by hand from the source.");
    quote! {
        #[doc = #doc]
        #[derive(Debug, Clone, PartialEq)]
        pub struct #row {
            #(#row_fields),*
        }

        impl crate::parser::expect::Expect for #node {
            type Want = #row;

            fn diff(
                want: &Self::Want,
                got: &Self,
                cx: &mut crate::parser::expect::Cx<'_>,
                at: &str,
                out: &mut Vec<crate::parser::expect::Mismatch>,
            ) {
                // The span and the hash of this node belong together, not to those of a node around it.
                let cx = &mut cx.for_node();
                #(#checks)*
            }
        }
    }
    .into()
}
