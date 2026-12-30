//! Writes what a rule makes of a call.

use crate::error::ExpandError;
use crate::expression::Round;
use crate::fragment::Fragment;
use crate::matching::Bound;
use crate::rules::{Part, Repeat, Rule, Rules};
use crate::tokens::{Context, Mark, Origin, PackageIndex, Tokens, Writer};

pub(crate) fn transcribe(
    rules: &Rules,
    rule: &Rule,
    argument: &Tokens,
    bound: &[Bound],
    package: PackageIndex,
    fresh: Option<&mut dyn FnMut(Context) -> Context>,
) -> Result<Tokens, ExpandError> {
    let mut maker = Maker {
        rules,
        rule,
        argument,
        bound,
        package,
        fresh,
        rounds: Vec::new(),
        made: Writer::default(),
    };
    maker.write(&rule.template)?;
    Ok(maker.made.finish())
}

struct Maker<'a, 'f> {
    rules: &'a Rules,
    rule: &'a Rule,
    argument: &'a Tokens,
    bound: &'a [Bound],
    package: PackageIndex,
    /// The context of what the macro itself writes, from the one in the definition.
    fresh: Option<&'f mut dyn FnMut(Context) -> Context>,
    /// The present round of each repetition around this place.
    rounds: Vec<Round>,
    made: Writer,
}

impl<'a> Maker<'a, '_> {
    /// Marks what the macro itself wrote since `first`.
    fn mark_made(&mut self, first: usize) {
        if let Some(fresh) = &mut self.fresh {
            self.made.mark_context(first, *fresh);
        }
    }

    /// What the name stands for in the present round.
    fn lookup(&self, name: usize) -> &'a Bound {
        self.bound[name].in_rounds(&self.rounds)
    }

    fn write(&mut self, parts: &[Part]) -> Result<(), ExpandError> {
        for (index, part) in parts.iter().enumerate() {
            let first = self.made.len();
            match part {
                Part::Copy(tokens) => {
                    let definition = &self.rules.tokens;
                    self.made
                        .copy(definition, tokens.clone(), Some(Origin::MADE));
                    if self.rules.calls_own {
                        self.made.mark_own_calls(tokens.len(), self.package);
                    }
                    self.mark_made(first);
                }
                Part::Crate => {
                    self.made.package(self.package);
                    self.mark_made(first);
                }
                Part::Expression(expression) => {
                    let names = &self.rule.names;
                    let made = expression.token(names, self.bound, &self.rounds, self.argument)?;
                    if let Some((kind, text)) = made {
                        self.made.word(kind, &text);
                        self.mark_made(first);
                    }
                }
                Part::Name(name) => {
                    let Bound::One(piece) = self.lookup(*name) else {
                        let name = self.rule.names[*name].text.clone();
                        return Err(ExpandError::StillRepeats { name });
                    };
                    let tokens = piece.tokens.clone();
                    // In `1 as $t << 2`, `<` would go on with a type that has a name
                    let is_before_less = match parts.get(index + 1) {
                        Some(Part::Copy(next)) => {
                            self.rules.tokens.whole(next.start).starts_with('<')
                        }
                        _ => false,
                    };
                    let mark = match piece.kind {
                        Fragment::Ty if is_before_less => Mark::Parens,
                        _ => piece.mark,
                    };
                    let is_one = mark == piece.mark
                        && !tokens.is_empty()
                        && self.argument.fragment_kind(tokens.start) == Some(piece.kind)
                        && self.argument.after_tree(tokens.start) == tokens.end;
                    if piece.kind.is_transparent() || is_one {
                        self.made.copy(self.argument, tokens, None);
                    } else {
                        self.made.fragment(self.argument, tokens, piece.kind, mark);
                    }
                }
                Part::Repeat {
                    parts,
                    separator,
                    repeat,
                } => {
                    let count = self.count(parts)?.ok_or(ExpandError::NothingRepeats)?;
                    if count == 0 && *repeat == Repeat::OneOrMore {
                        return Err(ExpandError::EmptyRepetition);
                    }
                    for index in 0..count {
                        if let Some(separator) = separator.clone().filter(|_| index > 0) {
                            let definition = &self.rules.tokens;
                            let first = self.made.len();
                            self.made.copy(definition, separator, Some(Origin::MADE));
                            self.mark_made(first);
                        }
                        self.rounds.push(Round { index, len: count });
                        self.write(parts)?;
                        self.rounds.pop();
                    }
                }
            }
        }
        Ok(())
    }

    /// How often the names in these parts repeat here, if one of them does.
    fn count(&self, parts: &[Part]) -> Result<Option<usize>, ExpandError> {
        let mut count = None;
        let mut add = |found: Option<usize>| match (count, found) {
            (Some(one), Some(other)) if one != other => {
                Err(ExpandError::DifferentLengths(one, other))
            }
            _ => {
                count = count.or(found);
                Ok(())
            }
        };
        let length = |name: usize| match self.lookup(name) {
            Bound::Many(list) => Some(list.len()),
            Bound::One(_) => None,
        };
        for part in parts {
            match part {
                Part::Name(name) => add(length(*name))?,
                Part::Expression(expression) => {
                    let names = expression.names().into_iter();
                    names.map(length).try_for_each(&mut add)?;
                }
                Part::Repeat { parts, .. } => add(self.count(parts)?)?,
                Part::Copy(_) | Part::Crate => {}
            }
        }
        Ok(count)
    }
}
