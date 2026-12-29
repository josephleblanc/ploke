//! Making the output of a rule, as in `rustc_expand/src/mbe/transcribe.rs`.

use std::sync::Arc;

use crate::error::OutputFault;
use crate::ir::{ConcatPart, FragmentKind, MetaExpression, RepeatCount, TemplateOp};
use crate::matcher::Binding;
use crate::read::string_text;
use crate::token::{Form, Origin, Token, TokenKind, group_len};

/// What the variables of the rule have matched.
pub(crate) type Bindings<'t> = Vec<(Arc<str>, Binding<'t>)>;

/// The place in the rule of what cannot be made, and why.
pub(crate) type Made<T> = Result<T, (Origin, OutputFault)>;

pub(crate) fn transcribe(template: &[TemplateOp], bindings: &Bindings) -> Made<Vec<Token>> {
    let mut output = Output {
        bindings,
        turns: Vec::new(),
        tokens: Vec::new(),
    };
    output.ops(template)?;
    Ok(output.tokens)
}

struct Output<'b, 't> {
    bindings: &'b Bindings<'t>,
    /// The repetitions around this place, from the outermost.
    turns: Vec<Turn>,
    tokens: Vec<Token>,
}

#[derive(Clone, Copy)]
struct Turn {
    index: usize,
    len: usize,
}

/// How often a repetition runs, and the variable that says so.
type Length = Option<(usize, Arc<str>)>;

impl<'b, 't> Output<'b, 't> {
    fn ops(&mut self, ops: &[TemplateOp]) -> Made<()> {
        for op in ops {
            match op {
                TemplateOp::Token(token) => self.tokens.push(token.clone()),
                TemplateOp::Group(group) => {
                    self.tokens.push(group.open.clone());
                    self.ops(&group.ops)?;
                    self.tokens.push(group.close.clone());
                }
                TemplateOp::Variable { name, written, at } => match self.current(name) {
                    Some(Binding::Fragment(kind, inside)) => self.fragment(*kind, inside),
                    Some(Binding::Repeat(_)) => {
                        let name = name.clone();
                        return Err((*at, OutputFault::StillRepeats { name }));
                    }
                    None => self.tokens.extend_from_slice(written),
                },
                TemplateOp::Repeat(repeat) => {
                    let fail = |fault| (repeat.at, fault);
                    let mut length = None;
                    self.length(&repeat.ops, &mut length).map_err(fail)?;
                    let (len, _) = length.ok_or(fail(OutputFault::NoRepeat))?;
                    if len == 0 && repeat.count == RepeatCount::OneOrMore {
                        return Err(fail(OutputFault::Empty));
                    }
                    for index in 0..len {
                        if let Some(separator) = repeat.separator.as_ref().filter(|_| index > 0) {
                            self.tokens.extend_from_slice(separator.tokens());
                        }
                        self.turns.push(Turn { index, len });
                        self.ops(&repeat.ops)?;
                        self.turns.pop();
                    }
                }
                TemplateOp::Expression { value, at } => {
                    let made = self.expression(value).map_err(|fault| (*at, fault))?;
                    self.tokens.extend(made);
                }
            }
        }
        Ok(())
    }

    fn binding(&self, name: &str) -> Option<&'b Binding<'t>> {
        let mut all = self.bindings.iter();
        all.find(|(other, _)| **other == *name)
            .map(|(_, binding)| binding)
    }

    /// What the variable stands for in this turn of the repetitions around it. One that repeats less deep than it is
    /// used is the same in all inner ones.
    fn current(&self, name: &str) -> Option<&'b Binding<'t>> {
        self.binding(name).map(|binding| self.descend(binding))
    }

    fn descend(&self, mut binding: &'b Binding<'t>) -> &'b Binding<'t> {
        for turn in &self.turns {
            match binding {
                // All variables of a repetition have its length, so this turn exists.
                Binding::Repeat(inner) => binding = &inner[turn.index],
                Binding::Fragment(..) => break,
            }
        }
        binding
    }

    /// As others must see an expression as one part, it goes into an invisible group.
    fn fragment(&mut self, kind: FragmentKind, inside: &[Token]) {
        let is_bare = matches!(
            kind,
            FragmentKind::Tt | FragmentKind::Ident | FragmentKind::Lifetime
        );
        let is_wrapped = inside.first().map(|token| &token.0) == Some(&Form::FragmentStart(kind))
            && group_len(inside.iter()) == Some(inside.len());
        if is_bare || is_wrapped {
            self.tokens.extend_from_slice(inside);
        } else {
            self.tokens.extend(Token::fragment(kind, inside));
        }
    }

    /// `lockstep_iter_size`: all variables that still repeat here must do so equally often.
    fn length(&self, ops: &[TemplateOp], length: &mut Length) -> Result<(), OutputFault> {
        for op in ops {
            match op {
                TemplateOp::Token(_) => {}
                TemplateOp::Variable { name, .. } => self.add_length(name, length)?,
                TemplateOp::Expression { value, .. } => match value {
                    MetaExpression::Count { name, .. } | MetaExpression::Ignore { name } => {
                        self.add_length(name, length)?;
                    }
                    MetaExpression::Concat(parts) => {
                        for part in parts {
                            if let ConcatPart::Variable(name) = part {
                                self.add_length(name, length)?;
                            }
                        }
                    }
                    MetaExpression::Index { .. } | MetaExpression::Len { .. } => {}
                },
                TemplateOp::Group(group) => self.length(&group.ops, length)?,
                TemplateOp::Repeat(repeat) => self.length(&repeat.ops, length)?,
            }
        }
        Ok(())
    }

    fn add_length(&self, name: &Arc<str>, length: &mut Length) -> Result<(), OutputFault> {
        let Some(Binding::Repeat(inner)) = self.current(name) else {
            return Ok(());
        };
        match length {
            Some((len, other)) if *len != inner.len() => Err(OutputFault::Lengths {
                names: [other.clone(), name.clone()],
                lens: [*len, inner.len()],
            }),
            Some(_) => Ok(()),
            None => {
                *length = Some((inner.len(), name.clone()));
                Ok(())
            }
        }
    }

    fn expression(&self, value: &MetaExpression) -> Result<Option<Token>, OutputFault> {
        let known = |name: &Arc<str>| {
            let name = name.clone();
            let binding = self.binding(&name);
            binding.ok_or(OutputFault::NoVariable { name })
        };
        let turn = |depth: usize| {
            let limit = self.turns.len();
            let turn = self.turns.iter().nth_back(depth);
            turn.ok_or(OutputFault::Depth { limit })
        };
        Ok(Some(match value {
            MetaExpression::Ignore { name } => {
                known(name)?;
                return Ok(None);
            }
            MetaExpression::Index { depth } => Token::made_number(turn(*depth)?.index),
            MetaExpression::Len { depth } => Token::made_number(turn(*depth)?.len),
            MetaExpression::Count { name, depth } => {
                let whole = known(name)?;
                let deepest = depth_of(whole).saturating_sub(1 + self.turns.len());
                if *depth > deepest {
                    let limit = deepest + 1;
                    return Err(OutputFault::Depth { limit });
                }
                let current = self.descend(whole);
                if matches!(current, Binding::Fragment(..)) {
                    let name = name.clone();
                    return Err(OutputFault::CountInside { name });
                }
                Token::made_number(count(current, deepest - depth))
            }
            MetaExpression::Concat(parts) => {
                let mut text = String::new();
                for part in parts {
                    match part {
                        ConcatPart::Text(part) => text.push_str(part),
                        ConcatPart::Variable(name) => {
                            let part = self.descend(known(name)?);
                            let name = name.clone();
                            if matches!(part, Binding::Repeat(_)) {
                                return Err(OutputFault::StillRepeats { name });
                            }
                            let part = concat_text(part);
                            text.push_str(part.ok_or(OutputFault::ConcatPart { name })?);
                        }
                    }
                }
                Token::made_ident(&text).ok_or(OutputFault::ConcatName { text })?
            }
        }))
    }
}

/// How many lists are in each other, going by the first of each.
fn depth_of(binding: &Binding) -> usize {
    match binding {
        Binding::Repeat(inner) => 1 + inner.first().map_or(0, depth_of),
        Binding::Fragment(..) => 0,
    }
}

/// How many entries the lists have that are `below` lists deeper.
fn count(binding: &Binding, below: usize) -> usize {
    match binding {
        Binding::Fragment(..) => 1,
        Binding::Repeat(inner) if below == 0 => inner.len(),
        Binding::Repeat(inner) => inner.iter().map(|inner| count(inner, below - 1)).sum(),
    }
}

/// `extract_symbol_from_pnr`: a plain identifier, a string or a whole number without suffix.
fn concat_text<'t>(binding: &Binding<'t>) -> Option<&'t str> {
    let Binding::Fragment(kind, [token]) = binding else {
        return None;
    };
    match (kind, token.kind()?) {
        (FragmentKind::Ident | FragmentKind::Tt, TokenKind::Ident(text)) => {
            (!text.starts_with("r#")).then_some(text)
        }
        (FragmentKind::Tt, TokenKind::Literal(text)) => string_text(text),
        (FragmentKind::Literal, TokenKind::Literal(text)) => {
            let is_whole = text
                .bytes()
                .all(|byte| byte.is_ascii_digit() || byte == b'_');
            string_text(text).or(is_whole.then_some(text))
        }
        _ => None,
    }
}
