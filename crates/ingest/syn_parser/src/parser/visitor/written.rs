use std::fmt::Write as _;
use std::ops::Range;

use proc_macro2::{Spacing, Span, TokenTree};
use quote::ToTokens;

/// An item as `TokenStream` prints it, and where it is. To make and print its tokens costs as much as to parse
/// them, so its place, its hash and its body are all read from this.
pub(super) struct Written {
    /// The bytes of the item in the text that is visited, as its `span()`.
    pub(super) range: Range<usize>,
    pub(super) text: String,
    /// Where the last token or bracket at the top starts.
    last: usize,
}

impl Written {
    pub(super) fn of(item: &impl ToTokens) -> Self {
        let mut text = String::new();
        let mut last = 0;
        let mut ends: Option<(Span, Span)> = None;
        let mut is_joint = true;
        for token in item.to_token_stream() {
            // As in `Display` of `TokenStream`
            if !is_joint {
                text.push(' ');
            }
            is_joint = matches!(&token, TokenTree::Punct(p) if p.spacing() == Spacing::Joint);
            last = text.len();
            write!(text, "{token}").expect("a string takes any text");
            let first = ends.map_or(token.span(), |(first, _)| first);
            ends = Some((first, token.span()));
        }
        let span = ends.map(|(first, last)| first.join(last).unwrap_or(first));
        Self {
            range: span.map_or(0..0, |span| span.byte_range()),
            text,
            last,
        }
    }

    /// The body of a function: `block`, which is its end. `inner_attributes`: whether it has `#![..]`, which is
    /// printed there too, but `syn` does not count it as a part of the block.
    pub(super) fn body(&self, block: &impl ToTokens, inner_attributes: bool) -> String {
        match inner_attributes {
            true => block.to_token_stream().to_string(),
            false => self.text[self.last..].to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use syn::spanned::Spanned;

    #[test]
    fn an_item_is_printed_and_placed_as_its_tokens_are() {
        let text =
            "/// Doc\n#[inline] pub fn act<'a>(a: &'a [u8]) -> u8 { a[0]<<=1; if a!=b && c {} }
            fn short(){}
            fn inner() { #![allow(x)] 1 }
            struct Unit; struct Pair(u8, #[a] u16);
            impl<T: ?Sized> A for B<T> { fn b(&mut self) {} const C: u8 = -1; }
            macro_rules! m { ($a:expr) => { $a } }";
        let file = syn::parse_file(text).expect("valid text");
        for item in &file.items {
            let written = Written::of(item);
            assert_eq!(written.text, item.to_token_stream().to_string());
            assert_eq!(written.range, item.span().byte_range());
            if let syn::Item::Fn(item) = item {
                let body = item.block.to_token_stream().to_string();
                let is_inner = |a: &syn::Attribute| matches!(a.style, syn::AttrStyle::Inner(_));
                let has_inner = item.attrs.iter().any(is_inner);
                assert_eq!(written.body(&item.block, has_inner), body);
            }
        }
    }
}
