//! Matching a call against the pattern of a rule, as in `rustc_expand/src/mbe/macro_parser.rs`.
//!
//! All ways to read the call go on side by side, one token at a time. Only one of them may reach a fragment, and it
//! must then parse: there is no way back. So the time is linear in the length of the call.

use std::ops::Range;
use std::sync::Arc;

use syn::parse::ParseStream;

use crate::fragment::{NoEnd, Streams, fragment_end};
use crate::ir::{FragmentKind, Lexeme, MatchOp, RepeatCount};
use crate::starts::Start;
use crate::token::{Token, joined_len};

/// The pattern of a rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Matcher {
    ops: Vec<MatchOp>,
    steps: Vec<Step>,
    variables: Vec<Variable>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Variable {
    pub(crate) name: Arc<str>,
    pub(crate) kind: FragmentKind,
}

/// The operations as a flat list, so that a place in the pattern is one number.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    /// A token, or one end of a group.
    Token(Lexeme),
    Fragment {
        variable: usize,
        /// How many repetitions are around it.
        depth: usize,
    },
    /// The start of a repetition.
    Repeat {
        count: RepeatCount,
        after: usize,
        variables: Range<usize>,
        depth: usize,
    },
    /// The end of a repetition whose operations start at `first`.
    Again {
        count: RepeatCount,
        first: usize,
    },
    /// The same for one with a separator.
    Separator {
        separator: Lexeme,
        first: usize,
    },
    End,
}

/// What a variable has matched.
#[derive(Debug)]
pub(crate) enum Binding<'t> {
    Fragment(FragmentKind, &'t [Token]),
    Repeat(Vec<Binding<'t>>),
}

pub(crate) enum Matched<'t> {
    /// One for each variable.
    All(Vec<Binding<'t>>),
    /// No way went on at this token.
    Not { at: usize },
}

/// Why the call ends here, and no later rule is tried.
pub(crate) enum Stop {
    /// Not an end: `syn` is needed, and was not given.
    NeedsParser,
    Ambiguous {
        at: usize,
    },
    Fragment {
        variable: usize,
        at: usize,
        message: String,
    },
}

/// One of the ways to read the call.
#[derive(Clone, Copy)]
struct Way {
    step: usize,
    /// The last thing it did, as a number in [`Trail`].
    last: Option<usize>,
}

/// What all ways did. Each entry knows the one before it, so ways share what they have in common.
struct Trail(Vec<(Option<usize>, Event)>);

#[derive(Clone)]
enum Event {
    /// A repetition starts, for the step with this number.
    Repeat(usize),
    /// A fragment, for the step with this number.
    Bound(usize, Range<usize>),
}

impl Trail {
    fn add(&mut self, way: Way, event: Event) -> Way {
        self.0.push((way.last, event));
        Way {
            step: way.step + 1,
            last: Some(self.0.len() - 1),
        }
    }

    /// From the first to the last.
    fn events(&self, way: Way) -> Vec<Event> {
        let entry = |at: &usize| self.0[*at].0;
        let numbers = std::iter::successors(way.last, entry);
        let mut events: Vec<_> = numbers.map(|at| self.0[at].1.clone()).collect();
        events.reverse();
        events
    }
}

impl Matcher {
    pub(crate) fn new(ops: Vec<MatchOp>) -> Self {
        let mut matcher = Self {
            ops: Vec::new(),
            steps: Vec::new(),
            variables: Vec::new(),
        };
        matcher.flatten(&ops, 0);
        matcher.steps.push(Step::End);
        matcher.ops = ops;
        matcher
    }

    pub fn ops(&self) -> &[MatchOp] {
        &self.ops
    }

    pub(crate) fn variables(&self) -> &[Variable] {
        &self.variables
    }

    fn flatten(&mut self, ops: &[MatchOp], depth: usize) {
        for op in ops {
            match op {
                MatchOp::Token(lexeme) => self.steps.push(Step::Token(lexeme.clone())),
                MatchOp::Group(group) => {
                    let end = |token: &Token| Step::Token(Lexeme(vec![token.clone()]));
                    self.steps.push(end(&group.open));
                    self.flatten(&group.ops, depth);
                    self.steps.push(end(&group.close));
                }
                MatchOp::Fragment { name, kind, .. } => {
                    let variable = self.variables.len();
                    let (name, kind) = (name.clone(), *kind);
                    self.variables.push(Variable { name, kind });
                    self.steps.push(Step::Fragment { variable, depth });
                }
                MatchOp::Repeat(repeat) => {
                    let start = self.steps.len();
                    // It takes the place of the real one, which needs to know the end.
                    self.steps.push(Step::End);
                    let variables = self.variables.len();
                    self.flatten(&repeat.ops, depth + 1);
                    let (count, first) = (repeat.count, start + 1);
                    self.steps.push(match &repeat.separator {
                        Some(separator) => Step::Separator {
                            separator: separator.clone(),
                            first,
                        },
                        None => Step::Again { count, first },
                    });
                    self.steps[start] = Step::Repeat {
                        count,
                        after: self.steps.len(),
                        variables: variables..self.variables.len(),
                        depth,
                    };
                }
            }
        }
    }

    /// Matches all of `tokens`, whose groups must be closed. `call` is the same tokens for `syn`.
    pub(crate) fn run<'t>(
        &self,
        tokens: &'t [Token],
        call: Option<ParseStream<'_>>,
    ) -> Result<Matched<'t>, Stop> {
        let mut streams = None;
        let mut trail = Trail(Vec::new());
        let mut at = 0;
        let mut ways = Vec::new();
        // Those that wait for the token after this one.
        let mut later = vec![Way {
            step: 0,
            last: None,
        }];
        loop {
            std::mem::swap(&mut ways, &mut later);
            let len = tokens.get(at).map_or(0, |_| joined_len(tokens, at));
            let lexeme = &tokens[at..at + len];
            let is = |wanted: &Lexeme| {
                let wanted = wanted.tokens();
                let mut pairs = wanted.iter().zip(lexeme);
                wanted.len() == len && pairs.all(|(one, two)| one.same_text(two))
            };
            // At the end, or at a fragment that can start here.
            let mut arrived: Option<Way> = None;
            while let Some(way) = ways.pop() {
                let on = |step: usize| Way { step, ..way };
                let arrives = match &self.steps[way.step] {
                    Step::Token(wanted) => {
                        if is(wanted) {
                            later.push(on(way.step + 1));
                        }
                        false
                    }
                    Step::Repeat { count, after, .. } => {
                        let inside = trail.add(way, Event::Repeat(way.step));
                        if *count != RepeatCount::OneOrMore {
                            ways.push(Way {
                                step: *after,
                                ..inside
                            });
                        }
                        ways.push(inside);
                        false
                    }
                    Step::Again { count, first } => {
                        ways.push(on(way.step + 1));
                        if *count != RepeatCount::ZeroOrOne {
                            ways.push(on(*first));
                        }
                        false
                    }
                    Step::Separator { separator, first } => {
                        ways.push(on(way.step + 1));
                        if is(separator) {
                            later.push(on(*first));
                        }
                        false
                    }
                    Step::Fragment { variable, .. } => {
                        Start::of(&tokens[at..]).begins(self.variables[*variable].kind)
                    }
                    Step::End => at == tokens.len(),
                };
                if arrives && arrived.replace(way).is_some() {
                    return Err(Stop::Ambiguous { at });
                }
            }
            let Some(way) = arrived else {
                if later.is_empty() {
                    return Ok(Matched::Not { at });
                }
                at += len;
                continue;
            };
            if !later.is_empty() {
                return Err(Stop::Ambiguous { at });
            }
            let Step::Fragment { variable, .. } = self.steps[way.step] else {
                return Ok(Matched::All(self.bindings(tokens, trail.events(way))));
            };
            if streams.is_none() {
                streams = call.map(Streams::new);
            }
            let kind = self.variables[variable].kind;
            let end = fragment_end(kind, tokens, at, streams.as_mut()).map_err(|no| match no {
                NoEnd::NeedsParser => Stop::NeedsParser,
                NoEnd::Wrong { at, message } => Stop::Fragment {
                    variable,
                    at,
                    message,
                },
            })?;
            later.push(trail.add(way, Event::Bound(way.step, at..end)));
            at = end;
        }
    }

    fn bindings<'t>(&self, tokens: &'t [Token], events: Vec<Event>) -> Vec<Binding<'t>> {
        let mut found: Vec<Option<Binding>> = self.variables.iter().map(|_| None).collect();
        for event in events {
            match event {
                Event::Repeat(step) => {
                    if let Step::Repeat {
                        variables, depth, ..
                    } = &self.steps[step]
                    {
                        for slot in &mut found[variables.clone()] {
                            put(slot, *depth, Binding::Repeat(Vec::new()));
                        }
                    }
                }
                Event::Bound(step, range) => {
                    if let Step::Fragment { variable, depth } = self.steps[step] {
                        let kind = self.variables[variable].kind;
                        let binding = Binding::Fragment(kind, &tokens[range]);
                        put(&mut found[variable], depth, binding);
                    }
                }
            }
        }
        let bound = found.into_iter();
        bound
            .map(|slot| slot.expect("a way to the end passes all variables or repetitions of them"))
            .collect()
    }
}

/// Adds to the last list that is `depth` lists deep.
fn put<'t>(slot: &mut Option<Binding<'t>>, depth: usize, binding: Binding<'t>) {
    let Some(mut list) = slot.as_mut().filter(|_| depth > 0) else {
        *slot = Some(binding);
        return;
    };
    for _ in 1..depth {
        list = match list {
            Binding::Repeat(inner) => inner.last_mut().expect("the outer repetition has started"),
            Binding::Fragment(..) => unreachable!("a variable has one depth"),
        };
    }
    match list {
        Binding::Repeat(inner) => inner.push(binding),
        Binding::Fragment(..) => unreachable!("a variable has one depth"),
    }
}
