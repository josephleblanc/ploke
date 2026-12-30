//! The unstable syntax in the source of the standard library that `syn` 2 cannot read.
//!
//! Each form is known, and what it means for the questions that ploke asks. Its words are overwritten with spaces, so
//! that everything else stays at its place. Another form is left as it is, and then the file does not parse.
//! `syn` 3 reads all of them, so this file can go when ploke uses that.

use std::ops::Range;

use proc_macro2::{Delimiter, TokenStream, TokenTree};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Form {
    /// `const trait` and `const impl`: also for code that runs while compiling.
    ConstItem,
    /// `T: const Tr` and `T: [const] Tr`. The bound holds in any case; code that runs while compiling needs more.
    ConstBound,
    /// `impl(self) trait`: nobody else can implement it.
    ImplVisibility,
    /// `final fn`: no impl can replace the method.
    FinalMethod,
    /// `super let`: how long a value in a body lives.
    SuperLet,
    /// `#[derive_const(..)]`: the impls of `#[derive(..)]`, for code that runs while compiling too. `derive` stays.
    DeriveConst,
}

/// A form at its place in the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    pub form: Form,
    pub range: Range<usize>,
}

/// The text with spaces in place of the forms, and where they were. What cannot be split into tokens stays as it is: it
/// cannot be parsed either.
pub(crate) fn blank(text: &str) -> (String, Vec<Mark>) {
    let mut marks = Vec::new();
    if let Ok(tokens) = text.parse() {
        find(tokens, &mut marks);
    }
    let mut bytes = text.as_bytes().to_vec();
    for mark in &marks {
        // They are plain words and brackets, so a byte is a character. A line has to stay one.
        let words = bytes[mark.range.clone()].iter_mut();
        words
            .filter(|byte| **byte != b'\n')
            .for_each(|byte| *byte = b' ');
    }
    let text = String::from_utf8(bytes).expect("whole words were replaced");
    (text, marks)
}

fn find(tokens: TokenStream, marks: &mut Vec<Mark>) {
    let all: Vec<TokenTree> = tokens.into_iter().collect();
    let word = |at: usize| match all.get(at) {
        Some(TokenTree::Ident(word)) => word.to_string(),
        _ => String::new(),
    };
    let sign = |at: usize| match all.get(at) {
        Some(TokenTree::Punct(sign)) => Some(sign.as_char()),
        _ => None,
    };
    for (at, token) in all.iter().enumerate() {
        let before = at.checked_sub(1).and_then(sign);
        let next = word(at + 1);
        let found = match token {
            TokenTree::Ident(name) => match name.to_string().as_str() {
                "impl" => {
                    let is_group = |token: &TokenTree| matches!(token, TokenTree::Group(group) if group.delimiter() == Delimiter::Parenthesis);
                    let is_trait = matches!(&*word(at + 2), "trait" | "unsafe" | "const" | "auto");
                    let is_form = all.get(at + 1).is_some_and(is_group) && is_trait;
                    is_form.then_some((Form::ImplVisibility, 2))
                }
                // `*const T`
                "const" if before == Some('*') => None,
                "const" => {
                    let after_unsafe = word(at + 2);
                    let item = match next.as_str() {
                        "unsafe" => &after_unsafe,
                        _ => &next,
                    };
                    let is_path = sign(at + 1) == Some(':')
                        || !matches!(&*next, "" | "fn" | "unsafe" | "move" | "async");
                    match item.as_str() {
                        "trait" | "impl" | "auto" => Some((Form::ConstItem, 1)),
                        _ if matches!(before, Some(':' | '+')) && is_path => {
                            Some((Form::ConstBound, 1))
                        }
                        _ => None,
                    }
                }
                "final" => matches!(&*next, "fn" | "const" | "unsafe" | "async")
                    .then_some((Form::FinalMethod, 1)),
                "super" => (next == "let").then_some((Form::SuperLet, 1)),
                "derive_const" => {
                    let end = token.span().byte_range().end;
                    let range = end - "_const".len()..end;
                    marks.push(Mark {
                        form: Form::DeriveConst,
                        range,
                    });
                    None
                }
                _ => None,
            },
            TokenTree::Group(group) if group.delimiter() == Delimiter::Bracket => {
                let mut inside = group.stream().into_iter();
                let is_const =
                    matches!(inside.next(), Some(TokenTree::Ident(word)) if word == "const");
                // A call of a macro can have `[const]` in any other place, as a mark of its own.
                let is_impl = at.checked_sub(1).is_some_and(|at| word(at) == "impl");
                let is_bound = matches!(before, Some(':' | '+')) || is_impl || ends_for(&all[..at]);
                (is_const && inside.next().is_none() && is_bound).then_some((Form::ConstBound, 1))
            }
            _ => None,
        };
        if let Some((form, count)) = found {
            let start = token.span().byte_range().start;
            let end = all[at + count - 1].span().byte_range().end;
            let range = start..end;
            marks.push(Mark { form, range });
        } else if let TokenTree::Group(group) = token {
            find(group.stream(), marks);
        }
    }
}

/// Whether the last tokens are `for<'a, 'b>`.
fn ends_for(tokens: &[TokenTree]) -> bool {
    let Some((TokenTree::Punct(end), before)) = tokens.split_last() else {
        return false;
    };
    let is_open =
        |token: &TokenTree| matches!(token, TokenTree::Punct(sign) if sign.as_char() == '<');
    let is_for = |at: usize| matches!(&before[at], TokenTree::Ident(word) if word == "for");
    let open = before.iter().rposition(is_open);
    end.as_char() == '>'
        && open
            .and_then(|open| open.checked_sub(1))
            .is_some_and(is_for)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_forms_are_blanked_and_everything_stays_at_its_place() {
        use Form::*;
        for (text, expected, forms) in [
            (
                "pub const trait A {}",
                "pub       trait A {}",
                &[ConstItem][..],
            ),
            (
                "const unsafe impl A for B {}",
                "      unsafe impl A for B {}",
                &[ConstItem],
            ),
            (
                "impl<T: [const] A + const B> C for T {}",
                "impl<T:         A +       B> C for T {}",
                &[ConstBound, ConstBound],
            ),
            (
                "fn f(a: impl for<'a> [const] B<'a>) {}",
                "fn f(a: impl for<'a>         B<'a>) {}",
                &[ConstBound],
            ),
            (
                "fn f<T: const ::a::B>() {}",
                "fn f<T:       ::a::B>() {}",
                &[ConstBound],
            ),
            (
                "pub impl(self) unsafe trait A { final fn b(&self) {} }",
                "pub            unsafe trait A {       fn b(&self) {} }",
                &[ImplVisibility, FinalMethod],
            ),
            (
                "fn f() { super let a = \"\u{e4}\"; }",
                "fn f() {       let a = \"\u{e4}\"; }",
                &[SuperLet],
            ),
            (
                "#[derive_const(Clone)] struct A;",
                "#[derive      (Clone)] struct A;",
                &[DeriveConst],
            ),
            (
                "m! { const impl A for B {} }",
                "m! {       impl A for B {} }",
                &[ConstItem],
            ),
            (
                "m! { @declare [const] fn a(b: impl [const] B); }",
                "m! { @declare [const] fn a(b: impl         B); }",
                &[ConstBound],
            ),
        ] {
            let (blanked, marks) = blank(text);
            assert_eq!(blanked, expected);
            let found: Vec<_> = marks.into_iter().map(|mark| mark.form).collect();
            assert_eq!(found, forms, "{text}");
            assert!(syn::parse_file(&blanked).is_ok(), "{text}");
        }
    }

    #[test]
    fn stable_code_stays_as_it_is() {
        for text in [
            "const A: *const u8 = f::<{ const { 1 } }>();",
            "const fn a() {} const unsafe fn b() {} pub const unsafe extern \"C\" fn c() {}",
            "impl A { const B: [u8; 1] = [C]; const fn d() {} }",
            "fn f<const N: usize>(a: impl Fn(u8)) { super::g(); let final_ = async move {}; }",
            "struct A<T: B + ?Sized, const N: usize = 1>(T);",
        ] {
            let (blanked, marks) = blank(text);
            assert_eq!((blanked.as_str(), marks.len()), (text, 0));
        }
    }

    #[test]
    fn another_form_does_not_parse() {
        for text in [
            "frozen trait A {}",
            "impl<T: maybe A> B for T {}",
            "pub impl(self) enum A {}",
        ] {
            let (blanked, _) = blank(text);
            assert!(syn::parse_file(&blanked).is_err(), "{text}");
        }
    }
}
