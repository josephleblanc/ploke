//! Takes the items out of a parsed file that bring no name of a module or macro, and no type. Of a dependency, nothing else is
//! asked for, and to visit an item costs more than to parse it. Of a type only the name counts: a private one stops the globs
//! that would bring a module. So each becomes a struct without fields, which is not visited.
//!
//! A `macro_rules!` in the body of a function is kept with the function, since `#[macro_export]` puts it into the
//! root of the crate. One that a call in such a body makes is not found.

/// The words of an item that defines a macro. In a comment they keep an item for nothing.
const DEFINING: [&str; 2] = ["macro_rules", "proc_macro"];

fn defines(text: &str) -> bool {
    DEFINING.iter().any(|word| text.contains(word))
}

macro_rules! names_only {
    ($name:ident, $syn:ident, $type_item:path) => {
        pub(crate) fn $name(file: &mut $syn::File, text: &str) {
            use $syn::Item;
            use $syn::spanned::Spanned as _;

            fn shell(
                name: &$syn::Ident,
                visibility: &$syn::Visibility,
                attributes: &[$syn::Attribute],
            ) -> Item {
                Item::Struct($syn::ItemStruct {
                    attrs: attributes.to_vec(),
                    vis: visibility.clone(),
                    struct_token: Default::default(),
                    ident: name.clone(),
                    generics: Default::default(),
                    fields: $syn::Fields::Unit,
                    semi_token: Some(Default::default()),
                })
            }

            fn keep(items: &mut Vec<Item>, text: &str, is_defining: bool) {
                items.retain_mut(|item| match item {
                    Item::Mod(module) => {
                        if let Some((_, items)) = &mut module.content {
                            keep(items, text, is_defining);
                        }
                        true
                    }
                    // `macro name { .. }` of the standard library is only tokens for `syn`.
                    Item::Macro(_) | Item::Use(_) | Item::ExternCrate(_) | Item::Verbatim(_) => {
                        true
                    }
                    item => {
                        if is_defining && text.get(item.span().byte_range()).is_none_or(defines) {
                            return true;
                        }
                        let of_type = $type_item(item);
                        let of_type = of_type.map(|(name, vis, attrs)| shell(name, vis, attrs));
                        let is_type = of_type.is_some();
                        if let Some(of_type) = of_type {
                            *item = of_type;
                        }
                        is_type
                    }
                });
            }
            keep(&mut file.items, text, defines(text));
        }
    };
}

names_only!(keep_names, syn, crate::parser::visitor::type_item);
names_only!(
    keep_names_syn1,
    syn1,
    crate::parser::visitor::type_item_syn1
);

#[cfg(test)]
mod tests {
    use quote::ToTokens as _;

    use super::*;

    const TEXT: &str = "use a::b; extern crate c; call! {} fn plain() { call! {} } struct S { a: u8 }
        mod inner { macro_rules! m { () => {} } const A: u8 = 1; #[cfg(x)] pub trait T { fn t(&self); } }
        fn outer() { #[macro_export] macro_rules! deep { () => {} } }
        #[proc_macro] pub fn made(t: TokenStream) -> TokenStream { t }";

    #[test]
    fn only_names_of_modules_macros_and_types_stay() {
        let expected = "use a::b; extern crate c; call! {} struct S;
            mod inner { macro_rules! m { () => {} } #[cfg(x)] pub struct T; }
            fn outer() { #[macro_export] macro_rules! deep { () => {} } }
            #[proc_macro] pub fn made(t: TokenStream) -> TokenStream { t }";
        let mut file = syn::parse_file(TEXT).expect("parses");
        keep_names(&mut file, TEXT);
        let expected = syn::parse_file(expected).expect("parses");
        let expected = expected.to_token_stream().to_string();
        assert_eq!(file.to_token_stream().to_string(), expected);
        let mut old = syn1::parse_file(TEXT).expect("parses");
        keep_names_syn1(&mut old, TEXT);
        assert_eq!(old.to_token_stream().to_string(), expected);
    }
}
