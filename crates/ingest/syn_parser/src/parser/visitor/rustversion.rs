//! The conditions of the crate `rustversion`: `#[rustversion::since(1.46)]` keeps an item only for these compilers.
//!
//! They are macros, but what they do is known, and they are used like `cfg`. The rules are those of `rustversion` 1.0.
//!
//! Files are read alone, so a name counts as one of `rustversion` if the manifest and the `use` lines of its own module say
//! so. A name that comes another way (`use super::*`, `extern crate rustversion as rv` in another file) stays a macro that is
//! not expanded. A glob that brings another module of the name `rustversion` changes nothing: rustc then refuses
//! `rustversion::since` as ambiguous.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::str::FromStr;

use proc_macro2::TokenStream;
use quote::quote;
use syn::Token;
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;

use super::cfg_evaluator::ActiveCfg;

/// The macros that take a condition, and `attr`, which adds attributes if one holds.
const MACROS: [&str; 9] = [
    "all", "any", "attr", "before", "beta", "nightly", "not", "since", "stable",
];

/// What a package that uses `rustversion` knows of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Versions {
    /// In a module without `use` lines for it.
    names: Names,
    /// `None` if it is not known.
    compiler: Option<Compiler>,
}

impl Versions {
    /// `crates`: what the manifest calls `rustversion`. `compiler`: what `rustc --version` prints, without the `rustc` in
    /// front.
    pub(crate) fn new(crates: impl Iterator<Item = String>, compiler: Option<&str>) -> Self {
        let names = Names {
            crates: crates.collect(),
            ..Names::default()
        };
        Self {
            names,
            compiler: compiler.and_then(|text| text.parse().ok()),
        }
    }
}

/// The names in a module that mean `rustversion` or one of its macros.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Names {
    crates: BTreeSet<String>,
    /// Those of `crates` that the module declares, so that `self::` leads to them.
    own: BTreeSet<String>,
    macros: BTreeMap<String, &'static str>,
}

#[derive(Debug, PartialEq, Eq)]
enum Meaning {
    Crate,
    Macro(&'static str),
}

/// What a module declares.
pub(super) enum Declared {
    /// Something else than a `use`, with the name of a module or type.
    Item(String),
    /// `name`: `None` for `*`. The path of an `extern crate` starts with an empty name, as `::rustversion` does.
    Use {
        path: Vec<String>,
        name: Option<String>,
    },
}

impl Names {
    /// `package`: the names that the manifest gives.
    fn meaning(&self, path: &[String], package: &Self) -> Option<Meaning> {
        let (crates, macros, path) = match path {
            [first, rest @ ..] if first.is_empty() => (&package.crates, &package.macros, rest),
            [first, rest @ ..] if first == "self" => (&self.own, &self.macros, rest),
            _ => (&self.crates, &self.macros, path),
        };
        match path {
            [name] if crates.contains(name) => Some(Meaning::Crate),
            [name] => macros.get(name).copied().map(Meaning::Macro),
            [first, name] if crates.contains(first) => {
                let known = MACROS.into_iter().find(|known| known == name);
                known.map(Meaning::Macro)
            }
            _ => None,
        }
    }

    /// The names in a module or block that declares this. `around`: those that it has without.
    fn within(around: &Self, declared: &[Declared], package: &Self) -> Self {
        let mut names = around.clone();
        // One `use` can lead to another, so this ends when nothing changes. Code that rustc takes has no circle.
        for _ in 0..=declared.len() {
            let mut next = around.clone();
            let mut others = Vec::new();
            for item in declared {
                let (path, name) = match item {
                    Declared::Item(name) => {
                        next.crates.remove(name);
                        next.own.remove(name);
                        continue;
                    }
                    Declared::Use { path, name } => (path, name),
                };
                match (names.meaning(path, package), name) {
                    (Some(Meaning::Crate), Some(name)) => {
                        next.crates.insert(name.clone());
                        next.own.insert(name.clone());
                    }
                    (Some(Meaning::Crate), None) => {
                        next.macros
                            .extend(MACROS.map(|name| (name.to_string(), name)));
                    }
                    (Some(Meaning::Macro(known)), Some(name)) => {
                        next.macros.insert(name.clone(), known);
                    }
                    (None, Some(name)) => others.push(name),
                    (_, None) => {}
                }
            }
            for name in others {
                next.crates.remove(name);
                next.own.remove(name);
                next.macros.remove(name);
            }
            if next == names {
                break;
            }
            names = next;
        }
        names
    }
}

/// What the conditions in a file say, and in what macro calls made in it.
#[derive(Debug, Default)]
pub(crate) struct Decided {
    /// Where the attributes start that leave their item as it is. They are no macros any more.
    done: HashSet<usize>,
    /// Those that the compiler decides, if it is not known or ploke cannot read the condition.
    pub(super) open: BTreeSet<String>,
    /// The names in modules with `use` lines for `rustversion`.
    names: HashMap<Vec<String>, Names>,
}

impl Decided {
    pub(super) fn is_done(&self, start: usize) -> bool {
        self.done.contains(&start)
    }

    /// Takes over what was found in a text that a macro call in the same file made. Only its places count from now on.
    pub(super) fn replace(&mut self, made: Self) {
        self.done = made.done;
        self.open.extend(made.open);
        self.names.extend(made.names);
    }
}

/// What [`Active::within`] goes through.
pub(super) enum Inner {
    /// The items of the text itself.
    Text,
    Module(String),
    Block,
}

/// What is active where a text is gone through. Without `rustversion` in the package, only the configuration counts.
pub(super) struct Active<'a> {
    pub(super) cfg: &'a ActiveCfg,
    /// The module.
    path: Vec<String>,
    names: Names,
    pub(super) decided: Decided,
}

impl<'a> Active<'a> {
    /// `known`: what was found in the file, if the text is one that a macro call in the module `path` made.
    pub(super) fn new(cfg: &'a ActiveCfg, path: Vec<String>, known: Option<&Decided>) -> Self {
        let names = known.and_then(|known| known.names.get(&path));
        let names = names.or(cfg.versions().map(|versions| &versions.names));
        Self {
            names: names.cloned().unwrap_or_default(),
            cfg,
            path,
            decided: Decided::default(),
        }
    }

    /// For an item in code, where no name is known to mean `rustversion`.
    pub(super) fn in_code(cfg: &'a ActiveCfg) -> Self {
        Self {
            names: Names::default(),
            cfg,
            path: Vec::new(),
            decided: Decided::default(),
        }
    }

    /// Looks at what is declared among the items that `run` goes through. A module in this one sees no `use` of this one.
    pub(super) fn within<T>(
        &mut self,
        inner: Inner,
        declared: impl IntoIterator<Item = Declared>,
        run: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let Some(versions) = self.cfg.versions() else {
            return run(self);
        };
        let declared: Vec<_> = declared.into_iter().collect();
        let package = &versions.names;
        let around = match inner {
            Inner::Module(_) => package,
            Inner::Text | Inner::Block => &self.names,
        };
        let mut names = Names::within(around, &declared, package);
        let is_block = matches!(inner, Inner::Block);
        if is_block {
            // `self::` leads out of the block.
            names.own.clone_from(&around.own);
        }
        let depth = self.path.len();
        if let Inner::Module(name) = inner {
            self.path.push(name);
        }
        if names != *package && !is_block {
            self.decided.names.insert(self.path.clone(), names.clone());
        }
        let before = std::mem::replace(&mut self.names, names);
        let result = run(self);
        self.names = before;
        self.path.truncate(depth);
        result
    }

    /// The attributes that this one adds: `cfg(false)` for a condition that does not hold. One that holds changes nothing,
    /// so the item stays as it is written. If nobody knows, the attribute is a macro like any other that ploke does not
    /// expand.
    pub(super) fn added(
        &mut self,
        path: impl FnOnce() -> (Vec<String>, usize),
        arguments: impl FnOnce() -> TokenStream,
    ) -> Vec<TokenStream> {
        let Some(versions) = self.cfg.versions() else {
            return Vec::new();
        };
        let (path, start) = path();
        let Some(Meaning::Macro(name)) = self.names.meaning(&path, &versions.names) else {
            return Vec::new();
        };
        let arguments = arguments();
        let holds = |condition: &Condition| Some(versions.compiler?.meets(condition));
        if name == "attr" {
            let Ok(Addition { condition, then }) = syn::parse2(arguments) else {
                return Vec::new();
            };
            let added = match holds(&condition) {
                Some(false) => Vec::new(),
                // `const` is no attribute.
                Some(true) if !starts_with_const(&then) => {
                    vec![quote!(cfg_attr(all(), #then))]
                }
                _ => return Vec::new(),
            };
            self.decided.done.insert(start);
            return added;
        }
        let condition = Condition::read(name, arguments.clone()).ok();
        match condition.as_ref().and_then(holds) {
            Some(true) => {
                self.decided.done.insert(start);
                Vec::new()
            }
            Some(false) => vec![quote!(cfg(false))],
            None => {
                let text = match arguments.is_empty() {
                    true => path.join("::"),
                    false => format!("{}({arguments})", path.join("::")),
                };
                self.decided.open.insert(text.replace(' ', ""));
                Vec::new()
            }
        }
    }
}

fn starts_with_const(tokens: &TokenStream) -> bool {
    let first = tokens.clone().into_iter().next();
    first.is_some_and(|first| first.to_string() == "const")
}

/// `condition, attribute, attribute`
struct Addition {
    condition: Condition,
    then: TokenStream,
}

impl Parse for Addition {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let condition = input.parse()?;
        input.parse::<Token![,]>()?;
        let then = input.parse()?;
        Ok(Self { condition, then })
    }
}

/// The compiler that Cargo uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Compiler {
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
enum Condition {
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

    fn meets(self, condition: &Condition) -> bool {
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
    /// The condition `name(arguments)`, or `name` alone.
    fn read(name: &str, arguments: TokenStream) -> syn::Result<Self> {
        let name = syn::Ident::new(name, proc_macro2::Span::call_site());
        match arguments.is_empty() {
            true => syn::parse2(quote!(#name)),
            false => syn::parse2(quote!(#name(#arguments))),
        }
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
            let condition = syn::parse_str(text).unwrap();
            let found = [stable, beta, nightly, dev].map(|compiler| compiler.meets(&condition));
            assert_eq!(found, answers, "{text}");
        }
    }

    #[test]
    fn broken_text_is_refused() {
        for broken in ["since", "since(2.1)", "before(1.2 1.3)", "not()", "any(x)"] {
            assert!(syn::parse_str::<Condition>(broken).is_err(), "{broken}");
        }
        for unknown in ["", "2.0.0", "1.46", "1.46.0-other"] {
            assert!(Compiler::from_str(unknown).is_err(), "{unknown}");
        }
    }
}
