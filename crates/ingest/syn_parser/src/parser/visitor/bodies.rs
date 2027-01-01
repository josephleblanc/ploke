//! Reads the code of functions, consts and statics: see [`crate::parser::code`].

use std::sync::Arc;

use quote::ToTokens;

use super::state::VisitorState;
use crate::parser::bodies::BodyOwnerId;
use crate::parser::code::Code;
use crate::parser::code::lower::{Lowering, MadeItem, OpenCode};
use crate::parser::expand::{Entry, OpenBody, Source, Step};
use crate::parser::nodes::{DerivedBy, DerivedCode, ItemSpan};

type Inputs = syn::punctuated::Punctuated<syn::FnArg, syn::Token![,]>;

impl VisitorState {
    /// The code of a function. `item` is where the function stands.
    pub(super) fn read_body(
        &mut self,
        owner: impl Into<BodyOwnerId>,
        item: ItemSpan,
        inputs: &Inputs,
        block: &syn::Block,
    ) {
        if self.keeps_bodies() {
            let owner = owner.into();
            let start = self.start_in_text(item);
            let item = self.made_item();
            let code = Lowering::function(owner, start, &self.active_cfg, inputs, block, item);
            self.keep_code(code, start);
        }
    }

    /// `None` for an item that stands in a file.
    fn made_item(&self) -> Option<MadeItem> {
        match &self.source {
            Source::File(_) => None,
            Source::Made(made) => Some(MadeItem::new(made.clone(), self.text_start)),
        }
    }

    fn keep_code(&mut self, (code, open): (Code, OpenCode), start: usize) {
        if !open.calls.is_empty() || !open.makers.is_empty() {
            let body = OpenBody {
                index: self.code_graph.codes.len(),
                source: self.source.clone(),
                text_start: self.text_start,
                start,
                open,
                cfgs: self.current_scope_cfgs.clone(),
            };
            self.entries.push(Entry::Step(Step::Body(body.into())));
        }
        self.code_graph.codes.push(code.into());
    }

    /// Notes that the code which was just read is that of a `default fn`.
    pub(super) fn note_default(&mut self, owner: impl Into<BodyOwnerId>) {
        let owner = owner.into();
        let last = self.code_graph.codes.last_mut();
        if let Some(code) = last.filter(|code| code.owner == owner) {
            Arc::make_mut(code).is_default = true;
        }
    }

    /// The value of a const or static.
    pub(super) fn read_value(
        &mut self,
        owner: impl Into<BodyOwnerId>,
        item: ItemSpan,
        value: &syn::Expr,
    ) {
        if self.keeps_bodies() {
            let owner = owner.into();
            let start = self.start_in_text(item);
            let item = self.made_item();
            let code = Lowering::value(owner, start, &self.active_cfg, value, item);
            self.keep_code(code, start);
        }
    }

    /// The same for edition 2015, whose code is read by `syn` 1.
    pub(super) fn read_body_syn1(
        &mut self,
        owner: impl Into<BodyOwnerId>,
        item: ItemSpan,
        signature: &syn1::Signature,
        block: &syn1::Block,
    ) {
        if self.keeps_bodies() {
            let inputs = &signature.inputs;
            let code = quote::quote!(fn code(#inputs) #block);
            match syn::parse2::<syn::ItemFn>(self.new_words.restore(code)) {
                Ok(code) => self.read_body(owner, item, &code.sig.inputs, &code.block),
                Err(_) => self.unread_body(owner.into()),
            }
        }
    }

    pub(super) fn read_value_syn1(
        &mut self,
        owner: impl Into<BodyOwnerId>,
        item: ItemSpan,
        value: &syn1::Expr,
    ) {
        if self.keeps_bodies() {
            match syn::parse2(self.new_words.restore(value.to_token_stream())) {
                Ok(value) => self.read_value(owner, item, &value),
                Err(_) => self.unread_body(owner.into()),
            }
        }
    }

    /// Where an item starts in the text that was parsed: a file, a piece of it, or what a macro made.
    fn start_in_text(&self, item: ItemSpan) -> usize {
        let start = match item {
            ItemSpan::Written { place, .. } => place.range().start,
            ItemSpan::Made { start, .. } => start as usize,
        };
        let start = start.checked_sub(self.text_start);
        start.expect("an item is in the text that is read")
    }

    fn unread_body(&mut self, owner: BodyOwnerId) {
        self.code_graph.codes.push(Code::unread(owner).into());
    }

    /// The code of a derive can be a gap: see `NoCode::Derived`.
    fn keeps_bodies(&self) -> bool {
        let derived = self.source.derived();
        let is_known = derived.is_none_or(|it| it.by == DerivedBy::Compiler(DerivedCode::Known));
        cfg!(feature = "body_uses") && is_known
    }
}
