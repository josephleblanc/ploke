//! Finds the rule for a call, and what each name stands for.
//!
//! As rustc does it: all ways to read the call are followed together, one token at a time, with no
//! going back. If only a fragment can go on, it is read, and it has to be readable. If two ways need
//! that, or a fragment and a token could go on, the call has no single meaning.

use std::ops::Range;

use syn::parse::{ParseBuffer, ParseStream, Parser};

use crate::error::ExpandError;
use crate::expression::Round;
use crate::fragment::{Fragment, Piece, skip_tree};
use crate::rules::{Repeat, Rule, Rules, Step};
use crate::tokens::{Bracket, Mark, PackageIndex, TokenKind, Tokens};

/// What a name stands for: one piece of the call, or a list for each repetition around it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Bound {
    One(Piece),
    Many(Vec<Bound>),
}

impl Bound {
    /// What it is in these rounds. A name outside of an inner repetition is the same in each of its rounds.
    pub(crate) fn in_rounds(&self, rounds: &[Round]) -> &Self {
        let mut bound = self;
        for round in rounds {
            match bound {
                Self::Many(list) => bound = &list[round.index],
                Self::One(_) => break,
            }
        }
        bound
    }
}

/// One way to read the call so far.
#[derive(Clone, Copy)]
struct Way {
    step: usize,
    /// The last entry of [`Log`] that belongs to it.
    last: Option<usize>,
}

impl Way {
    fn at(self, step: usize) -> Self {
        Self { step, ..self }
    }
}

/// What all ways have bound. Ways that have parted share the entries before, so nothing is copied for a new one:
/// a list of a thousand tokens parts at each of them.
#[derive(Default)]
struct Log(Vec<Entry>);

struct Entry {
    before: Option<usize>,
    name: usize,
    depth: usize,
    bound: Bound,
}

impl Log {
    fn bind(&mut self, way: &mut Way, name: usize, depth: usize, bound: Bound) {
        let before = way.last.replace(self.0.len());
        self.0.push(Entry {
            before,
            name,
            depth,
            bound,
        });
    }

    fn bound_by(mut self, way: Way) -> Vec<Bound> {
        let mut places = Vec::new();
        let mut next = way.last;
        while let Some(place) = next {
            places.push(place);
            next = self.0[place].before;
        }
        let mut all = Vec::new();
        for place in places.into_iter().rev() {
            let Entry {
                name, depth, bound, ..
            } = &mut self.0[place];
            let mut list = &mut all;
            for level in 0..*depth {
                let place = if level == 0 { *name } else { list.len() - 1 };
                let Bound::Many(inner) = &mut list[place] else {
                    unreachable!("a name in a repetition has a list");
                };
                list = inner;
            }
            list.push(std::mem::replace(bound, Bound::Many(Vec::new())));
        }
        all
    }
}

/// Why a rule was not taken.
enum Miss {
    /// The next rule may fit. This one went on to this token.
    NextRule(usize),
    /// No other rule is tried.
    Call(ExpandError),
}

pub(crate) fn first_match<'r>(
    rules: &'r Rules,
    argument: &Tokens,
    package: PackageIndex,
) -> Result<(&'r Rule, Vec<Bound>), ExpandError> {
    let fragments = rules.rules.iter().flat_map(|rule| &rule.names);
    let needs_syn = fragments.map(|name| name.kind).any(|kind| {
        use Fragment::*;
        !matches!(kind, Tt | Ident | Lifetime | Literal | Block | Vis)
    });
    let mut found = None;
    if needs_syn {
        // One buffer for the call, so a list of a thousand expressions is read once
        let stream = argument.stream().map_err(|error| ExpandError::Unparsable {
            kind: Fragment::Tt,
            found: argument.text().to_string(),
            message: error.to_string(),
        })?;
        let read = |input: ParseStream| {
            found = Some(try_rules(rules, argument, package, Some(input)));
            input.parse::<proc_macro2::TokenStream>().map(drop)
        };
        // An error here is only about what was left in the brackets of rules that did not fit
        let _ = read.parse2(stream);
    } else {
        found = Some(try_rules(rules, argument, package, None));
    }
    found.expect("the rules were tried")
}

fn try_rules<'r>(
    rules: &'r Rules,
    argument: &Tokens,
    package: PackageIndex,
    input: Option<ParseStream>,
) -> Result<(&'r Rule, Vec<Bound>), ExpandError> {
    let mut furthest = 0;
    for rule in &rules.rules {
        let run = Run {
            rules,
            rule,
            argument,
            package,
            at: 0,
            log: Log::default(),
            input: input.map(|input| vec![input.fork()]),
        };
        match run.finish() {
            Ok(bound) => return Ok((rule, bound)),
            Err(Miss::NextRule(at)) => furthest = furthest.max(at),
            Err(Miss::Call(error)) => return Err(error),
        }
    }
    Err(ExpandError::NoRule {
        found: found_at(argument, furthest),
    })
}

fn found_at(argument: &Tokens, at: usize) -> String {
    if at < argument.len() {
        argument.whole(at).to_string()
    } else {
        "the end".to_string()
    }
}

struct Run<'a, 'b> {
    rules: &'a Rules,
    rule: &'a Rule,
    argument: &'a Tokens,
    /// What `$crate` of the definition means.
    package: PackageIndex,
    /// The next token of the call.
    at: usize,
    log: Log,
    /// The same place for `syn`, for each open bracket.
    input: Option<Vec<ParseBuffer<'b>>>,
}

impl Run<'_, '_> {
    fn finish(mut self) -> Result<Vec<Bound>, Miss> {
        let mut ways = vec![Way {
            step: 0,
            last: None,
        }];
        loop {
            let mut after_token = Vec::new();
            let mut at_fragment = Vec::new();
            let mut done = Vec::new();
            while let Some(way) = ways.pop() {
                self.follow(
                    way,
                    &mut ways,
                    &mut after_token,
                    &mut at_fragment,
                    &mut done,
                );
            }
            if self.at == self.argument.len() {
                return match done.len() {
                    0 => Err(Miss::NextRule(self.at)),
                    1 => Ok(self.log.bound_by(done[0])),
                    _ => Err(self.two_ways()),
                };
            }
            match (after_token.len(), at_fragment.len()) {
                (0, 0) => return Err(Miss::NextRule(self.at)),
                (_, 0) => {
                    let end = self.at + self.argument.width(self.at);
                    self.step_over(end)?;
                    ways = after_token;
                }
                (0, 1) => {
                    let (mut way, name, depth): (Way, usize, usize) = at_fragment.remove(0);
                    let piece = self.read_fragment(self.rule.names[name].kind)?;
                    self.log.bind(&mut way, name, depth, Bound::One(piece));
                    way.step += 1;
                    ways = vec![way];
                }
                _ => return Err(self.two_ways()),
            }
        }
    }

    fn two_ways(&self) -> Miss {
        Miss::Call(ExpandError::TwoWays {
            found: found_at(self.argument, self.at),
        })
    }

    /// Goes on with one way until it needs the next token.
    fn follow(
        &mut self,
        mut way: Way,
        ways: &mut Vec<Way>,
        after_token: &mut Vec<Way>,
        at_fragment: &mut Vec<(Way, usize, usize)>,
        done: &mut Vec<Way>,
    ) {
        let Some(step) = self.rule.matcher.get(way.step) else {
            if self.at == self.argument.len() {
                done.push(way);
            }
            return;
        };
        match step {
            Step::Token(token) => {
                if self.is_same(*token) {
                    way.step += 1;
                    after_token.push(way);
                }
            }
            Step::Crate => {
                let package = self.package;
                if self.argument.kind(self.at) == Some(TokenKind::Crate(package)) {
                    way.step += 1;
                    after_token.push(way);
                }
            }
            Step::Start {
                repeat,
                names,
                depth,
                after,
            } => {
                for name in names.clone() {
                    let list = Bound::Many(Vec::new());
                    self.log.bind(&mut way, name, *depth, list);
                }
                if *repeat != Repeat::OneOrMore {
                    ways.push(way.at(*after));
                }
                way.step += 1;
                ways.push(way);
            }
            Step::Again { repeat, first } => {
                if *repeat != Repeat::ZeroOrOne {
                    ways.push(way.at(*first));
                }
                way.step += 1;
                ways.push(way);
            }
            Step::Separator(token) => {
                // The step after the next one is behind the repetition
                ways.push(way.at(way.step + 2));
                if self.is_same(*token) {
                    way.step += 1;
                    after_token.push(way);
                }
            }
            Step::AfterSeparator { first } => {
                way.step = *first;
                ways.push(way);
            }
            Step::Fragment { name, depth } => {
                let kind = self.rule.names[*name].kind;
                if kind.may_start(self.argument, self.at, self.rules.edition) {
                    at_fragment.push((way, *name, *depth));
                }
            }
        }
    }

    /// Whether the next token of the call is this one of the definition.
    fn is_same(&self, token: usize) -> bool {
        let (rule, call) = (&self.rules.tokens, self.argument);
        let (Some(expected), Some(found)) = (rule.kind(token), call.kind(self.at)) else {
            return false;
        };
        let is_same_kind = match (expected, found) {
            (TokenKind::Punct { .. }, TokenKind::Punct { .. }) => true,
            _ if rule.is_name(token) => call.is_name(self.at),
            (expected, found) => expected == found,
        };
        is_same_kind && rule.whole(token) == call.whole(self.at)
    }

    fn step_over(&mut self, end: usize) -> Result<(), Miss> {
        while self.at < end {
            self.step_one().map_err(|error| {
                let found = found_at(self.argument, self.at);
                Miss::Call(ExpandError::Unparsable {
                    kind: Fragment::Tt,
                    found,
                    message: error.to_string(),
                })
            })?;
            self.at += 1;
        }
        Ok(())
    }

    /// Moves the input of `syn` over one entry of the table.
    fn step_one(&mut self) -> syn::Result<()> {
        let Some(levels) = &mut self.input else {
            return Ok(());
        };
        let input = levels.last().expect("the call itself is a level");
        match self.argument.kind(self.at) {
            Some(TokenKind::Open(bracket)) => {
                let inside = open(input, bracket)?;
                levels.push(inside);
            }
            Some(TokenKind::Close(_)) => {
                levels.pop();
            }
            Some(TokenKind::Lifetime) => {
                skip_tree(input)?;
                skip_tree(input)?;
            }
            _ => skip_tree(input)?,
        }
        Ok(())
    }

    fn read_fragment(&mut self, kind: Fragment) -> Result<Piece, Miss> {
        let start = self.at;
        if let Some(earlier) = self.argument.fragment_kind(start)
            && kind.refuses(earlier)
        {
            return Err(Miss::Call(ExpandError::Unparsable {
                kind,
                found: found_at(self.argument, start),
                message: format!("an earlier call has read it as {earlier:?}"),
            }));
        }
        if let Some(end) = kind.plain_end(self.argument, start) {
            self.skip_trees(end)?;
            let is_negative = kind == Fragment::Literal && self.argument.whole(start) == "-";
            let mark = if is_negative {
                Mark::Parens
            } else {
                Mark::Nothing
            };
            return Ok(Piece {
                kind,
                tokens: start..end,
                mark,
            });
        }
        let unparsable = |message: String| {
            Miss::Call(ExpandError::Unparsable {
                kind,
                found: found_at(self.argument, start),
                message,
            })
        };
        let level = self.input.as_ref().and_then(|levels| levels.last());
        let Some(input) = level else {
            return Err(unparsable("nothing of this kind starts here".to_string()));
        };
        let behind = input.fork();
        let mark = kind
            .read(input)
            .map_err(|error| unparsable(error.to_string()))?;
        let mut end = start;
        while behind.cursor() != input.cursor() {
            let is_whole = end < self.argument.len() && !behind.is_empty();
            if !is_whole {
                return Err(unparsable("it ends inside an earlier fragment".to_string()));
            }
            let trees = match self.argument.kind(end) {
                Some(TokenKind::Lifetime) => 2,
                _ => 1,
            };
            for _ in 0..trees {
                skip_tree(&behind).map_err(|error| unparsable(error.to_string()))?;
            }
            end = match self.argument.kind(end) {
                Some(TokenKind::Open(_)) => self.argument.after_tree(end),
                _ => end + 1,
            };
        }
        self.at = end;
        let tokens: Range<usize> = start..end;
        Ok(Piece { kind, tokens, mark })
    }

    /// Steps over whole trees, so without going into brackets.
    fn skip_trees(&mut self, end: usize) -> Result<(), Miss> {
        while self.at < end {
            let is_bracket = matches!(self.argument.kind(self.at), Some(TokenKind::Open(_)));
            if !is_bracket {
                self.step_over(self.at + 1)?;
                continue;
            }
            if let Some(level) = self.input.as_ref().and_then(|levels| levels.last()) {
                skip_tree(level).map_err(|error| {
                    Miss::Call(ExpandError::Unparsable {
                        kind: Fragment::Tt,
                        found: found_at(self.argument, self.at),
                        message: error.to_string(),
                    })
                })?;
            }
            self.at = self.argument.after_tree(self.at);
        }
        Ok(())
    }
}

fn open<'b>(input: &ParseBuffer<'b>, bracket: Bracket) -> syn::Result<ParseBuffer<'b>> {
    let inside;
    match bracket {
        Bracket::Paren => drop(syn::parenthesized!(inside in input)),
        Bracket::Square => drop(syn::bracketed!(inside in input)),
        Bracket::Brace => drop(syn::braced!(inside in input)),
        Bracket::Fragment { .. } => unreachable!("no rule can look into a fragment"),
    }
    Ok(inside)
}
