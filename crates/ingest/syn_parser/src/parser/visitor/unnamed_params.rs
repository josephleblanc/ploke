//! In edition 2015 a method of a trait can leave out the names of its parameters: `fn add(&mut self, u8);`. `syn` 1 does
//! not read that. So they get the name `_`, as tokens at the place of the type: everything else stays where it is.

use proc_macro2::{Delimiter, Group, Ident, Punct, Spacing, Span, TokenStream, TokenTree};

/// The tokens of a file with a name for each such parameter. `None` if it has none.
pub(super) fn name_them(tokens: TokenStream) -> Option<TokenStream> {
    let mut has_unnamed = false;
    let named = in_items(tokens, &mut has_unnamed);
    has_unnamed.then_some(named)
}

/// The same for what stands in the block of a trait.
pub(super) fn name_in_trait(tokens: TokenStream) -> Option<TokenStream> {
    let mut has_unnamed = false;
    let named = in_methods(tokens, &mut has_unnamed);
    has_unnamed.then_some(named)
}

fn in_items(tokens: TokenStream, has_unnamed: &mut bool) -> TokenStream {
    // From the word `trait` up to its block.
    let mut in_trait = false;
    let mut before = [None, None];
    let tokens = tokens.into_iter().map(|token| {
        let word = match &token {
            TokenTree::Ident(word) => Some(word.to_string()),
            TokenTree::Punct(mark) => Some(mark.as_char().to_string()),
            _ => None,
        };
        let token = match token {
            TokenTree::Group(group) if group.delimiter() == Delimiter::Brace => {
                // What is given to a macro is no Rust yet: `m! {..}` and `macro_rules! m {..}`.
                let is_of_macro = before.iter().flatten().any(|word| word == "!");
                match std::mem::take(&mut in_trait) {
                    _ if is_of_macro => TokenTree::Group(group),
                    true => with_content(&group, in_methods(group.stream(), has_unnamed)),
                    false => with_content(&group, in_items(group.stream(), has_unnamed)),
                }
            }
            token => token,
        };
        match word.as_deref() {
            Some("trait") => in_trait = true,
            Some(";") => in_trait = false,
            _ => {}
        }
        before = [before[1].take(), word];
        token
    });
    tokens.collect()
}

fn in_methods(tokens: TokenStream, has_unnamed: &mut bool) -> TokenStream {
    let mut tokens: Vec<_> = tokens.into_iter().collect();
    // Brackets in the bounds of `fn f<F: Fn(u8)>(F)` have no names, which is right there.
    let outside: Vec<_> = outside_angles(&tokens).collect();
    let mut place = 0;
    while place < tokens.len() {
        // Not `fn(u8)`, which is a type.
        let is_head = matches!(&tokens[place..], [TokenTree::Ident(word), TokenTree::Ident(_), ..] if word == "fn");
        let parameters = outside.iter().copied().filter(|index| *index > place);
        let parameters =
            parameters.filter(|index| is_group(&tokens[*index], Delimiter::Parenthesis));
        if let (true, Some(index)) = (is_head, { parameters }.next())
            && let TokenTree::Group(group) = &tokens[index]
        {
            tokens[index] = with_content(group, in_parameters(group.stream(), has_unnamed));
            place = index;
        } else if let TokenTree::Group(group) = &tokens[place]
            && group.delimiter() == Delimiter::Brace
        {
            tokens[place] = with_content(group, in_items(group.stream(), has_unnamed));
        }
        place += 1;
    }
    tokens.into_iter().collect()
}

fn is_group(token: &TokenTree, delimiter: Delimiter) -> bool {
    matches!(token, TokenTree::Group(group) if group.delimiter() == delimiter)
}

fn in_parameters(tokens: TokenStream, has_unnamed: &mut bool) -> TokenStream {
    let tokens: Vec<_> = tokens.into_iter().collect();
    let mut named = Vec::new();
    for parameter in split(&tokens) {
        let first = parameter.first().filter(|_| is_unnamed(parameter));
        if let Some(first) = first {
            *has_unnamed = true;
            named.extend(name_at(first.span()));
        }
        named.extend(parameter.iter().cloned());
    }
    named.into_iter().collect()
}

/// `_:`
fn name_at(place: Span) -> [TokenTree; 2] {
    let mut colon = Punct::new(':', Spacing::Alone);
    colon.set_span(place);
    [Ident::new("_", place).into(), colon.into()]
}

/// The parameters, each with the comma after it.
fn split(tokens: &[TokenTree]) -> Vec<&[TokenTree]> {
    let ends = outside_angles(tokens).filter(|index| is_mark(&tokens[*index], ','));
    let mut start = 0;
    let mut parts = Vec::new();
    for end in ends {
        parts.push(&tokens[start..=end]);
        start = end + 1;
    }
    parts.push(&tokens[start..]);
    parts
}

/// The places that are not in `<..>`.
fn outside_angles(tokens: &[TokenTree]) -> impl Iterator<Item = usize> + '_ {
    let mut depth = 0;
    (0..tokens.len()).filter(move |index| {
        let is_arrow = *index > 0 && is_mark(&tokens[index - 1], '-');
        match &tokens[*index] {
            token if is_mark(token, '<') => depth += 1,
            token if is_mark(token, '>') && !is_arrow => depth -= 1,
            _ => {}
        }
        depth == 0
    })
}

fn is_unnamed(parameter: &[TokenTree]) -> bool {
    let is_self = |token: &TokenTree| matches!(token, TokenTree::Ident(word) if word == "self");
    let is_path = |index: usize| {
        let is_colon = |index: usize| {
            let token = parameter.get(index);
            token.is_some_and(|token| is_mark(token, ':'))
        };
        is_colon(index + 1) || index > 0 && is_colon(index - 1)
    };
    let mut places = outside_angles(parameter);
    let has_name = places.any(|index| {
        let token = &parameter[index];
        let is_receiver = is_self(token) && !is_path(index);
        is_receiver || is_mark(token, ':') && !is_path(index)
    });
    // An attribute in front of a parameter is newer than parameters without a name.
    let is_empty = parameter.first().is_none_or(|token| is_mark(token, '#'));
    !has_name && !is_empty
}

fn is_mark(token: &TokenTree, mark: char) -> bool {
    matches!(token, TokenTree::Punct(punct) if punct.as_char() == mark)
}

fn with_content(group: &Group, content: TokenStream) -> TokenTree {
    let mut whole = Group::new(group.delimiter(), content);
    whole.set_span(group.span());
    TokenTree::Group(whole)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_parameters_of_trait_methods_get_a_name() {
        let cases = [
            ("trait A { fn f(u8); }", "trait A { fn f(_: u8); }"),
            (
                "pub trait A: B<C> where D: E { fn f(&mut self, Self, a: u8, &'a [u8]) -> u8 { 1 } fn g() -> fn(u8); }",
                "pub trait A: B<C> where D: E { fn f(&mut self, _: Self, a: u8, _: &'a [u8]) -> u8 { 1 } fn g() -> fn(u8); }",
            ),
            (
                "mod m { trait A { fn f<T: Fn() -> u8>(Map<u8, T>, <T as B>::C, ::d::E, self::F,); } }",
                "mod m { trait A { fn f<T: Fn() -> u8>(_: Map<u8, T>, _: <T as B>::C, _: ::d::E, _: self::F,); } }",
            ),
            (
                "trait A { fn f(fn(u8) -> B<u8>, Box<Fn(u8) -> u8>, _: u8, &(a, b): &(u8, u8)); }",
                "trait A { fn f(_: fn(u8) -> B<u8>, _: Box<Fn(u8) -> u8>, _: u8, &(a, b): &(u8, u8)); }",
            ),
        ];
        for (text, expected) in cases {
            let named = name_them(text.parse().expect("tokens")).expect("unnamed parameters");
            let expected: TokenStream = expected.parse().expect("tokens");
            assert_eq!(named.to_string(), expected.to_string());
            syn1::parse2::<syn1::File>(named).expect("it is Rust now");
        }
        for text in [
            "trait A { fn f(self, &'a mut self, mut self, self: Box<Self>, a: B<C>); const D: fn(u8); }",
            "fn f(u8) {} impl A { fn f(u8) {} } extern { fn f(u8); }",
            "m! { trait A { fn f(u8); } } macro_rules! n { () => { trait A { fn f(u8); } } }",
        ] {
            assert!(name_them(text.parse().expect("tokens")).is_none(), "{text}");
        }
    }
}
