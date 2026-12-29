//! One call of a macro, from the tokens in it to the tokens of the output.

use std::sync::Arc;

use crate::bridge::parse_tokens;
use crate::error::{ExpandError, ExpandFault, Miss};
use crate::fragment::skip_rest;
use crate::ir::{DeclarativeMacro, Rule, RuleKind, TemplateOp};
use crate::matcher::{Matched, Stop};
use crate::token::{Token, unclosed};
use crate::transcribe::{Bindings, transcribe};

/// How many calls may be in each other, counted from one that stands in a file.
///
/// A call in an expansion takes the depth of [`Expansion::depth`], so a macro that calls itself without end is found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Depth {
    left: usize,
    limit: usize,
}

impl Depth {
    /// `limit` is what `#![recursion_limit = ".."]` of the package says.
    pub fn new(limit: usize) -> Self {
        Self { left: limit, limit }
    }
}

/// The limit of a package that sets none.
impl Default for Depth {
    fn default() -> Self {
        Self::new(128)
    }
}

/// The output of a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expansion {
    tokens: Vec<Token>,
    rule: usize,
    depth: Depth,
}

impl Expansion {
    /// Empty only if the rule makes nothing of this call.
    pub fn tokens(&self) -> &[Token] {
        &self.tokens
    }

    /// The number of the rule that matched.
    pub fn rule(&self) -> usize {
        self.rule
    }

    /// For the calls in this output.
    pub fn depth(&self) -> Depth {
        self.depth
    }
}

/// The rule that matches a call.
struct Chosen<'m, 't> {
    rule: usize,
    template: &'m [TemplateOp],
    bindings: Bindings<'t>,
}

enum Search<'m, 't> {
    Found(Chosen<'m, 't>),
    /// The rule with this number needs `syn`.
    NeedsParser(usize),
}

impl DeclarativeMacro {
    /// Expands `name!(..)`, where `call` is what the outer delimiters hold.
    ///
    /// Does as rustc: the first rule that matches is used, and an error in one ends the call. Only rules for `name!`
    /// are tried, none for attributes and derives.
    pub fn expand(&self, call: &[Token], depth: Depth) -> Result<Expansion, ExpandError> {
        self.expand_or_fault(call, depth)
            .map_err(|fault| ExpandError {
                name: self.name.clone(),
                fault: Box::new(fault),
            })
    }

    fn expand_or_fault(&self, call: &[Token], depth: Depth) -> Result<Expansion, ExpandFault> {
        let Some(left) = depth.left.checked_sub(1) else {
            let limit = depth.limit;
            return Err(ExpandFault::TooDeep { limit });
        };
        if let Some(at) = unclosed(call) {
            let at = call[at].clone();
            return Err(ExpandFault::Unbalanced { at });
        }
        let mut misses = Vec::new();
        // Most calls of macros that go through their tokens one by one need no `syn`, and `syn` needs all tokens.
        let chosen = match self.search(0, &mut misses, call, None)? {
            Search::Found(chosen) => chosen,
            Search::NeedsParser(first) => {
                let found = parse_tokens(call, |stream| {
                    let found = self.search(first, &mut misses, call, Some(stream));
                    skip_rest(stream)?;
                    Ok(found)
                });
                match found.map_err(ExpandFault::Tokens)?? {
                    Search::Found(chosen) => chosen,
                    Search::NeedsParser(_) => unreachable!("it was given"),
                }
            }
        };
        let rule = chosen.rule;
        let tokens = transcribe(chosen.template, &chosen.bindings)
            .map_err(|(at, fault)| ExpandFault::Output { rule, at, fault })?;
        let limit = depth.limit;
        Ok(Expansion {
            tokens,
            rule,
            depth: Depth { left, limit },
        })
    }

    /// Tries the rules from number `first` on.
    fn search<'m, 't>(
        &'m self,
        first: usize,
        misses: &mut Vec<Miss>,
        call: &'t [Token],
        stream: Option<syn::parse::ParseStream<'_>>,
    ) -> Result<Search<'m, 't>, ExpandFault> {
        let place = |at: usize| call.get(at).cloned();
        for (rule, content) in self.rules.iter().enumerate().skip(first) {
            let (matcher, template) = match content {
                Rule::Readable {
                    kind: RuleKind::Bang,
                    matcher,
                    transcriber,
                } => (matcher, transcriber),
                Rule::Readable { .. } => continue,
                Rule::Unreadable(error) => {
                    let error = error.clone();
                    return Err(ExpandFault::Unreadable { rule, error });
                }
            };
            let variables = matcher.variables();
            match matcher.run(call, stream) {
                Ok(Matched::All(bindings)) => {
                    let names = variables.iter().map(|variable| variable.name.clone());
                    let bindings = names.zip(bindings).collect();
                    return Ok(Search::Found(Chosen {
                        rule,
                        template,
                        bindings,
                    }));
                }
                Ok(Matched::Not { at }) => misses.push(Miss {
                    rule,
                    matched: at,
                    at: place(at),
                }),
                Err(Stop::NeedsParser) => return Ok(Search::NeedsParser(rule)),
                Err(Stop::Ambiguous { at }) => {
                    let at = place(at);
                    return Err(ExpandFault::Ambiguous { rule, at });
                }
                Err(Stop::Fragment {
                    variable,
                    at,
                    message,
                }) => {
                    let name = Arc::clone(&variables[variable].name);
                    let (kind, at) = (variables[variable].kind, place(at));
                    return Err(ExpandFault::Fragment {
                        rule,
                        name,
                        kind,
                        at,
                        message,
                    });
                }
            }
        }
        let misses = std::mem::take(misses);
        Err(ExpandFault::NoMatch { misses })
    }
}
