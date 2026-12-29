//! Reading the rules of a `macro_rules!`, as rustc does in `rustc_expand/src/mbe/quoted.rs`.

use std::sync::Arc;

use crate::error::{MbeError, RuleError, RuleFault};
use crate::follow::check_follow;
use crate::ir::{
    ConcatPart, DeclarativeMacro, Edition, FragmentKind, Group, Lexeme, MatchOp, MetaExpression,
    Repeat, RepeatCount, Rule, RuleKind, TemplateOp,
};
use crate::matcher::Matcher;
use crate::token::{Bracket, CrateName, Origin, Token, TokenKind, group_len, joined_len};

pub(crate) type Read<T> = Result<T, RuleError>;

impl DeclarativeMacro {
    /// Reads the rules, which are what the outer delimiters of the definition hold. A rule that cannot be read stays
    /// in its place as [`Rule::Unreadable`].
    ///
    /// `edition` and `crate_name` are those of the package that defines the macro.
    pub fn read(
        name: &str,
        body: &[Token],
        edition: Edition,
        crate_name: &CrateName,
    ) -> Result<Self, MbeError> {
        let name: Arc<str> = name.into();
        let Some(last) = body.last() else {
            return Err(MbeError::NoRules { name });
        };
        let mut rules = Vec::new();
        let mut start = 0;
        while start < body.len() {
            let end = rule_end(body, start);
            let mut reader = Reader {
                tokens: &body[start..end],
                at: 0,
                end: body.get(end).unwrap_or(last),
                edition,
                crate_name,
            };
            rules.push(reader.rule().unwrap_or_else(Rule::Unreadable));
            start = end + 1;
        }
        Ok(Self { name, rules })
    }
}

/// The number of the next `;` that is not in a group, or of the end.
fn rule_end(body: &[Token], mut at: usize) -> usize {
    while at < body.len() && !body[at].is_punct(';') {
        // With only one end of a group, the rest is one rule, and reading it gives the error.
        at += group_len(body[at..].iter()).unwrap_or(body.len() - at);
    }
    at
}

/// Reads on through the tokens of a rule, or of a group in it.
struct Reader<'t> {
    tokens: &'t [Token],
    at: usize,
    /// What follows the tokens. An error at their end is reported there.
    end: &'t Token,
    edition: Edition,
    crate_name: &'t CrateName,
}

struct Inside<'t> {
    open: &'t Token,
    reader: Reader<'t>,
}

impl<'t> Reader<'t> {
    fn peek(&self) -> Option<&'t Token> {
        self.tokens.get(self.at)
    }

    fn fault<T>(&self, fault: RuleFault) -> Read<T> {
        fault_at(self.peek().unwrap_or(self.end), fault)
    }

    fn next(&mut self) -> Option<&'t Token> {
        let token = self.peek()?;
        self.at += 1;
        Some(token)
    }

    fn next_punct(&mut self, wanted: char) -> Option<&'t Token> {
        self.peek().filter(|token| token.is_punct(wanted))?;
        self.next()
    }

    fn next_ident(&mut self) -> Option<&'t Arc<str>> {
        let ident = self.peek()?.ident()?;
        self.at += 1;
        Some(ident)
    }

    /// The next token as rustc's lexer sees it, but no delimiter.
    fn next_lexeme(&mut self) -> Option<&'t [Token]> {
        self.peek()
            .filter(|token| !token.opens() && !token.closes())?;
        let start = self.at;
        self.at += joined_len(self.tokens, start);
        Some(&self.tokens[start..self.at])
    }

    fn next_is(&mut self, wanted: &str) -> bool {
        let start = self.at;
        let found = self.next_lexeme().unwrap_or(&[]);
        let same = found.iter().filter_map(Token::kind).map(punct_char);
        let same = same.eq(wanted.chars().map(Some));
        if !same {
            self.at = start;
        }
        same
    }

    /// The group that starts here, or `None` if none does.
    fn next_group(&mut self) -> Read<Option<Inside<'t>>> {
        let Some(open) = self.peek().filter(|token| token.opens()) else {
            return Ok(None);
        };
        let Some(len) = group_len(self.tokens[self.at..].iter()) else {
            return self.fault(RuleFault::Unbalanced);
        };
        let close = self.at + len - 1;
        let reader = Reader {
            tokens: &self.tokens[self.at + 1..close],
            at: 0,
            end: &self.tokens[close],
            edition: self.edition,
            crate_name: self.crate_name,
        };
        self.at = close + 1;
        Ok(Some(Inside { open, reader }))
    }

    /// The group that starts here, if it is one in `()`.
    fn next_round(&mut self) -> Read<Option<Inside<'t>>> {
        match self.peek().and_then(Token::kind) {
            Some(TokenKind::Open(Bracket::Round)) => self.next_group(),
            _ => Ok(None),
        }
    }

    fn rule(&mut self) -> Read<Rule> {
        let mut names = Vec::new();
        let kind = self.rule_kind(&mut names)?;
        let Some(matcher) = self.next_group()? else {
            return self.fault(RuleFault::NoMatcher);
        };
        let matcher = read_matcher(matcher.reader, &mut names)?;
        if !self.next_is("=>") {
            return self.fault(RuleFault::NoArrow);
        }
        let Some(mut transcriber) = self.next_group()? else {
            return self.fault(RuleFault::NoTranscriber);
        };
        let transcriber = transcriber.reader.template()?;
        if self.peek().is_some() {
            return self.fault(RuleFault::NoSemicolon);
        }
        Ok(Rule::Readable {
            kind,
            matcher,
            transcriber,
        })
    }

    fn rule_kind(&mut self, names: &mut Vec<Arc<str>>) -> Read<RuleKind> {
        let start = self.at;
        // `unsafe attr(..)` says how the attribute is written, `#[unsafe(name)]`, not what it does.
        if self
            .peek()
            .and_then(Token::ident)
            .is_some_and(|word| **word == *"unsafe")
        {
            self.at += 1;
        }
        let is_attribute = match self.next_ident().map(|word| &**word) {
            Some("attr") => true,
            Some("derive") if self.at == start + 1 => false,
            _ => {
                self.at = start;
                return Ok(RuleKind::Bang);
            }
        };
        let Some(arguments) = self.next_round()? else {
            return self.fault(RuleFault::NoArguments);
        };
        if is_attribute {
            let arguments = read_matcher(arguments.reader, names)?;
            return Ok(RuleKind::Attribute { arguments });
        }
        match arguments.reader.peek() {
            Some(_) => arguments.reader.fault(RuleFault::DeriveArguments),
            None => Ok(RuleKind::Derive),
        }
    }

    fn matcher(&mut self, names: &mut Vec<Arc<str>>) -> Read<Vec<MatchOp>> {
        let mut ops = Vec::new();
        while let Some(token) = self.peek() {
            if self.skip_comment() {
                continue;
            }
            let op = if let Some(mut inside) = self.next_group()? {
                MatchOp::Group(Group {
                    open: inside.open.clone(),
                    ops: inside.reader.matcher(names)?,
                    close: inside.reader.end.clone(),
                })
            } else if let Some((dollar, at)) = self.next_dollar() {
                self.after_dollar(names, dollar, at)?
            } else if let Some(lexeme) = self.next_lexeme() {
                MatchOp::Token(Lexeme(lexeme.to_vec()))
            } else {
                return fault_at(token, RuleFault::Unbalanced);
            };
            ops.push(op);
        }
        Ok(ops)
    }

    fn after_dollar(
        &mut self,
        names: &mut Vec<Arc<str>>,
        dollar: &Token,
        at: Origin,
    ) -> Read<MatchOp> {
        if self.peek().is_none() {
            return Ok(MatchOp::Token(Lexeme(vec![dollar.clone()])));
        }
        if let Some(mut inside) = self.next_round()? {
            let ops = inside.reader.matcher(names)?;
            let (separator, count) = self.repeat_end()?;
            if separator.is_none() && ops.iter().all(can_be_empty) {
                return fault_at(dollar, RuleFault::EmptyRepeat);
            }
            return Ok(MatchOp::Repeat(Repeat {
                ops,
                separator,
                count,
                at,
            }));
        }
        let Some(ident) = self.next_ident() else {
            return self.fault(RuleFault::LoneDollar);
        };
        if **ident == *"crate" {
            return Ok(MatchOp::Token(Lexeme(vec![self.dollar_crate()])));
        }
        let name = plain_name(ident);
        if !self.next_is(":") {
            return fault_at(dollar, RuleFault::NoKind { name });
        }
        let place = self.peek().unwrap_or(self.end);
        let Some(written) = self.next_ident() else {
            return fault_at(place, RuleFault::NoKind { name });
        };
        let Some(kind) = FragmentKind::from_name(written, self.edition) else {
            let kind = written.clone();
            return fault_at(place, RuleFault::BadKind { name, kind });
        };
        if names.contains(&name) {
            return fault_at(dollar, RuleFault::BoundTwice { name });
        }
        names.push(name.clone());
        let dollar = dollar.clone();
        Ok(MatchOp::Fragment { name, kind, dollar })
    }

    fn template(&mut self) -> Read<Vec<TemplateOp>> {
        let mut ops = Vec::new();
        while let Some(token) = self.peek() {
            let op = if let Some(mut inside) = self.next_group()? {
                TemplateOp::Group(Group {
                    open: inside.open.clone(),
                    ops: inside.reader.template()?,
                    close: inside.reader.end.clone(),
                })
            } else if let Some((dollar, at)) = self.next_dollar() {
                self.after_template_dollar(dollar, at)?
            } else if token.closes() {
                return fault_at(token, RuleFault::Unbalanced);
            } else {
                self.at += 1;
                TemplateOp::Token(token.clone())
            };
            ops.push(op);
        }
        Ok(ops)
    }

    fn after_template_dollar(&mut self, dollar: &Token, at: Origin) -> Read<TemplateOp> {
        let Some(next) = self.peek() else {
            return Ok(TemplateOp::Token(dollar.clone()));
        };
        if let Some(mut inside) = self.next_round()? {
            let ops = inside.reader.template()?;
            let (separator, count) = self.repeat_end()?;
            return Ok(TemplateOp::Repeat(Repeat {
                ops,
                separator,
                count,
                at,
            }));
        }
        if next.kind() == Some(&TokenKind::Open(Bracket::Curly))
            && let Some(mut inside) = self.next_group()?
        {
            let Some(value) = inside.reader.expression()? else {
                return fault_at(next, RuleFault::BadExpression);
            };
            return Ok(TemplateOp::Expression { value, at });
        }
        if let Some(second) = self.next_punct('$') {
            return Ok(TemplateOp::Token(second.clone()));
        }
        match self.next_ident() {
            Some(ident) if **ident == *"crate" => Ok(TemplateOp::Token(self.dollar_crate())),
            Some(ident) => Ok(TemplateOp::Variable {
                name: plain_name(ident),
                written: [dollar.clone(), next.clone()],
                at,
            }),
            None => self.fault(RuleFault::LoneDollar),
        }
    }

    fn dollar_crate(&self) -> Token {
        Token::made_crate(self.crate_name.clone())
    }

    /// A doc comment in a pattern matches nothing at all. The attribute `#[doc = ".."]` is a pattern like others.
    fn skip_comment(&mut self) -> bool {
        let hash = |token: &Token| token.is_punct('#');
        if !self.peek().is_some_and(hash) {
            return false;
        }
        let inner = usize::from(
            self.tokens
                .get(self.at + 1)
                .is_some_and(|token| token.is_punct('!')),
        );
        // `[doc = "text"]`
        let text = self.tokens.get(self.at + inner + 4).and_then(Token::kind);
        let is_comment = matches!(text, Some(TokenKind::DocText(_)));
        if is_comment {
            self.at += inner + 6;
        }
        is_comment
    }

    fn next_dollar(&mut self) -> Option<(&'t Token, Origin)> {
        let dollar = self.next_punct('$')?;
        Some((dollar, dollar.origin()?))
    }

    /// The separator and count after `$(..)`.
    fn repeat_end(&mut self) -> Read<(Option<Lexeme>, RepeatCount)> {
        if let Some(count) = self.next_count() {
            return Ok((None, count));
        }
        let Some(separator) = self.next_lexeme() else {
            return self.fault(RuleFault::NoCount);
        };
        let place = self.peek().unwrap_or(self.end);
        match self.next_count() {
            Some(RepeatCount::ZeroOrOne) => fault_at(place, RuleFault::OptionalSeparator),
            Some(count) => Ok((Some(Lexeme(separator.to_vec())), count)),
            None => self.fault(RuleFault::NoCount),
        }
    }

    fn next_count(&mut self) -> Option<RepeatCount> {
        let counts = [
            ("*", RepeatCount::ZeroOrMore),
            ("+", RepeatCount::OneOrMore),
            ("?", RepeatCount::ZeroOrOne),
        ];
        let found = counts.into_iter().find(|(text, _)| self.next_is(text));
        found.map(|(_, count)| count)
    }

    /// What `${..}` holds, as in `rustc_expand/src/mbe/metavar_expr.rs`. `None` if it has another form.
    fn expression(&mut self) -> Read<Option<MetaExpression>> {
        let Some(function) = self.next_ident() else {
            return Ok(None);
        };
        let Some(mut arguments) = self.next_round()? else {
            return Ok(None);
        };
        let reader = &mut arguments.reader;
        let value = match &**function {
            "count" => reader.next_variable().and_then(|name| {
                let depth = match reader.next_is(",") {
                    true => reader.next_depth()?,
                    false => 0,
                };
                Some(MetaExpression::Count { name, depth })
            }),
            "ignore" => {
                let name = reader.next_variable();
                name.map(|name| MetaExpression::Ignore { name })
            }
            "index" | "len" => {
                let depth = match reader.peek() {
                    Some(_) => reader.next_depth(),
                    None => Some(0),
                };
                depth.map(|depth| match &**function {
                    "index" => MetaExpression::Index { depth },
                    _ => MetaExpression::Len { depth },
                })
            }
            "concat" => reader.next_parts().map(MetaExpression::Concat),
            _ => None,
        };
        let all_read = reader.peek().is_none() && self.peek().is_none();
        Ok(value.filter(|_| all_read))
    }

    fn next_variable(&mut self) -> Option<Arc<str>> {
        self.next_punct('$')?;
        self.next_ident().map(plain_name)
    }

    fn next_depth(&mut self) -> Option<usize> {
        match self.next()?.kind()? {
            TokenKind::Literal(text) => text.parse().ok(),
            _ => None,
        }
    }

    /// At least two parts, with commas between them.
    fn next_parts(&mut self) -> Option<Vec<ConcatPart>> {
        let mut parts = Vec::new();
        loop {
            if self.peek()?.is_punct('$') {
                parts.push(ConcatPart::Variable(self.next_variable()?));
            } else {
                parts.push(match self.next()?.kind()? {
                    TokenKind::Ident(text) if !text.starts_with("r#") => {
                        ConcatPart::Text(text.clone())
                    }
                    TokenKind::Literal(text) => ConcatPart::Text(string_text(text)?.into()),
                    _ => return None,
                });
            }
            if !self.next_is(",") {
                return (parts.len() >= 2).then_some(parts);
            }
        }
    }
}

fn read_matcher(mut reader: Reader<'_>, names: &mut Vec<Arc<str>>) -> Read<Matcher> {
    let ops = reader.matcher(names)?;
    check_follow(&ops)?;
    Ok(Matcher::new(ops))
}

pub(crate) fn fault_at<T>(at: &Token, fault: RuleFault) -> Read<T> {
    let at = at.clone();
    Err(RuleError { at, fault })
}

fn punct_char(kind: &TokenKind) -> Option<char> {
    match kind {
        TokenKind::Punct(char, _) => Some(*char),
        _ => None,
    }
}

/// `$r#type` and `$type` are the same name.
fn plain_name(ident: &Arc<str>) -> Arc<str> {
    match ident.strip_prefix("r#") {
        Some(name) => name.into(),
        None => ident.clone(),
    }
}

/// rustc's test for a repetition that would never end.
fn can_be_empty(op: &MatchOp) -> bool {
    match op {
        MatchOp::Fragment { kind, .. } => *kind == FragmentKind::Vis,
        MatchOp::Repeat(inner) => inner.count != RepeatCount::OneOrMore,
        MatchOp::Token(_) | MatchOp::Group(_) => false,
    }
}

/// What is between the quotes of `".."`, as it is written. `None` for other literals.
pub(crate) fn string_text(literal: &str) -> Option<&str> {
    literal.strip_prefix('"')?.strip_suffix('"')
}
