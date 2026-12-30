//! Takes the items out of a parsed file that bring no name of a module or macro. Of a dependency, nothing else is
//! asked for, and to visit an item costs more than to parse it.
//!
//! A `macro_rules!` in the body of a function is kept with the function, since `#[macro_export]` puts it into the
//! root of the crate. One that a call in such a body makes is not found.

/// The words of an item that defines a macro. In a comment they keep an item for nothing.
const DEFINING: [&str; 2] = ["macro_rules", "proc_macro"];

fn defines(text: &str) -> bool {
    DEFINING.iter().any(|word| text.contains(word))
}

macro_rules! names_only {
    ($name:ident, $syn:ident) => {
        pub(crate) fn $name(file: &mut $syn::File, text: &str) {
            use $syn::Item;
            use $syn::spanned::Spanned as _;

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
                    item => is_defining && text.get(item.span().byte_range()).is_none_or(defines),
                });
            }
            keep(&mut file.items, text, defines(text));
        }
    };
}

names_only!(keep_names, syn);
names_only!(keep_names_syn1, syn1);

#[cfg(test)]
mod tests {
    use quote::ToTokens as _;

    use super::*;

    const TEXT: &str = "use a::b; extern crate c; call! {} fn plain() { call! {} } struct S;
        mod inner { macro_rules! m { () => {} } const A: u8 = 1; }
        fn outer() { #[macro_export] macro_rules! deep { () => {} } }
        #[proc_macro] pub fn made(t: TokenStream) -> TokenStream { t }";

    #[test]
    fn only_items_with_names_of_modules_and_macros_stay() {
        let expected = "use a::b; extern crate c; call! {}
            mod inner { macro_rules! m { () => {} } }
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
