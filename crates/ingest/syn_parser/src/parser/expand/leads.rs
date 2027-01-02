//! Whether a macro leads to a file that nobody names beside its call.
//!
//! rustc looks for the file of an `include!` and of a `mod name;` from the place where the outermost macro is called
//! (`Session::resolve_path`, and `mod_file_path` with the folder of the module around the call). So a macro of one package can mean
//! a file of another one, and a macro that is written in one module a file beside another module.

use proc_macro2::{Delimiter, Group, TokenStream, TokenTree};

/// What some macros can do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Leads {
    pub(super) to: To,
    /// Whether what they are given can end up in another module: a `mod name;` in it means another file there.
    pub(super) moves: bool,
}

/// Where the files are that a macro can lead to. The later one counts if there are several.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum To {
    #[default]
    Nowhere,
    /// To what the build script of the caller wrote.
    Written,
    /// Into the package with the call.
    InPackage,
    Anywhere,
}

/// Which macros count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Of {
    /// All that a package writes, for itself.
    Itself,
    /// Those that others can call: with `#[macro_export]`, or `macro`.
    Others,
    /// Those too, and what a package writes that a procedural macro uses: in a macro such as `quote!`, and in its texts. A
    /// `mod` or an `include!` that it makes without writing it is not seen.
    Code,
}

/// What stands around some tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Around {
    /// The macro that counts, or what becomes code of others.
    Macro,
    /// A file or a module: a macro called here makes items of the package itself.
    Items,
    Code,
}

impl From<To> for Leads {
    fn from(to: To) -> Self {
        Self { to, moves: false }
    }
}

impl Leads {
    /// What both can do.
    pub(super) fn with(self, other: Self) -> Self {
        Self {
            to: self.to.max(other.to),
            moves: self.moves || other.moves,
        }
    }

    /// Of a file. What is no Rust has no macro.
    pub(super) fn of(text: &str, of: Of) -> Self {
        let words = ["include", "mod", "path"];
        let can_have = of == Of::Code || text.contains("macro") || text.contains("include");
        if !can_have || !words.iter().any(|word| text.contains(word)) {
            return Self::from(To::Nowhere);
        }
        let tokens = text.parse();
        tokens.map_or(Self::from(To::Nowhere), |tokens| {
            Self::in_tokens(tokens, of, Around::Items)
        })
    }

    fn in_tokens(tokens: TokenStream, of: Of, around: Around) -> Self {
        let tokens: Vec<_> = tokens.into_iter().collect();
        let tokens = Tokens(&tokens);
        let is_made = around == Around::Macro;
        let mut found = Self::default();
        // Whether an attribute before this lets others call the macro, or nobody knows.
        let mut is_exported = false;
        for (at, token) in tokens.0.iter().enumerate() {
            let here = match token {
                TokenTree::Group(group) if tokens.is_attribute(at) => {
                    let text = group.stream().to_string();
                    is_exported |= text.contains("macro_export") || text.contains('$');
                    match is_made && !text.starts_with("doc") {
                        true => Self::by_path(group),
                        false => Self::from(To::Nowhere),
                    }
                }
                TokenTree::Group(group) => {
                    let inside = match around {
                        Around::Macro => Around::Macro,
                        _ if tokens.defines_macro(at, is_exported || of == Of::Itself) => {
                            Around::Macro
                        }
                        Around::Items => match tokens.item_before(at) {
                            true => Around::Items,
                            false if of == Of::Code && tokens.is_call(at) => Around::Macro,
                            false => Around::Code,
                        },
                        Around::Code if of == Of::Code && tokens.is_call(at) => Around::Macro,
                        Around::Code => Around::Code,
                    };
                    is_exported = false;
                    Self::in_tokens(group.stream(), of, inside)
                }
                TokenTree::Ident(word)
                    if word == "include" && !tokens.is(at.wrapping_sub(1), '$') =>
                {
                    match tokens.0.get(at + 2) {
                        Some(TokenTree::Group(argument)) if tokens.is(at + 1, '!') => match is_made
                        {
                            true => Self::by_argument(argument.stream()),
                            false => Self::from(To::Nowhere),
                        },
                        // `use std::include as other`
                        _ if is_made || tokens.is_word(at + 1, "as") => Self::from(To::InPackage),
                        _ => Self::from(To::Nowhere),
                    }
                }
                TokenTree::Ident(word)
                    if word == "mod" && is_made && !tokens.is(at.wrapping_sub(1), '$') =>
                {
                    Self::by_module(&tokens.0[at + 1..])
                }
                TokenTree::Literal(one) if of == Of::Code => match text_of(&one.to_string()) {
                    // A word alone is a name, as in a list of all keywords.
                    Some(text) if text.contains([';', '!', '=']) => match text.parse() {
                        Ok(tokens) => Self::in_tokens(tokens, of, Around::Macro),
                        Err(_) if text.contains("include!") => Self::from(To::Anywhere),
                        Err(_) => Self::from(To::Nowhere),
                    },
                    _ => Self::from(To::Nowhere),
                },
                TokenTree::Punct(sign) if sign.as_char() == ';' => {
                    is_exported = false;
                    Self::from(To::Nowhere)
                }
                TokenTree::Ident(_) | TokenTree::Literal(_) | TokenTree::Punct(_) => {
                    Self::from(To::Nowhere)
                }
            };
            found = found.with(here);
        }
        found
    }

    /// By what stands after the word `mod`: `name;`, also with a name that is put in later, or `name { .. }` with a gap in it.
    fn by_module(rest: &[TokenTree]) -> Self {
        let end = rest.iter().find_map(|token| match token {
            TokenTree::Punct(sign) if sign.as_char() == ';' => Some(Self::from(To::InPackage)),
            TokenTree::Group(group) if group.delimiter() == Delimiter::Brace => Some(Self {
                to: To::Nowhere,
                moves: has_gap(group.stream()),
            }),
            _ => None,
        });
        match rest.is_empty() {
            true => Self::from(To::Nowhere),
            false => end.unwrap_or(Self::from(To::InPackage)),
        }
    }

    /// `#[path = ".."]`, also in a `cfg_attr`. It can stand before a `mod name;` that the macro is given.
    fn by_path(attribute: &Group) -> Self {
        let tokens: Vec<_> = attribute.stream().into_iter().collect();
        let mut found = Self::default();
        for (at, token) in tokens.iter().enumerate() {
            found = found.with(match token {
                TokenTree::Group(group) => Self::by_path(group),
                TokenTree::Ident(word) if word == "path" && matches!(tokens.get(at + 1), Some(TokenTree::Punct(sign)) if sign.as_char() == '=') => {
                    Self::by_argument(tokens[at + 2..].iter().cloned().collect())
                }
                _ => Self::from(To::Nowhere),
            });
        }
        found
    }

    /// By what stands in an `include!`: the path, or what makes it.
    fn by_argument(argument: TokenStream) -> Self {
        let mut texts = Vec::new();
        texts_in(argument, &mut texts);
        let has = |name: &str| texts.iter().any(|text| text == name);
        let starts = |start: &str| texts.iter().any(|text| text.starts_with(start));
        Self::from(match () {
            () if texts.iter().any(|text| text.contains("..")) => To::Anywhere,
            () if has("OUT_DIR") => To::Written,
            // Its tests and examples are looked at only if something leads anywhere.
            () if has("CARGO_MANIFEST_DIR") && starts("/src/") => To::InPackage,
            () if has("CARGO_MANIFEST_DIR") || starts("/") => To::Anywhere,
            () => To::InPackage,
        })
    }
}

/// The tokens beside each other, by their place.
struct Tokens<'a>(&'a [TokenTree]);

impl Tokens<'_> {
    fn is(&self, at: usize, sign: char) -> bool {
        matches!(self.0.get(at), Some(TokenTree::Punct(one)) if one.as_char() == sign)
    }

    fn is_word(&self, at: usize, wanted: &str) -> bool {
        matches!(self.0.get(at), Some(TokenTree::Ident(word)) if word == wanted)
    }

    fn is_name(&self, at: usize) -> bool {
        matches!(self.0.get(at), Some(TokenTree::Ident(_)))
    }

    /// `#[..]` or `#![..]`
    fn is_attribute(&self, at: usize) -> bool {
        let is_list = matches!(&self.0[at], TokenTree::Group(group) if group.delimiter() == Delimiter::Bracket);
        is_list
            && at > 0
            && (self.is(at - 1, '#') || at > 1 && self.is(at - 1, '!') && self.is(at - 2, '#'))
    }

    /// Whether this is what stands in the brackets of `name!(..)`.
    fn is_call(&self, at: usize) -> bool {
        at > 1 && self.is(at - 1, '!') && self.is_name(at - 2)
    }

    /// Whether this is what stands in `macro_rules! name { .. }`, also with a `$name`, or in `macro name(..) { .. }`.
    fn defines_macro(&self, at: usize, is_exported: bool) -> bool {
        let is_before = |back: &usize, word| at >= *back && self.is_word(at - back, word);
        is_exported && [3, 4].iter().any(|back| is_before(back, "macro_rules"))
            || [2, 3].iter().any(|back| is_before(back, "macro"))
    }

    /// Whether this has items again: what a macro is given that is called in the place of an item, a branch in it as `cfg_if!`
    /// has them, and `mod name { .. }`.
    fn item_before(&self, at: usize) -> bool {
        if self.is_call(at) {
            // Back over the path of the macro
            let mut start = at - 2;
            while start > 0 && (self.is_name(start - 1) || self.is(start - 1, ':')) {
                start -= 1;
            }
            return match start.checked_sub(1).map(|before| &self.0[before]) {
                None | Some(TokenTree::Group(_)) => true,
                Some(TokenTree::Punct(sign)) => sign.as_char() == ';',
                Some(TokenTree::Ident(_) | TokenTree::Literal(_)) => false,
            };
        }
        at > 1 && self.is_word(at - 2, "mod")
            || at > 0 && (self.is_attribute(at - 1) || self.is_word(at - 1, "else"))
    }
}

/// Whether something is put into these items, as `$name` or `#name`. Not what only becomes an argument of a macro.
fn has_gap(tokens: TokenStream) -> bool {
    let tokens: Vec<_> = tokens.into_iter().collect();
    let tokens = Tokens(&tokens);
    tokens.0.iter().enumerate().any(|(at, token)| match token {
        TokenTree::Punct(sign) if sign.as_char() == '$' => true,
        TokenTree::Punct(sign) if sign.as_char() == '#' => match tokens.0.get(at + 1) {
            Some(TokenTree::Group(group)) => group.delimiter() == Delimiter::Parenthesis,
            Some(TokenTree::Ident(_)) => true,
            _ => false,
        },
        TokenTree::Group(group) => !tokens.is_call(at) && has_gap(group.stream()),
        _ => false,
    })
}

/// The value of a literal that is a text.
fn text_of(literal: &str) -> Option<String> {
    syn::parse_str::<syn::LitStr>(literal)
        .ok()
        .map(|text| text.value())
}

/// Each text in it, in its order.
pub(super) fn texts_in(tokens: TokenStream, texts: &mut Vec<String>) {
    for token in tokens {
        match token {
            TokenTree::Group(group) => texts_in(group.stream(), texts),
            TokenTree::Literal(one) => texts.extend(text_of(&one.to_string())),
            TokenTree::Ident(_) | TokenTree::Punct(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOVES: Leads = Leads {
        to: To::Nowhere,
        moves: true,
    };

    fn assert_leads(cases: &[(&str, Leads)], of: Of) {
        for (text, leads) in cases {
            assert!(text.parse::<TokenStream>().is_ok(), "{text}");
            assert_eq!(Leads::of(text, of), *leads, "{of:?}: {text}");
        }
    }

    /// Each text is the body of a macro.
    #[test]
    fn a_macro_leads_to_what_it_names() {
        let cases: [(&str, Leads); 27] = [
            ("include!(\"b.rs\");", To::InPackage.into()),
            ("$crate::include!(\"b.rs\");", To::InPackage.into()),
            ("::std::include!($n);", To::InPackage.into()),
            ("include! { $n }", To::InPackage.into()),
            (
                "include!(concat!(\"a\", stringify!($n), \".rs\"));",
                To::InPackage.into(),
            ),
            ("use std::include as load;", To::InPackage.into()),
            ("mod b;", To::InPackage.into()),
            ("$v mod $n;", To::InPackage.into()),
            ("mod [<a $n>];", To::InPackage.into()),
            ("mod $n $end", To::InPackage.into()),
            ("fn f() { mod b; }", To::InPackage.into()),
            ("#[path = \"b.rs\"] $i", To::InPackage.into()),
            ("#[path = $p] $i", To::InPackage.into()),
            (
                "#[cfg_attr(unix, path = \"b.rs\")] $i",
                To::InPackage.into(),
            ),
            (
                "include!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/src/b.rs\"));",
                To::InPackage.into(),
            ),
            (
                "include!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/tests/b.rs\"));",
                To::Anywhere.into(),
            ),
            ("include!(\"../b.rs\");", To::Anywhere.into()),
            ("include!(\"/b.rs\");", To::Anywhere.into()),
            ("#[path = \"../b.rs\"] mod b;", To::Anywhere.into()),
            (
                "include!(concat!(env!(\"OUT_DIR\"), $n));",
                To::Written.into(),
            ),
            (
                "include!(concat!(env!(\"OUT_DIR\"), \"/../b.rs\"));",
                To::Anywhere.into(),
            ),
            ("mod a { $($i)* }", MOVES),
            ("mod a { pub fn f() {} }", Leads::default()),
            ("include_str!(\"b.rs\")", Leads::default()),
            ("$($mod:tt)* => { $($mod)* }", Leads::default()),
            (
                "#[doc = \" mod b; include!(c)\"] fn f(path: u8) {}",
                Leads::default(),
            ),
            ("$t::path(\"mod b;\")", Leads::default()),
        ];
        for (body, leads) in cases {
            let rules = |before: &str| format!("{before} macro_rules! m {{ () => {{ {body} }} }}");
            let exported = rules("#[doc = \"m\"] #[macro_export] #[allow(unused)]");
            let made = format!("make! {{ #[$a] macro_rules! $m {{ () => {{ {body} }} }} }}");
            let new = format!("pub macro m() {{ {body} }}");
            for text in [&exported, &made, &new] {
                assert_leads(&[(text, leads)], Of::Others);
                assert_leads(&[(text, leads)], Of::Itself);
            }
            // One for the package alone
            let own = rules("#[macro_export] fn f() {}");
            assert_leads(&[(&own, leads)], Of::Itself);
            if !body.contains(" as load") {
                assert_leads(&[(&own, Leads::default())], Of::Others);
            }
        }
    }

    /// What a procedural macro makes stands in `quote!` or in a text. What it is made of itself leads to its own files.
    #[test]
    fn a_procedural_macro_leads_to_what_it_writes() {
        let inside: Leads = To::InPackage.into();
        assert_leads(
            &[
                ("fn f() { quote! { include!(\"b.rs\"); } }", inside),
                ("fn f() { quote::quote!(mod #name;) }", inside),
                ("fn f() { let a = quote! { #[path = #p] mod b; }; }", inside),
                ("fn f() { own! { mod b; } }", inside),
                ("macro_rules! own { () => { quote! { mod b; } } }", inside),
                (
                    "const A: &str = concat!(\"mod \", \"b;\", \"mod c;\");",
                    inside,
                ),
                ("fn f() { \"mod b;\".parse() }", inside),
                ("fn f() { format!(\"include!({name:?});\") }", inside),
                ("fn f() { \"include!(\\\"b.rs\" }", To::Anywhere.into()),
                ("fn f() { quote! { mod a { #(#items)* } } }", MOVES),
                (
                    "cfg_if! { if #[cfg(a)] { fn f() { quote! { mod b; } } } }",
                    inside,
                ),
                // Its own files
                ("mod b; include!(\"c.rs\");", Leads::default()),
                (
                    "cfg_if! { if #[cfg(a)] { mod b; } else { mod c; } }",
                    Leads::default(),
                ),
                ("mod a { a::own! { mod b; } }", Leads::default()),
                (
                    "macro_rules! own { () => { mod b; } } own! {}",
                    Leads::default(),
                ),
                // Names alone
                (
                    "const WORDS: [&str; 2] = [\"mod\", \"include\"];",
                    Leads::default(),
                ),
                (
                    "fn f(path: &Path) { path.join(\"include\") }",
                    Leads::default(),
                ),
            ],
            Of::Code,
        );
    }
}
