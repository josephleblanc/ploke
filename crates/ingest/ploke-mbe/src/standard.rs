//! The macros of the standard library that code calls most, and what the compiler makes of those that are built in.
//!
//! The rules in `standard/*.txt` are those of Rust 1.101.0 (MIT or Apache 2.0: `library/{core,alloc,std}/src/macros`,
//! `core/src/{panic,pin,task/ready,ptr/mod}.rs`), without attributes. Once the source of the standard library is read, it takes
//! their place. `builtin.txt` says in rules what `rustc_builtin_macros` and `rustc_ast_lowering/src/format.rs` build.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::error::ExpandError;
use crate::fragment::{Edition, Fragment};
use crate::matching::{Bound, first_match};
use crate::rules::Rules;
use crate::tokens::{Bracket, Context, Mark, PackageIndex, TokenKind, Tokens, Writer};

mod format;

/// A crate that comes with the compiler. `$crate` of a macro here means one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StandardCrate {
    Core,
    Alloc,
    Std,
}

impl StandardCrate {
    const ALL: [Self; 3] = [Self::Core, Self::Alloc, Self::Std];

    pub fn name(self) -> &'static str {
        match self {
            Self::Core => "core",
            Self::Alloc => "alloc",
            Self::Std => "std",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|own| own.name() == name)
    }

    pub fn from_index(index: PackageIndex) -> Option<Self> {
        Self::ALL.into_iter().find(|own| own.index() == index)
    }

    /// The last numbers, which no other crate gets.
    pub fn index(self) -> PackageIndex {
        PackageIndex(u32::MAX - self as u32)
    }
}

/// A macro of the standard library.
#[derive(Debug, Clone, Copy)]
pub enum StandardMacro {
    Rules(&'static StandardRules),
    Builtin(Builtin),
}

#[derive(Debug)]
pub struct StandardRules {
    pub rules: Rules,
    pub package: StandardCrate,
    /// `panic!` in what it makes means that of the edition of its caller (`allow_internal_unstable(edition_panic)`).
    pub keeps_edition: bool,
}

/// A macro without rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    FormatArgs,
    /// With a line break at the end.
    FormatArgsLine,
    Concat,
    Stringify,
    Value(BuiltValue),
}

/// A constant that depends on the place of the call or on the build. What it is, is not said.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuiltValue {
    /// `line!()` and `column!()`, a `u32`.
    Number,
    /// `cfg!(..)`
    Flag,
    /// `file!()`, `module_path!()`, `env!(..)`, `include_str!(..)`, or a `concat!` of one.
    Text,
    /// `option_env!(..)`
    MaybeText,
    /// `include_bytes!(..)`
    Bytes,
}

/// What a built-in macro makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Built {
    Tokens(Tokens),
    Value(BuiltValue),
}

struct Table {
    by_name: HashMap<String, StandardRules>,
}

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut by_name = HashMap::new();
        for (package, text) in [
            (StandardCrate::Core, include_str!("standard/core.txt")),
            (StandardCrate::Core, include_str!("standard/builtin.txt")),
            (StandardCrate::Alloc, include_str!("standard/alloc.txt")),
            (StandardCrate::Std, include_str!("standard/std.txt")),
        ] {
            let tokens = Tokens::made(text).expect("the rules are written as Rust");
            let mut at = 0;
            // `macro_rules` `!` name `{`
            while at < tokens.len() {
                let name = tokens.text_of(at + 2).trim_start_matches("r#");
                let end = tokens.after_tree(at + 3);
                let rules = Rules::new(tokens.slice(at + 4..end - 1), Edition::E2024);
                let rules = StandardRules {
                    rules: rules.expect("the rules can be read"),
                    package,
                    keeps_edition: name.starts_with("assert_20") || name == "debug_assert",
                };
                by_name.insert(name.to_string(), rules);
                at = end;
            }
        }
        Table { by_name }
    })
}

/// The release of Rust whose rules these are. Another one can have others, also for the same call.
/// The code of derives is that of the same release: see [`crate::ComparedRustc`].
pub const STANDARD_RELEASE: &str = "1.101.0";

impl StandardMacro {
    /// Whether code can call it without a path or `use`.
    pub fn is_in_prelude(name: &str) -> bool {
        !matches!(
            name,
            "addr_of"
                | "addr_of_mut"
                | "pin"
                | "ready"
                | "panic_2015"
                | "panic_2021"
                | "unreachable_2015"
                | "unreachable_2021"
                | "assert_2015"
                | "assert_2021"
        )
    }

    /// The macro with this name in `package`. `edition`: that of the code or macro that wrote the call.
    pub fn find(package: StandardCrate, name: &str, edition: Edition) -> Option<Self> {
        let is_old = edition < Edition::E2021;
        let builtin = match name {
            "format_args" | "const_format_args" => Builtin::FormatArgs,
            "format_args_nl" => Builtin::FormatArgsLine,
            "concat" => Builtin::Concat,
            "stringify" => Builtin::Stringify,
            "line" | "column" => Builtin::Value(BuiltValue::Number),
            "cfg" => Builtin::Value(BuiltValue::Flag),
            "file" | "module_path" | "env" | "include_str" => Builtin::Value(BuiltValue::Text),
            "option_env" => Builtin::Value(BuiltValue::MaybeText),
            "include_bytes" => Builtin::Value(BuiltValue::Bytes),
            _ => {
                let name = match name {
                    "panic" | "panic_2015" if is_old || name != "panic" => match package {
                        StandardCrate::Std => "std_panic_2015",
                        _ => "panic_2015",
                    },
                    "panic" => "panic_2021",
                    "unreachable" if is_old => "unreachable_2015",
                    "unreachable" => "unreachable_2021",
                    "assert" if is_old => "assert_2015",
                    "assert" => "assert_2021",
                    // These are only for this module.
                    "arguments" | "first" | "std_panic_2015" => return None,
                    name => name,
                };
                let found = table().by_name.get(name)?;
                let has_it = match package {
                    StandardCrate::Core => found.package == StandardCrate::Core,
                    StandardCrate::Alloc => found.package != StandardCrate::Std,
                    StandardCrate::Std => true,
                };
                return has_it.then_some(Self::Rules(found));
            }
        };
        Some(Self::Builtin(builtin))
    }
}

/// What the caller knows of a macro call that stands in the argument of another one.
pub trait InnerCalls {
    /// The text that it makes, or `None` if only the build knows it.
    fn text(&mut self, call: &Tokens) -> Option<String>;
    /// Whether it is one of `format_args!`.
    fn is_format(&mut self, call: &Tokens) -> bool;
}

impl<T, F> InnerCalls for (T, F)
where
    T: FnMut(&Tokens) -> Option<String>,
    F: FnMut(&Tokens) -> bool,
{
    fn text(&mut self, call: &Tokens) -> Option<String> {
        self.0(call)
    }

    fn is_format(&mut self, call: &Tokens) -> bool {
        self.1(call)
    }
}

impl Builtin {
    /// `fresh` as in [`Rules::expand_in`].
    pub fn expand(
        self,
        argument: &Tokens,
        inner: &mut dyn InnerCalls,
        fresh: &mut dyn FnMut(Context) -> Context,
    ) -> Result<Built, ExpandError> {
        let text = match self {
            Self::Value(value) => return Ok(Built::Value(value)),
            Self::Stringify => argument.text().to_string(),
            Self::Concat => {
                let mut whole = String::new();
                for part in Expressions::of(argument) {
                    match text_at(&argument.slice(part?), inner)? {
                        Some(text) => whole.push_str(&text),
                        None => return Ok(Built::Value(BuiltValue::Text)),
                    }
                }
                whole
            }
            Self::FormatArgs | Self::FormatArgsLine => {
                return format::arguments(argument, inner, fresh).map(Built::Tokens);
            }
        };
        let mut made = Writer::default();
        made.word(TokenKind::Literal, &format!("{text:?}"));
        made.mark_context(0, fresh);
        Ok(Built::Tokens(made.finish()))
    }
}

/// The value of a literal, or of a call that makes one, as `concat!` and `format_args!` take it.
fn text_at(tokens: &Tokens, inner: &mut dyn InnerCalls) -> Result<Option<String>, ExpandError> {
    let tokens = without_fragments(tokens);
    let is_call = (0..tokens.len()).any(|at| tokens.whole(at) == "!");
    if is_call {
        return Ok(inner.text(&tokens));
    }
    let text = tokens.text();
    let unparsable = |message: String| ExpandError::Unparsable {
        kind: Fragment::Literal,
        found: text.to_string(),
        message,
    };
    let (sign, digits) = match text.strip_prefix('-') {
        Some(digits) => ("-", digits.trim_start()),
        None => ("", text),
    };
    let literal = syn::parse_str(digits).map_err(|error| unparsable(error.to_string()))?;
    let text = match literal {
        syn::Lit::Str(text) => text.value(),
        syn::Lit::Char(letter) => letter.value().to_string(),
        syn::Lit::Int(number) => number.base10_digits().to_string(),
        syn::Lit::Float(number) => number.base10_digits().to_string(),
        syn::Lit::Bool(value) => value.value.to_string(),
        _ => return Err(unparsable("it is no text".to_string())),
    };
    Ok(Some(format!("{sign}{text}")))
}

/// Without the brackets that earlier calls have put around it.
fn without_fragments(tokens: &Tokens) -> Tokens {
    let mut range = 0..tokens.len();
    while let Some(TokenKind::Open(Bracket::Fragment { .. })) = tokens.kind(range.start)
        && tokens.after_tree(range.start) == range.end
    {
        range = range.start + 1..range.end - 1;
    }
    tokens.slice(range)
}

/// The expressions between commas, by their places in the table.
struct Expressions<'t> {
    tokens: &'t Tokens,
    at: usize,
}

impl<'t> Expressions<'t> {
    fn of(tokens: &'t Tokens) -> Self {
        Self { tokens, at: 0 }
    }
}

impl Iterator for Expressions<'_> {
    type Item = Result<std::ops::Range<usize>, ExpandError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.at >= self.tokens.len() {
            return None;
        }
        let rest = self.tokens.slice(self.at..self.tokens.len());
        let first = &table().by_name["first"].rules;
        let piece = match first_match(first, &rest, StandardCrate::Core.index()) {
            Ok((_, mut bound)) => match bound.swap_remove(0) {
                Bound::One(piece) => piece,
                Bound::Many(_) => unreachable!("`$first` does not repeat"),
            },
            Err(error) => {
                self.at = self.tokens.len();
                return Some(Err(error));
            }
        };
        let found = self.at + piece.tokens.start..self.at + piece.tokens.end;
        self.at = found.end + 1;
        Some(Ok(found))
    }
}

/// An expression as one thing, so that another macro takes it whole.
fn copy_expression(made: &mut Writer, tokens: &Tokens, range: std::ops::Range<usize>) {
    match tokens.fragment_kind(range.start) {
        Some(_) if tokens.after_tree(range.start) == range.end => made.copy(tokens, range, None),
        // In brackets it means the same wherever it stands.
        _ => made.fragment(tokens, range, Fragment::Expr, Mark::Parens),
    }
}

#[cfg(test)]
mod tests;
