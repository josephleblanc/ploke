//! The conditions of the crate `rustversion`: `#[rustversion::since(1.46)]` keeps an item only for these compilers.
//!
//! They are macros, but what they do is known, and they are used like `cfg`. The rules are those of `rustversion` 1.0.

use std::cmp::Ordering;
use std::str::FromStr;

use proc_macro2::{TokenStream, TokenTree};
use syn::Token;
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;

/// The compiler that Cargo uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Compiler {
    minor: u16,
    patch: u16,
    channel: Channel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Channel {
    Stable,
    Beta,
    Nightly(Date),
    /// Built by hand.
    Dev,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Date {
    year: u16,
    month: u8,
    day: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Release {
    minor: u16,
    patch: Option<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bound {
    Nightly(Date),
    Stable(Release),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Condition {
    Stable(Option<Release>),
    Beta,
    Nightly(Option<Date>),
    Since(Bound),
    Before(Bound),
    Not(Box<Condition>),
    Any(Vec<Condition>),
    All(Vec<Condition>),
}

/// Reads what `rustc --version` prints, without the `rustc` in front: `1.46.0-nightly (346aec9b0 2020-07-11)`.
impl FromStr for Compiler {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        let (number, commit) = text.trim().split_once(' ').unwrap_or((text.trim(), ""));
        let (number, channel) = match number.split_once('-') {
            Some((number, channel)) => (number, Some(channel)),
            None => (number, None),
        };
        let parts: Vec<&str> = number.split('.').collect();
        let ["1", minor, patch] = parts[..] else {
            return Err(());
        };
        let date = || {
            let date = commit.strip_suffix(')')?.split_once(' ')?.1;
            let mut parts = date.split('-');
            let date = Date {
                year: parts.next()?.parse().ok()?,
                month: parts.next()?.parse().ok()?,
                day: parts.next()?.parse().ok()?,
            };
            parts.next().is_none().then_some(date)
        };
        let channel = match channel {
            None => Channel::Stable,
            Some("dev") => Channel::Dev,
            Some(channel) if channel.starts_with("beta") => Channel::Beta,
            Some("nightly") if !commit.contains(' ') => Channel::Dev,
            Some("nightly") => Channel::Nightly(date().ok_or(())?),
            Some(_) => return Err(()),
        };
        Ok(Self {
            minor: minor.parse().map_err(|_| ())?,
            patch: patch.parse().map_err(|_| ())?,
            channel,
        })
    }
}

impl Compiler {
    fn compare(self, bound: Bound) -> Ordering {
        match (bound, self.channel) {
            (Bound::Nightly(_), Channel::Stable | Channel::Beta) => Ordering::Less,
            (Bound::Nightly(_), Channel::Dev) => Ordering::Greater,
            (Bound::Nightly(date), Channel::Nightly(own)) => own.cmp(&date),
            (Bound::Stable(release), _) => {
                (self.minor, self.patch).cmp(&(release.minor, release.patch.unwrap_or(0)))
            }
        }
    }

    pub(super) fn meets(self, condition: &Condition) -> bool {
        match condition {
            Condition::Stable(None) => self.channel == Channel::Stable,
            Condition::Stable(Some(release)) => {
                self.channel == Channel::Stable
                    && self.minor == release.minor
                    && release.patch.is_none_or(|patch| self.patch == patch)
            }
            Condition::Beta => self.channel == Channel::Beta,
            Condition::Nightly(None) => {
                matches!(self.channel, Channel::Nightly(_) | Channel::Dev)
            }
            Condition::Nightly(Some(date)) => self.channel == Channel::Nightly(*date),
            Condition::Since(bound) => self.compare(*bound).is_ge(),
            Condition::Before(bound) => self.compare(*bound).is_lt(),
            Condition::Not(inner) => !self.meets(inner),
            Condition::Any(all) => all.iter().any(|one| self.meets(one)),
            Condition::All(all) => all.iter().all(|one| self.meets(one)),
        }
    }
}

impl Condition {
    /// The condition in the attribute `path tokens`, or `None` if it is another attribute. `rustversion::attr` is
    /// one: it adds attributes and leaves the item.
    pub(super) fn of_attribute(content: TokenStream) -> Option<syn::Result<Self>> {
        let mut tokens = content.into_iter().peekable();
        while tokens
            .next_if(|token| matches!(token, TokenTree::Punct(_)))
            .is_some()
        {}
        let is_crate =
            |token: &TokenTree| matches!(token, TokenTree::Ident(name) if name == "rustversion");
        tokens.next_if(is_crate)?;
        let rest: Vec<_> = tokens.skip(2).collect();
        let name = rest.first()?.to_string();
        const KNOWN: [&str; 8] = [
            "stable", "beta", "nightly", "since", "before", "not", "any", "all",
        ];
        KNOWN
            .contains(&name.as_str())
            .then(|| syn::parse2(rest.into_iter().collect()))
    }
}

fn number<T: FromStr<Err: std::fmt::Display>>(input: ParseStream) -> syn::Result<T> {
    input.parse::<syn::LitInt>()?.base10_parse()
}

impl Parse for Date {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let year = number(input)?;
        input.parse::<Token![-]>()?;
        let month = number(input)?;
        input.parse::<Token![-]>()?;
        let day = number(input)?;
        Ok(Self { year, month, day })
    }
}

/// `1.46` is one number for Rust, and `1.46.0` is `1.46`, `.` and `0`.
impl Parse for Release {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let number = input.parse::<syn::LitFloat>()?;
        let text = number.to_string();
        let minor = text.strip_prefix("1.").and_then(|rest| rest.parse().ok());
        let expected = || syn::Error::new(number.span(), "expected a release like 1.31");
        let minor = minor.ok_or_else(expected)?;
        let patch = match input.parse::<Option<Token![.]>>()? {
            Some(_) => Some(self::number(input)?),
            None => None,
        };
        Ok(Self { minor, patch })
    }
}

impl Parse for Bound {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        match input.peek(syn::LitFloat) {
            true => input.parse().map(Self::Stable),
            false => input.parse().map(Self::Nightly),
        }
    }
}

/// `(value)`, with a comma after it or not.
fn in_parens<T: Parse>(input: ParseStream) -> syn::Result<T> {
    let inner;
    syn::parenthesized!(inner in input);
    let value = inner.parse()?;
    inner.parse::<Option<Token![,]>>()?;
    match inner.is_empty() {
        true => Ok(value),
        false => Err(inner.error("unexpected token")),
    }
}

impl Parse for Condition {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let name = input.parse::<syn::Ident>()?;
        let has_parens = input.peek(syn::token::Paren);
        let list = || {
            let inner;
            syn::parenthesized!(inner in input);
            let all = Punctuated::<Self, Token![,]>::parse_terminated(&inner)?;
            Ok(all.into_iter().collect())
        };
        match name.to_string().as_str() {
            "stable" if has_parens => in_parens(input).map(|release| Self::Stable(Some(release))),
            "stable" => Ok(Self::Stable(None)),
            "beta" => Ok(Self::Beta),
            "nightly" if has_parens => in_parens(input).map(|date| Self::Nightly(Some(date))),
            "nightly" => Ok(Self::Nightly(None)),
            "since" => in_parens(input).map(Self::Since),
            "before" => in_parens(input).map(Self::Before),
            "not" => in_parens(input).map(|inner| Self::Not(Box::new(inner))),
            "any" => list().map(Self::Any),
            "all" => list().map(Self::All),
            _ => Err(syn::Error::new(
                name.span(),
                "expected a condition of `rustversion`",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The answers follow from the source of `rustversion` 1.0.20.
    #[test]
    fn conditions_are_decided_as_rustversion_does() {
        let compiler = |text: &str| Compiler::from_str(text).unwrap();
        let stable = compiler("1.46.2 (04488afe3 2020-08-24)");
        let beta = compiler("1.46.0-beta.2 (6f959902b 2020-07-23)");
        let nightly = compiler("1.46.0-nightly (346aec9b0 2020-07-11)");
        let dev = compiler("1.46.0-dev");
        for (text, answers) in [
            ("stable", [true, false, false, false]),
            ("stable(1.46)", [true, false, false, false]),
            ("stable(1.46.2)", [true, false, false, false]),
            ("stable(1.46.0)", [false; 4]),
            ("beta", [false, true, false, false]),
            ("nightly", [false, false, true, true]),
            ("nightly(2020-07-11)", [false, false, true, false]),
            ("since(1.46)", [true; 4]),
            ("since(1.46.1)", [true, false, false, false]),
            ("before(1.46)", [false; 4]),
            ("before(1.100)", [true; 4]),
            ("since(2020-07-11)", [false, false, true, true]),
            ("before(2020-07-11)", [true, true, false, false]),
            ("not(nightly)", [true, true, false, false]),
            ("all(since(1.40), not(beta),)", [true, false, true, true]),
            ("any(beta, before(1.9))", [false, true, false, false]),
            ("any()", [false; 4]),
            ("all()", [true; 4]),
        ] {
            let attribute = format!("rustversion::{text}").parse().unwrap();
            let condition = Condition::of_attribute(attribute).unwrap().unwrap();
            let found = [stable, beta, nightly, dev].map(|compiler| compiler.meets(&condition));
            assert_eq!(found, answers, "{text}");
        }
    }

    #[test]
    fn what_is_no_condition_is_told_from_a_broken_one() {
        let read = |text: &str| Condition::of_attribute(text.parse().unwrap());
        for other in [
            "rustversion::attr(nightly, ignore)",
            "stable(feature = \"x\")",
            "inline",
            "other::since(1.2)",
        ] {
            assert!(read(other).is_none(), "{other}");
        }
        for broken in ["since", "since(2.1)", "before(1.2 1.3)", "not()", "any(x)"] {
            let text = format!("rustversion::{broken}");
            assert!(read(&text).unwrap().is_err(), "{broken}");
        }
        for unknown in ["", "2.0.0", "1.46", "1.46.0-other"] {
            assert!(Compiler::from_str(unknown).is_err(), "{unknown}");
        }
    }
}
