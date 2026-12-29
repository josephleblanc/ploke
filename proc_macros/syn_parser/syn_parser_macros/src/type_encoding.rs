use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{Data, DeriveInput, Fields, Ident};

/// A pattern that binds every field, and the statements that write them.
///
/// The pattern has no `..`.
fn write_fields(fields: &Fields) -> (TokenStream, TokenStream) {
    let bindings: Vec<Ident> = (0..fields.len())
        .map(|index| format_ident!("field_{index}"))
        .collect();
    let labels: Vec<String> = fields
        .iter()
        .enumerate()
        .map(|(index, field)| match &field.ident {
            Some(name) => name.to_string(),
            None => index.to_string(),
        })
        .collect();
    let pattern = match fields {
        Fields::Named(fields) => {
            let names = fields.named.iter().map(|field| &field.ident);
            quote!({ #(#names: #bindings),* })
        }
        Fields::Unnamed(_) => quote!(( #(#bindings),* )),
        Fields::Unit => quote!(),
    };
    let writes = quote! {
        #(
            encoder.label(#labels);
            crate::parser::type_nodes::TypeEncoding::encode(#bindings, encoder);
        )*
    };
    (pattern, writes)
}

pub fn expand(input: DeriveInput) -> syn::Result<TokenStream> {
    let name = &input.ident;
    let body = match &input.data {
        Data::Struct(data) => {
            let (pattern, writes) = write_fields(&data.fields);
            quote!(let Self #pattern = self; #writes)
        }
        Data::Enum(data) => {
            let arms = data.variants.iter().map(|variant| {
                let (pattern, writes) = write_fields(&variant.fields);
                let (variant, label) = (&variant.ident, variant.ident.to_string());
                quote!(Self::#variant #pattern => { encoder.label(#label); #writes })
            });
            quote!(match self { #(#arms)* })
        }
        Data::Union(_) => {
            let reason = "`TypeEncoding` cannot tell which field of a union is set";
            return Err(syn::Error::new_spanned(name, reason));
        }
    };
    Ok(quote! {
        impl crate::parser::type_nodes::TypeEncoding for #name {
            fn encode(&self, encoder: &mut crate::parser::type_nodes::Encoder) {
                #body
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use syn::parse_quote;

    /// The labels in the order in which the derived code writes them.
    fn labels(input: DeriveInput) -> Vec<String> {
        let code = expand(input).unwrap().to_string();
        let parts = code.split("encoder . label (\"").skip(1);
        parts
            .map(|part| part.split('"').next().unwrap().to_string())
            .collect()
    }

    #[test]
    fn every_field_is_written_in_order() {
        let input = parse_quote!(
            struct Pair {
                first: bool,
                second: Vec<String>,
            }
        );
        assert_eq!(labels(input), ["first", "second"]);
        let input = parse_quote!(
            enum Choice {
                Unit,
                Tuple(bool, bool),
                Named { only: bool },
            }
        );
        let expected = ["Unit", "Tuple", "0", "1", "Named", "only"];
        assert_eq!(labels(input), expected);
    }

    #[test]
    fn a_union_is_refused() {
        let error = expand(parse_quote!(union U { a: u8, b: i8 })).unwrap_err();
        assert!(error.to_string().contains("union"));
    }
}
