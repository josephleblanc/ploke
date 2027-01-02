//! Macro calls in the place of a type.
//!
//! The ID of an impl depends on its types, and the ID of each type on the types in it. So an item with such calls
//! is not visited when its file is opened: it waits in [`super::Entry::Visit`] behind its calls, which are looked up and
//! expanded like all others. Then it is read again and visited once. Its text, places and hashes are those that are written,
//! and only where the visitor meets one of the calls, it takes the type that the call made.
//!
//! The number that tells an impl or a `const _` from equal ones is taken when the file is opened ([`Reserved`]), so
//! waiting changes no ID. If the types change the name of an impl, it gets the ID that it would have with the types
//! written out.
//!
//! The other way was to visit all items at once and to put the types in later. Every type around such a call, the impl
//! and all that is in it would need a new ID, in the nodes and in the relations.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use proc_macro2::{Group, TokenStream, TokenTree};
use quote::ToTokens as _;

use super::{Call, Entry, MadeText, NoMacros, Site, Source, pieces_of};
use crate::parser::bodies::DefnScope;
use crate::parser::nodes::{
    AnyNodeId, CallGap, CallOutcome, CallPlace, MacroCall, MacroCallNodeId, OrdinaryTypeUseId,
    PrimaryNodeId, TypeOwner,
};
use crate::parser::visitor::type_calls::{self, TypeCall};
use crate::parser::visitor::{
    MadePlace, OpenFile, VisitorState, check_type, get_or_create_type, state_of_standard,
    visit_made_items,
};

/// A piece of a text that is visited when the calls in its types are done.
#[derive(Debug)]
pub(crate) struct Waiting {
    source: Source,
    range: Range<usize>,
    in_extern_block: bool,
    site: Site,
    calls: CallsHere,
    reserved: Option<Reserved>,
}

impl Waiting {
    pub(super) fn text(&self) -> &str {
        self.source.text(self.range.clone())
    }
}

/// The ID of an item that others can be equal to, taken in the order of the text.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Reserved {
    /// The ID of the first item with the same name.
    pub(crate) first: AnyNodeId,
    pub(crate) id: AnyNodeId,
}

/// The calls in the types of a text, by the byte where the first name of each starts.
pub(super) type CallsHere = HashMap<usize, CallHere>;

#[derive(Debug, Clone)]
pub(super) struct CallHere {
    /// Its place in `CodeGraph::macro_calls`.
    index: usize,
    range: Range<usize>,
}

/// A call in the types of an item that is not expanded.
#[derive(Debug)]
pub(crate) struct FailedCall {
    /// Its place in `CodeGraph::macro_calls`.
    index: usize,
    /// Its words, with the same spaces wherever it stands.
    text: String,
}

#[derive(Debug)]
pub(super) struct MadeType {
    pub(super) text: Arc<MadeText>,
    pub(super) calls: CallsHere,
}

impl MadeType {
    fn read(&self) -> syn::Type {
        read_type(&self.text).expect("read when it was made")
    }
}

/// `syn` 2 reads the types of all editions, also `Box<A + B>`.
fn read_type(text: &MadeText) -> syn::Result<syn::Type> {
    let ty = syn::parse_str(text.tokens.text())?;
    check_type(&ty)?;
    Ok(ty)
}

/// A call without what depends on how it is written.
fn words_of(call: &str) -> String {
    let tokens: TokenStream = call.parse().expect("it was read before");
    tokens.to_string()
}

/// What the calls in types make, as far as the visitor needs it now.
#[derive(Default)]
pub(crate) struct TypesOfCalls {
    /// Whether the text that is visited can have such calls at all.
    pub(crate) are_here: bool,
    /// The const or static whose type is read. It is not a scope for its type.
    pub(crate) of_value: Option<PrimaryNodeId>,
    pub(super) here: CallsHere,
    /// By the place of the call in `CodeGraph::macro_calls`.
    made: HashMap<usize, Arc<MadeType>>,
}

impl TypesOfCalls {
    /// Whether the item that is visited has some.
    pub(crate) fn has_some(&self) -> bool {
        !self.here.is_empty()
    }

    /// What those of `calls` have made that are expanded.
    pub(super) fn made_by(&self, calls: &CallsHere) -> impl Iterator<Item = &MadeType> {
        let made = calls.values().filter_map(|call| self.made.get(&call.index));
        made.map(|made| &**made)
    }
}

impl VisitorState {
    /// Lets a piece of the text wait until the calls in its types are expanded. `range`: the whole text if it is a
    /// list of items in an impl, a trait or an `extern` block.
    pub(crate) fn wait_for_types(
        &mut self,
        calls: Vec<TypeCall>,
        place: MadePlace,
        range: Option<Range<usize>>,
        reserved: Option<Reserved>,
    ) {
        let site = Site {
            owner: place.owner,
            module_path: self.current_module_path.clone(),
            scopes: self.current_primary_defn_scope.clone(),
            scope_cfgs: self.current_scope_cfgs.clone(),
            own_cfgs: Vec::new(),
        };
        let outer = match &self.source {
            Source::File(_) => None,
            Source::Made(made) => Some(made.call),
        };
        let owner = *site.scopes.last().expect("every item is in a module");
        let mut here = CallsHere::new();
        for mut call in calls {
            call.cfgs = self.with_call_cfgs(call.cfgs);
            call.cfgs.splice(0..0, site.scope_cfgs.iter().cloned());
            // The item is not known before it is visited.
            let owner = TypeOwner::in_scope(owner);
            here.extend([self.record_type_call(call, owner, outer, site.clone())]);
        }
        let range = match range {
            Some(range) => self.in_source(range),
            None => 0..self.source.len(),
        };
        self.entries.push(Entry::Visit(Waiting {
            source: self.source.clone(),
            range,
            in_extern_block: place.in_extern_block,
            site,
            calls: here,
            reserved,
        }));
    }

    /// Whether these calls are done, so that what has them can be visited.
    pub(crate) fn has_types_of(&self, calls: &[TypeCall]) -> bool {
        let mut calls = calls.iter();
        calls.all(|call| {
            let start = call.name_start + self.text_start;
            self.types.here.contains_key(&start)
        })
    }

    fn record_type_call(
        &mut self,
        call: TypeCall,
        owner: TypeOwner,
        outer: Option<MacroCallNodeId>,
        site: Site,
    ) -> (usize, CallHere) {
        let TypeCall {
            path,
            name_start,
            range,
            argument,
            cfgs,
        } = call;
        let index = self.code_graph.macro_calls.len();
        let span = self.item_span(range.clone());
        let (path, home) = self.macro_path(path, range.start);
        // A name of its own, so that calls in types do not change the numbers of the others.
        let id = self.macro_call_id(
            &format!("type {}", path.join("::")),
            outer.map(AnyNodeId::from),
            &cfgs,
        );
        let range = self.in_source(range);
        self.entries.push(Entry::Call(Call {
            index,
            source: self.source.clone(),
            range: range.clone(),
            argument: self.in_source(argument),
            home,
            in_extern_block: false,
            is_type: true,
            site,
            builds: self.active_cfg.builds(&cfgs),
        }));
        self.code_graph.macro_calls.push(MacroCall {
            id,
            path,
            place: CallPlace::Type { owner, made: None },
            written: Vec::new(),
            span,
            cfgs,
            outer,
            has_impl: false,
            statics: None,
            is_compared: false,
            definition: None,
            package: None,
            included: None,
            made_text: None,
            outcome: CallOutcome::Gap(CallGap::TurnedOff),
        });
        (name_start + self.text_start, CallHere { index, range })
    }

    /// Keeps the type that a call made, and records the calls in it.
    pub(super) fn add_made_type(
        &mut self,
        index: usize,
        text: Arc<MadeText>,
        site: Site,
    ) -> Result<(), CallGap> {
        let ty = read_type(&text).map_err(|error| CallGap::Type(error.to_string()))?;
        let call = &mut self.code_graph.macro_calls[index];
        call.made_text = Some(text.tokens.text().to_string());
        call.written = pieces_of(&text);
        let CallPlace::Type { owner, .. } = call.place else {
            unreachable!("only calls in types get here");
        };
        let (outer, cfgs) = (call.id, call.cfgs.clone());
        self.source = Source::Made(text.clone());
        self.text_start = 0;
        let calls = type_calls::in_type(&ty, &self.active_cfg, cfgs).into_iter();
        let calls = calls.map(|call| self.record_type_call(call, owner, Some(outer), site.clone()));
        let calls = calls.collect();
        self.types
            .made
            .insert(index, Arc::new(MadeType { text, calls }));
        Ok(())
    }

    /// The type that a macro call stands for. `None` if it is not expanded.
    pub(crate) fn type_of_call(&mut self, call: &syn::TypeMacro) -> Option<OrdinaryTypeUseId> {
        let name = &call.mac.path.segments[0].ident;
        let start = name.span().byte_range().start + self.text_start;
        let index = self.types.here.get(&start)?.index;
        let assoc = self.current_assoc_defn_scope.last();
        let scope = self.current_primary_defn_scope.last();
        let item = self.types.of_value.map(DefnScope::Item);
        let owner = match (assoc, item.or(scope.copied())) {
            (Some(id), _) => TypeOwner::AssocItem(*id),
            (None, Some(scope)) => TypeOwner::in_scope(scope),
            (None, None) => unreachable!("the module of the file is always a scope"),
        };
        let made = self.types.made.get(&index).cloned();
        let made = made.map(|made| {
            // The places in the type are those of its own text, and that text says where a `$crate` stands.
            let text = Source::Made(made.text.clone());
            let source = std::mem::replace(&mut self.source, text);
            let here = std::mem::replace(&mut self.types.here, made.calls.clone());
            let start = std::mem::take(&mut self.text_start);
            let id = get_or_create_type(self, &made.read());
            self.source = source;
            self.types.here = here;
            self.text_start = start;
            id
        });
        self.code_graph.macro_calls[index].place = CallPlace::Type { owner, made };
        made
    }

    /// Puts what the calls in types made in their place, for the name of an impl.
    pub(crate) fn with_types(&self, tokens: impl quote::ToTokens) -> TokenStream {
        let tokens = tokens.to_token_stream();
        match self.types.has_some() {
            true => self.replace_calls(tokens, &self.types.here, self.text_start),
            false => tokens,
        }
    }

    /// The calls that [`Self::with_types`] leaves in an item.
    pub(crate) fn failed_calls(&self) -> Vec<FailedCall> {
        let mut failed = Vec::new();
        self.add_failed(&self.source, &self.types.here, &mut failed);
        failed.sort_by_key(|call| call.index);
        failed
    }

    fn add_failed(&self, source: &Source, here: &CallsHere, failed: &mut Vec<FailedCall>) {
        for call in here.values() {
            match self.types.made.get(&call.index) {
                Some(made) => {
                    let source = Source::Made(made.text.clone());
                    self.add_failed(&source, &made.calls, failed);
                }
                None => failed.push(FailedCall {
                    index: call.index,
                    text: words_of(source.text(call.range.clone())),
                }),
            }
        }
    }

    fn replace_calls(&self, tokens: TokenStream, here: &CallsHere, start: usize) -> TokenStream {
        let mut replaced = TokenStream::new();
        for token in tokens {
            let at = token.span().byte_range().start + start;
            let made = here.values().find_map(|call| {
                let made = self.types.made.get(&call.index)?;
                call.range.contains(&at).then_some((call, made))
            });
            match (made, token) {
                (Some((call, made)), _) => {
                    // The other tokens of the call are left out.
                    if at == call.range.start {
                        let tokens = made.read().into_token_stream();
                        replaced.extend(self.replace_calls(tokens, &made.calls, 0));
                    }
                }
                (None, TokenTree::Group(group)) => {
                    let inside = self.replace_calls(group.stream(), here, start);
                    replaced.extend([TokenTree::Group(Group::new(group.delimiter(), inside))]);
                }
                (None, token) => replaced.extend([token]),
            }
        }
        replaced
    }
}

impl OpenFile {
    /// Visits something whose calls in types are done.
    pub(super) fn visit_waiting(&mut self, waiting: Waiting) {
        let place = MadePlace {
            owner: waiting.site.owner,
            in_extern_block: waiting.in_extern_block,
        };
        self.state.source = waiting.source.clone();
        self.state.text_start = waiting.range.start;
        self.state.types.here = waiting.calls;
        self.state.reserved = waiting.reserved;
        self.stand_at(waiting.site);
        let text = waiting.source.text(waiting.range);
        let visited = visit_made_items(self, text, place);
        visited.expect("it was read with the text around it");
        self.keep_made_text();
        self.state.reserved = None;
        self.state.types.here.clear();
        self.state.types.made.clear();
        self.release_text();
    }

    /// The outcome of the call in an item that the impl of a derive on it repeats here.
    fn repeated_outcome(&self, call: &Call) -> Option<&CallOutcome> {
        let failed = &call.source.derived()?.failed;
        let text = words_of(call.source.text(call.range.clone()));
        let first = failed.iter().find(|failed| failed.text == text)?;
        Some(self.outcome(first.index))
    }

    /// Visits what still waits when no more calls are expanded, with the calls as types. `left`: the next one last.
    /// Gives the places in the list of attributes that are no macro of a package, such as `#[test]`.
    pub(crate) fn visit_rest(&mut self, mut left: Vec<Entry>, gap: &CallGap) -> NoMacros {
        let mut no_macros = NoMacros::new();
        while let Some(entry) = left.pop() {
            match entry {
                Entry::Step(_) => {}
                Entry::Call(call) => {
                    let outcome = match self.repeated_outcome(&call) {
                        Some(outcome) => outcome.clone(),
                        None => CallOutcome::Gap(gap.clone()),
                    };
                    self.set_outcome(call.index, outcome);
                }
                Entry::Derives(derives) => {
                    for call in derives.calls {
                        self.set_outcome(call, CallOutcome::Gap(gap.clone()));
                    }
                }
                Entry::Attribute(call) => {
                    self.set_outcome(call.index, CallOutcome::Gap(gap.clone()));
                    if self.is_standard_attribute(call.index) {
                        let path = &self.state.code_graph.macro_calls[call.index].path;
                        no_macros.insert(call.index, state_of_standard(path));
                    }
                }
                Entry::Visit(waiting) => {
                    crate::parser::visitor::with_texts(|| self.visit_waiting(waiting));
                    left.extend(self.take_entries().into_iter().rev());
                }
            }
        }
        no_macros
    }
}
