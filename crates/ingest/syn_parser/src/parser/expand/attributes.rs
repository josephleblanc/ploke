//! Attributes that are macros: `#[tokio::main]`. Such a macro gets the item and makes others in its place, which only
//! running it would tell. So the graph has the item as it is written, and the call with what its name means.
//!
//! An attribute that is none of rustc can also belong to a macro. rustc refuses any other one, so one whose name
//! means nothing here is such a word:
//!
//! - `#[serde(..)]` belongs to a derive on the same item, which lists it.
//! - `#[case(1)]` after `#[rstest]`, and `#[getter]` in an impl with `#[pymethods]`: the attribute macro before it or
//!   around it takes it away.

use std::collections::{HashMap, HashSet};

use rayon::prelude::*;

use super::names::Meant;
use super::{Builds, Elsewhere, Expansion, Home, Module, NameKind, Question};
use crate::parser::bodies::DefnScope;
use crate::parser::graph::CodeGraph;
use crate::parser::nodes::{
    AnyNodeId, AttributeInputId, AttributeState, CallGap, CallOutcome, DeriveInputId, MacroCall,
};
use crate::parser::visitor::{OpenFile, state_of_standard};

/// An attribute that can be a macro.
#[derive(Debug)]
pub(crate) struct AttributeCall {
    /// Its place in `CodeGraph::macro_calls`.
    pub(crate) index: usize,
    /// The crate that `$crate` means, if the path starts with it.
    pub(crate) home: Option<Home>,
    /// The items around the one that has the attribute.
    pub(crate) scopes: Vec<DefnScope>,
    pub(crate) builds: Builds,
}

/// Attributes that are no macro of a package, by their place in `CodeGraph::macro_calls`, and what they are.
pub(crate) type NoMacros = HashMap<usize, AttributeState>;

/// The attributes that the derives on each item read.
#[derive(Default)]
pub(super) struct Helpers(HashMap<AnyNodeId, Vec<String>>);

impl Helpers {
    pub(super) fn add(&mut self, on: AttributeInputId, names: &[String]) {
        let known = self.0.entry(on.into()).or_default();
        known.extend_from_slice(names);
    }

    pub(super) fn extend(&mut self, others: Self) {
        for (on, names) in others.0 {
            self.0.entry(on).or_default().extend(names);
        }
    }

    /// Marks what the derives of a type read on its fields and variants.
    pub(super) fn mark_parts(&self, graph: &mut CodeGraph) {
        if self.0.is_empty() {
            return;
        }
        graph.for_each_attributes(|part, item, attributes| {
            for attribute in attributes.iter_mut().filter(|_| part != item) {
                let is_unknown = attribute.state == AttributeState::Unknown;
                if is_unknown && self.has(item, std::slice::from_ref(&attribute.name)) {
                    attribute.state = AttributeState::Helper;
                }
            }
        });
    }

    fn has(&self, on: AnyNodeId, path: &[String]) -> bool {
        let ([name], Some(names)) = (path, self.0.get(&on)) else {
            return false;
        };
        names
            .iter()
            .any(|known| known == name.trim_start_matches("r#"))
    }
}

/// What the name of an attribute means.
enum Verdict {
    /// It is no macro of a package.
    Known(AttributeState),
    /// With [`MacroCall::is_compared`](crate::parser::nodes::MacroCall::is_compared).
    Macro(CallGap, bool),
    /// `Some`: a package that is not read may have it.
    Nothing(Option<CallGap>),
}

/// The items with a derive whose attributes are not known, since its package cannot be read.
fn unread_derives(calls: &[MacroCall]) -> HashSet<AnyNodeId> {
    let unread = calls.iter().filter_map(|call| {
        let on = call.place.derives_on()?;
        let is_unread = match &call.outcome {
            CallOutcome::Gap(CallGap::Procedural { .. }) => false,
            // A built-in one, unless the list of derives itself could not be read. No macro is asked if it is on
            // something else than a type.
            CallOutcome::Gap(CallGap::Derive(_)) => {
                call.path == ["derive"] && DeriveInputId::try_from(AnyNodeId::from(on)).is_ok()
            }
            CallOutcome::Gap(_) => true,
            _ => false,
        };
        is_unread.then(|| on.into())
    });
    unread.collect()
}

impl Expansion<'_> {
    /// Looks up what each attribute means, once all names are known. Gives those that are no macros, by file, and what they are instead.
    pub(super) fn resolve_attributes(
        &mut self,
        open: &mut [OpenFile],
        helpers: &[Helpers],
    ) -> Vec<NoMacros> {
        let mut by_file: Vec<Vec<(Question, AttributeCall)>> =
            open.iter().map(|_| Vec::new()).collect();
        for walk in &mut self.walks {
            let calls = &open[walk.file].state.code_graph.macro_calls;
            let asked = walk.attributes.drain(..).map(|(module, call)| {
                let question = question_of(module, &call, &calls[call.index]);
                (question, call)
            });
            by_file[walk.file].extend(asked);
        }
        // The same few names stand on many items.
        let questions: HashSet<_> = by_file.iter().flatten().map(|(asked, _)| asked).collect();
        let questions: Vec<_> = questions.into_iter().cloned().collect();
        self.read_for(&questions);
        let found = questions.into_par_iter().map(|question| {
            let found = self.meaning_at_end(&question);
            (question, found)
        });
        let found: HashMap<_, _> = found.collect();
        let work = open.iter_mut().zip(by_file).zip(helpers);
        let no_macros = work.map(|((file, asked), helpers)| {
            let calls = &file.state.code_graph.macro_calls;
            let verdicts = asked.into_iter().map(|(question, call)| {
                let recorded = &calls[call.index];
                let verdict = match (&found[&question], recorded.place.attribute_on()) {
                    (_, Some(on)) if helpers.has(on.into(), &recorded.path) => {
                        Verdict::Known(AttributeState::Helper)
                    }
                    (Some(Meant::Elsewhere(Elsewhere::Standard(_))), Some(_)) => {
                        Verdict::Known(state_of_standard(&recorded.path))
                    }
                    (Some(Meant::Elsewhere(found)), _) => {
                        Verdict::Macro(found.clone().into(), found.is_compared())
                    }
                    (Some(Meant::Macro { .. } | Meant::BuiltIn(_)), _) => {
                        unreachable!("no `name!` is an attribute")
                    }
                    (None, Some(_))
                        if file.is_standard_attribute(call.index)
                            && (self.names)
                                .before_prelude(self.rules.packages, &question)
                                .is_none() =>
                    {
                        Verdict::Known(state_of_standard(&recorded.path))
                    }
                    (None, _) => {
                        let absent = self.names.fallback(self.rules.packages, &question);
                        Verdict::Nothing(absent.and_then(|absent| match absent {
                            Meant::Elsewhere(absent) => Some(absent.into()),
                            Meant::Macro { .. } | Meant::BuiltIn(_) => None,
                        }))
                    }
                };
                (call, verdict)
            });
            let verdicts: Vec<_> = verdicts.collect();
            let mut no_macros = NoMacros::new();
            let mut gaps = Vec::new();
            // The first macro on each item
            let mut macros: HashMap<AnyNodeId, usize> = HashMap::new();
            for (call, verdict) in &verdicts {
                if let (Verdict::Macro(..), Some(on)) =
                    (verdict, calls[call.index].place.attribute_on())
                {
                    let first = macros.entry(on.into()).or_insert(call.index);
                    *first = call.index.min(*first);
                }
            }
            let unread = unread_derives(calls);
            for (call, verdict) in verdicts {
                let on = calls[call.index].place.attribute_on().map(AnyNodeId::from);
                let has_owner = || {
                    let is_before = |on| macros.get(on).is_some_and(|first| *first < call.index);
                    let mut around = call.scopes.iter().map(|scope| scope.as_any());
                    on.as_ref()
                        .is_some_and(|on| is_before(on) || unread.contains(on))
                        || around.any(|around| macros.contains_key(&around))
                };
                match verdict {
                    Verdict::Known(state) => {
                        no_macros.insert(call.index, state);
                    }
                    Verdict::Macro(gap, is_compared) => {
                        gaps.push((call.index, gap, is_compared));
                    }
                    Verdict::Nothing(Some(gap)) => {
                        gaps.push((call.index, gap, false));
                    }
                    Verdict::Nothing(None) if has_owner() => {
                        no_macros.insert(call.index, AttributeState::Unknown);
                    }
                    Verdict::Nothing(None) => gaps.push((call.index, CallGap::NotFound, false)),
                }
            }
            helpers.mark_parts(&mut file.state.code_graph);
            for (index, gap, is_compared) in gaps {
                file.set_outcome(index, CallOutcome::Gap(gap));
                if is_compared {
                    file.set_compared(index);
                }
            }
            no_macros
        });
        no_macros.collect()
    }
}

fn question_of(module: Module, call: &AttributeCall, recorded: &MacroCall) -> Question {
    Question {
        module,
        path: recorded.path.clone(),
        home: call.home,
        builds: call.builds,
        kind: NameKind::Attribute,
    }
}
