//! The definition of a macro, made ready for calls.

use std::ops::Range;

use crate::error::{DefinitionError, ExpandError};
use crate::expression::Expression;
use crate::follow::Follow;
use crate::fragment::{Edition, Fragment};
use crate::matching::first_match;
use crate::tokens::{Bracket, Context, PackageIndex, TokenKind, Tokens};
use crate::transcribe::transcribe;

/// The rustc that the code is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toolchain {
    Stable,
    /// With `${count(..)}` and the like, `$$`, `$g:guard`, and rules for attributes and derives.
    Nightly,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    MacroRules,
    Item,
}

/// A `macro_rules!` definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rules {
    pub(crate) tokens: Tokens,
    pub(crate) edition: Edition,
    pub(crate) rules: Vec<Rule>,
    pub(crate) calls_own: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rule {
    pub matcher: Vec<Step>,
    pub names: Vec<Name>,
    pub template: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Name {
    pub text: String,
    pub kind: Fragment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Repeat {
    ZeroOrMore,
    OneOrMore,
    ZeroOrOne,
}

/// One place of a matcher. All places stand in one list, as in rustc, so that every way to read a
/// call can be followed at the same time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    /// This token of the definition.
    Token(usize),
    /// `$crate`
    Crate,
    /// The start of a repetition. `names` are bound in it, `depth` repetitions are around it.
    Start {
        repeat: Repeat,
        names: Range<usize>,
        depth: usize,
        after: usize,
    },
    /// The end of a repetition without a separator.
    Again {
        repeat: Repeat,
        first: usize,
    },
    /// After one round: this separator of the definition, or the end.
    Separator(usize),
    /// After the separator.
    AfterSeparator {
        first: usize,
    },
    Fragment {
        name: usize,
        depth: usize,
    },
}

/// One part of what a rule makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Part {
    /// Tokens of the definition.
    Copy(Range<usize>),
    Name(usize),
    /// `$crate`
    Crate,
    /// `${..}`
    Expression(Expression),
    Repeat {
        parts: Vec<Part>,
        separator: Option<Range<usize>>,
        repeat: Repeat,
    },
}

impl Rules {
    /// `tokens` is what stands in the brackets of `macro_rules! name { .. }`. Reads what the stable rustc reads.
    pub fn new(tokens: Tokens, edition: Edition) -> Result<Self, DefinitionError> {
        Self::for_toolchain(tokens, edition, Toolchain::Stable)
    }

    pub fn for_toolchain(
        tokens: Tokens,
        edition: Edition,
        toolchain: Toolchain,
    ) -> Result<Self, DefinitionError> {
        Self::read(tokens, edition, toolchain, Form::MacroRules)
    }

    /// Those of `macro name(..) { .. }`: the matcher and the body in brackets. Or of `macro name { .. }`: what stands in
    /// the brackets. Only the nightly rustc has these. A name in the body means what it means where the macro is
    /// defined; the result does not tell it from one of the call.
    pub fn of_item(tokens: Tokens, edition: Edition) -> Result<Self, DefinitionError> {
        Self::read(tokens, edition, Toolchain::Nightly, Form::Item)
    }

    fn read(
        tokens: Tokens,
        edition: Edition,
        toolchain: Toolchain,
        form: Form,
    ) -> Result<Self, DefinitionError> {
        let mut rules = Vec::new();
        let mut at = 0;
        if tokens.is_empty() {
            let (expected, found) = ("a rule", "the end".to_string());
            return Err(DefinitionError::Expected { expected, found });
        }
        while at < tokens.len() {
            let reader = Reader {
                tokens: &tokens,
                edition,
                toolchain,
            };
            // A rule for `#[name]` or `#[derive(name)]`, which only the nightly rustc has. No call means it.
            let is_unsafe = reader.is(at, "unsafe", tokens.len());
            let word = at + usize::from(is_unsafe);
            let is_other = match tokens.get(word).map_or("", |_| tokens.whole(word)) {
                "attr" => true,
                "derive" => !is_unsafe,
                _ => false,
            };
            if is_other {
                reader.needs_nightly(&format!("a rule `{}`", tokens.whole(word)))?;
                at = reader.brackets(word + 1, "`(`")?.end + 1;
            }
            let matcher = reader.brackets(at, "a matcher in brackets")?;
            at = matcher.end + 1;
            let is_only = form == Form::Item
                && rules.is_empty()
                && matches!(tokens.kind(at), Some(TokenKind::Open(_)))
                && tokens.after_tree(at) == tokens.len();
            if !is_only {
                if at >= tokens.len() || tokens.whole(at) != "=>" {
                    return Err(reader.expected(at, "`=>`"));
                }
                at += 2;
            }
            let template = reader.brackets(at, "the body of a rule in brackets")?;
            at = template.end + 1;
            if at < tokens.len() {
                let (separator, expected) = match form {
                    Form::MacroRules => (";", "`;` between two rules"),
                    Form::Item => (",", "`,` between two rules"),
                };
                if tokens.whole(at) != separator {
                    return Err(reader.expected(at, expected));
                }
                at += 1;
            }
            let mut rule = Rule {
                matcher: Vec::new(),
                names: Vec::new(),
                template: Vec::new(),
            };
            reader.read_matcher(matcher, 0, &mut rule)?;
            let follow = Follow {
                tokens: &tokens,
                edition,
                rule: &rule,
            };
            follow.check()?;
            rule.template = reader.read_template(template, &rule.names)?;
            if !is_other {
                rules.push(rule);
            }
        }
        Ok(Self {
            tokens,
            edition,
            rules,
            calls_own: false,
        })
    }

    /// For `#[macro_export(local_inner_macros)]`: a call `name!` that stands in the definition means
    /// `$crate::name!`. One in the argument of the call does not.
    pub fn with_own_calls(self) -> Self {
        Self {
            calls_own: true,
            ..self
        }
    }

    pub fn len(&self) -> usize {
        self.rules.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// What a call makes. `argument` is what stands in the brackets of the call, `package` the crate that
    /// `$crate` means. One definition can be in several crates: a file of the library and a program is.
    pub fn expand(&self, argument: &Tokens, package: PackageIndex) -> Result<Tokens, ExpandError> {
        let (rule, matches) = first_match(self, argument, package)?;
        transcribe(self, rule, argument, &matches, package, None)
    }

    /// The same, and tells the words of the macro from those of the call. `fresh` gives the context of a word that stands in
    /// the definition. It is asked with the context that the word has there.
    pub fn expand_in(
        &self,
        argument: &Tokens,
        package: PackageIndex,
        fresh: &mut dyn FnMut(Context) -> Context,
    ) -> Result<Tokens, ExpandError> {
        let (rule, matches) = first_match(self, argument, package)?;
        transcribe(self, rule, argument, &matches, package, Some(fresh))
    }
}

struct Reader<'a> {
    tokens: &'a Tokens,
    edition: Edition,
    toolchain: Toolchain,
}

impl Reader<'_> {
    fn needs_nightly(&self, syntax: &str) -> Result<(), DefinitionError> {
        match self.toolchain {
            Toolchain::Stable => Err(DefinitionError::Unstable(syntax.to_string())),
            Toolchain::Nightly => Ok(()),
        }
    }

    fn expected(&self, at: usize, expected: &'static str) -> DefinitionError {
        let is_token = at < self.tokens.len();
        let found = if is_token {
            self.tokens.whole(at).to_string()
        } else {
            "the end".to_string()
        };
        DefinitionError::Expected { expected, found }
    }

    fn is(&self, at: usize, text: &str, end: usize) -> bool {
        at < end && self.tokens.whole(at) == text
    }

    fn is_name(&self, at: usize, end: usize) -> bool {
        at < end && self.tokens.is_name(at)
    }

    /// The tokens in the brackets that start here.
    fn brackets(&self, at: usize, expected: &'static str) -> Result<Range<usize>, DefinitionError> {
        match self.tokens.kind(at) {
            Some(TokenKind::Open(_)) => Ok(at + 1..self.tokens.after_tree(at) - 1),
            _ => Err(self.expected(at, expected)),
        }
    }

    /// A comment `/// text` stands at one place, and `#[doc = "text"]` at several. What a macro or `include!`
    /// makes has no place, so the form counts too: `Tokens` has a comment as `#[doc = r"text"]`.
    fn is_doc_comment(&self, at: usize, end: usize) -> bool {
        let origin = |at: usize| self.tokens.get(at).map(|token| token.origin);
        let doc = at + 2 + usize::from(self.is(at + 1, "!", end));
        self.is(at, "#", end)
            && origin(at) == origin(at + 1)
            && self.is(doc, "doc", end)
            && self.is(doc + 1, "=", end)
            && self.tokens.kind(doc + 2) == Some(TokenKind::Literal)
            && self.tokens.text_of(doc + 2).starts_with('r')
    }

    /// Whether these steps can be taken without a token. The same rule as in rustc.
    fn can_be_nothing(&self, rule: &Rule, mut step: usize) -> bool {
        while let Some(found) = rule.matcher.get(step) {
            step = match found {
                Step::Fragment { name, .. } if rule.names[*name].kind == Fragment::Vis => step + 1,
                Step::Start { repeat, after, .. } if *repeat != Repeat::OneOrMore => *after,
                _ => return false,
            };
        }
        true
    }

    fn read_matcher(
        &self,
        Range { start: mut at, end }: Range<usize>,
        depth: usize,
        rule: &mut Rule,
    ) -> Result<(), DefinitionError> {
        while at < end {
            if self.is_doc_comment(at, end) {
                // rustc skips them in a matcher
                let is_inner = self.is(at + 1, "!", end);
                at = self.tokens.after_tree(at + 1 + usize::from(is_inner));
            } else if let Some(TokenKind::Open(_)) = self.tokens.kind(at) {
                let inside = self.brackets(at, "brackets")?;
                rule.matcher.push(Step::Token(at));
                at = inside.end;
                self.read_matcher(inside, depth, rule)?;
                rule.matcher.push(Step::Token(at));
                at += 1;
            } else if self.is(at, "$", end) && self.tokens.is_bracket(at + 1, Bracket::Paren) {
                let (inside, separator, repeat, after) = self.repetition(at, end)?;
                let start = rule.matcher.len();
                let first_name = rule.names.len();
                rule.matcher.push(Step::Token(at));
                self.read_matcher(inside, depth + 1, rule)?;
                let first = start + 1;
                if separator.is_none() && self.can_be_nothing(rule, first) {
                    return Err(DefinitionError::RepeatsNothing);
                }
                match separator {
                    Some(separator) => {
                        rule.matcher.push(Step::Separator(separator.start));
                        rule.matcher.push(Step::AfterSeparator { first });
                    }
                    None => rule.matcher.push(Step::Again { repeat, first }),
                }
                rule.matcher[start] = Step::Start {
                    repeat,
                    names: first_name..rule.names.len(),
                    depth,
                    after: rule.matcher.len(),
                };
                at = after;
            } else if self.is(at, "$", end) && self.is_name(at + 1, end) {
                if self.is(at + 1, "crate", end) {
                    rule.matcher.push(Step::Crate);
                    at += 2;
                    continue;
                }
                let name = self.tokens.whole(at + 1).to_string();
                let is_bound = self.is(at + 2, ":", end) && self.is_name(at + 3, end);
                let kind = if is_bound {
                    self.tokens.whole(at + 3)
                } else {
                    ""
                };
                let Some(fragment) = Fragment::named(kind, self.edition) else {
                    let kind = kind.to_string();
                    return Err(DefinitionError::NoSuchFragment { name, kind });
                };
                if fragment == Fragment::Guard {
                    self.needs_nightly(&format!("`${name}:guard`"))?;
                }
                if rule.names.iter().any(|bound| bound.text == name) {
                    return Err(DefinitionError::BoundTwice { name });
                }
                let place = rule.names.len();
                rule.matcher.push(Step::Fragment { name: place, depth });
                rule.names.push(Name {
                    text: name,
                    kind: fragment,
                });
                at += 4;
            } else if self.is(at, "$", end) && at + 1 < end {
                return Err(self.unsupported(at, end));
            } else {
                rule.matcher.push(Step::Token(at));
                at += self.tokens.width(at);
            }
        }
        Ok(())
    }

    fn unsupported(&self, at: usize, end: usize) -> DefinitionError {
        DefinitionError::Unsupported(self.shown(at, end))
    }

    /// The `$` here with the token or the brackets after it.
    fn shown(&self, at: usize, end: usize) -> String {
        let after = at + 1..end;
        let after = match after
            .clone()
            .next()
            .map(|next| self.tokens.after_tree(next))
        {
            Some(tree) => &self.tokens.text()[self.tokens.bytes(after.start..tree)],
            None => "",
        };
        format!("${after}")
    }

    /// `$( .. ) separator *`: what is inside, the separator, the operator, and the place after it.
    #[allow(clippy::type_complexity)]
    fn repetition(
        &self,
        at: usize,
        end: usize,
    ) -> Result<(Range<usize>, Option<Range<usize>>, Repeat, usize), DefinitionError> {
        let operator = |at: usize| match () {
            _ if self.is(at, "*", end) => Some(Repeat::ZeroOrMore),
            _ if self.is(at, "+", end) => Some(Repeat::OneOrMore),
            _ if self.is(at, "?", end) => Some(Repeat::ZeroOrOne),
            _ => None,
        };
        let inside = self.brackets(at + 1, "`(`")?;
        let next = inside.end + 1;
        if let Some(repeat) = operator(next) {
            return Ok((inside, None, repeat, next + 1));
        }
        let is_bracket = matches!(
            self.tokens.kind(next),
            Some(TokenKind::Open(_) | TokenKind::Close(_)) | None
        );
        if next >= end || is_bracket {
            return Err(self.expected(next, "`*`, `+` or `?`"));
        }
        let separator = next..next + self.tokens.width(next);
        match operator(separator.end) {
            Some(repeat) if repeat != Repeat::ZeroOrOne => {
                let after = separator.end + 1;
                Ok((inside, Some(separator), repeat, after))
            }
            _ => Err(self.expected(separator.end, "`*` or `+` after a separator")),
        }
    }

    fn read_template(
        &self,
        Range { start: mut at, end }: Range<usize>,
        names: &[Name],
    ) -> Result<Vec<Part>, DefinitionError> {
        let mut parts = Vec::new();
        self.read_parts(&mut at, end, names, &mut parts)?;
        Ok(parts)
    }

    fn read_parts(
        &self,
        at: &mut usize,
        end: usize,
        names: &[Name],
        parts: &mut Vec<Part>,
    ) -> Result<(), DefinitionError> {
        // Brackets are copied like other tokens, so this runs through them
        let mut copied = *at;
        let flush = |parts: &mut Vec<Part>, copied: usize, at: usize| {
            if copied < at {
                parts.push(Part::Copy(copied..at));
            }
        };
        while *at < end {
            // A `$` before a closing bracket stands for itself
            let is_last = matches!(self.tokens.kind(*at + 1), None | Some(TokenKind::Close(_)));
            if !self.is(*at, "$", end) || is_last {
                *at += 1;
                continue;
            }
            let part = if self.tokens.is_bracket(*at + 1, Bracket::Paren) {
                let (inside, separator, repeat, after) = self.repetition(*at, end)?;
                flush(parts, copied, *at);
                *at = after;
                Part::Repeat {
                    parts: self.read_template(inside, names)?,
                    separator,
                    repeat,
                }
            } else if self.is(*at + 1, "crate", end) {
                flush(parts, copied, *at);
                *at += 2;
                Part::Crate
            } else if self.is_name(*at + 1, end) {
                let name = self.tokens.whole(*at + 1);
                let bound = names.iter().position(|bound| bound.text == name);
                let Some(bound) = bound else {
                    // A name of a macro that this one defines
                    *at += 2;
                    continue;
                };
                flush(parts, copied, *at);
                *at += 2;
                Part::Name(bound)
            } else if self.is(*at + 1, "$", end) {
                // `$$` is a `$` for the macro that this one defines
                self.needs_nightly("`$$`")?;
                flush(parts, copied, *at);
                *at += 2;
                Part::Copy(*at - 1..*at)
            } else if self.tokens.is_bracket(*at + 1, Bracket::Brace) {
                let inside = self.brackets(*at + 1, "`{`")?;
                let after = inside.end + 1;
                let read = Expression::read(&self.tokens.slice(inside), names);
                let expression = read.ok_or_else(|| self.unsupported(*at, end))?;
                self.needs_nightly(&format!("`{}`", self.shown(*at, end)))?;
                flush(parts, copied, *at);
                *at = after;
                Part::Expression(expression)
            } else {
                return Err(self.unsupported(*at, end));
            };
            parts.push(part);
            copied = *at;
        }
        flush(parts, copied, end);
        Ok(())
    }
}
