//! Writes what a rule makes of a call.

use crate::error::ExpandError;
use crate::fragment::Fragment;
use crate::matching::Bound;
use crate::rules::{Part, Repeat, Rule, Rules};
use crate::tokens::{Mark, Origin, PackageIndex, Tokens, Writer};

pub(crate) fn transcribe(
    rules: &Rules,
    rule: &Rule,
    argument: &Tokens,
    bound: &[Bound],
    package: PackageIndex,
) -> Result<Tokens, ExpandError> {
    let mut maker = Maker {
        rules,
        rule,
        argument,
        bound,
        package,
        rounds: Vec::new(),
        made: Writer::default(),
    };
    maker.write(&rule.template)?;
    Ok(maker.made.finish())
}

struct Maker<'a> {
    rules: &'a Rules,
    rule: &'a Rule,
    argument: &'a Tokens,
    bound: &'a [Bound],
    package: PackageIndex,
    /// The number of the present round, for each repetition around this place.
    rounds: Vec<usize>,
    made: Writer,
}

impl<'a> Maker<'a> {
    /// What the name stands for in the present round. A name outside of an inner repetition is the
    /// same in each of its rounds.
    fn lookup(&self, name: usize) -> &'a Bound {
        let mut bound = &self.bound[name];
        for round in &self.rounds {
            match bound {
                Bound::Many(list) => bound = &list[*round],
                Bound::One(_) => break,
            }
        }
        bound
    }

    fn write(&mut self, parts: &[Part]) -> Result<(), ExpandError> {
        for (index, part) in parts.iter().enumerate() {
            match part {
                Part::Copy(tokens) => {
                    let definition = &self.rules.tokens;
                    self.made
                        .copy(definition, tokens.clone(), Some(Origin::MADE));
                    if self.rules.calls_own {
                        self.made.mark_own_calls(tokens.len(), self.package);
                    }
                }
                Part::Crate => self.made.package(self.package),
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
                    for round in 0..count {
                        if let Some(separator) = separator.clone().filter(|_| round > 0) {
                            let definition = &self.rules.tokens;
                            self.made.copy(definition, separator, Some(Origin::MADE));
                        }
                        self.rounds.push(round);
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
        for part in parts {
            let found = match part {
                Part::Name(name) => match self.lookup(*name) {
                    Bound::Many(list) => Some(list.len()),
                    Bound::One(_) => None,
                },
                Part::Repeat { parts, .. } => self.count(parts)?,
                Part::Copy(_) | Part::Crate => None,
            };
            match (count, found) {
                (Some(one), Some(other)) if one != other => {
                    return Err(ExpandError::DifferentLengths(one, other));
                }
                (None, found) => count = found,
                _ => {}
            }
        }
        Ok(count)
    }
}
