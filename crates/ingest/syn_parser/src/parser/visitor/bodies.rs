//! Reads the code of functions, consts and statics: see [`crate::parser::code`].

use std::sync::Arc;

use quote::ToTokens;
use syn::visit::Visit as _;

use super::code_visitor::CodeVisitor;
use super::state::VisitorState;
use crate::parser::bodies::{BlockKey, BodyOwnerId, CodeBlock, DefnScope};
use crate::parser::code::Code;
use crate::parser::code::lower::{InnerStep, Lowering, MadeItem, OpenCode};
use crate::parser::expand::{Entry, OpenBody, Source, Step};
use crate::parser::nodes::{DerivedBy, DerivedCode, ItemSpan, ModuleNodeId, PrimaryNodeId};
use crate::parser::relations::SyntacticRelation;

type Inputs = syn::punctuated::Punctuated<syn::FnArg, syn::Token![,]>;

/// The items in the code of `owner` that get nodes. The visitor has to go on with them.
#[must_use]
pub(super) struct InnerItems {
    owner: BodyOwnerId,
    steps: Vec<InnerStep>,
}

impl VisitorState {
    /// The code of a function. `item` is where the function stands.
    pub(super) fn read_body(
        &mut self,
        owner: impl Into<BodyOwnerId>,
        item: ItemSpan,
        inputs: &Inputs,
        block: &syn::Block,
    ) -> InnerItems {
        let owner = owner.into();
        let mut steps = Vec::new();
        if self.keeps_bodies() {
            let start = self.start_in_text(item);
            let item = self.made_item();
            let package = (&*self.active_cfg, self.in_2015);
            let code = Lowering::function(owner, start, package, inputs, block, item, true);
            steps = self.keep_code(code, start);
        }
        InnerItems { owner, steps }
    }

    /// `None` for an item that stands in a file.
    fn made_item(&self) -> Option<MadeItem> {
        match &self.source {
            Source::File(_) => None,
            Source::Made(made) => Some(MadeItem::new(made.clone(), self.text_start)),
        }
    }

    fn keep_code(
        &mut self,
        (code, open, inner): (Code, OpenCode, Vec<InnerStep>),
        start: usize,
    ) -> Vec<InnerStep> {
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
        inner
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
    ) -> InnerItems {
        let owner = owner.into();
        let mut steps = Vec::new();
        if self.keeps_bodies() {
            let start = self.start_in_text(item);
            let item = self.made_item();
            let package = (&*self.active_cfg, self.in_2015);
            let code = Lowering::value(owner, start, package, value, item, true);
            steps = self.keep_code(code, start);
        }
        InnerItems { owner, steps }
    }

    /// The same for edition 2015, whose code is read by `syn` 1. The items are those of `syn` 2.
    pub(super) fn read_body_syn1(
        &mut self,
        owner: impl Into<BodyOwnerId>,
        item: ItemSpan,
        signature: &syn1::Signature,
        block: &syn1::Block,
    ) -> InnerItems {
        let owner = owner.into();
        if self.keeps_bodies() {
            let inputs = &signature.inputs;
            let code = quote::quote!(fn code(#inputs) #block);
            match syn::parse2::<syn::ItemFn>(self.new_words.restore(code)) {
                Ok(code) => return self.read_body(owner, item, &code.sig.inputs, &code.block),
                Err(_) => self.unread_body(owner),
            }
        }
        InnerItems {
            owner,
            steps: Vec::new(),
        }
    }

    pub(super) fn read_value_syn1(
        &mut self,
        owner: impl Into<BodyOwnerId>,
        item: ItemSpan,
        value: &syn1::Expr,
    ) -> InnerItems {
        let owner = owner.into();
        if self.keeps_bodies() {
            match syn::parse2(self.new_words.restore(value.to_token_stream())) {
                Ok(value) => return self.read_value(owner, item, &value),
                Err(_) => self.unread_body(owner),
            }
        }
        InnerItems {
            owner,
            steps: Vec::new(),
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

    /// The module whose items are visited.
    fn module_here(&self) -> Option<ModuleNodeId> {
        let mut modules = self.code_graph.modules.iter();
        let here = modules.find(|module| module.path == self.current_module_path);
        here.map(|module| module.id)
    }

    /// Goes into a block whose items get nodes.
    fn enter_code(&mut self, key: BlockKey) {
        let scopes = self.current_primary_defn_scope.iter().rev();
        let is_module = |scope: &&DefnScope| {
            let id = scope.item();
            id.is_some_and(|id| matches!(id, PrimaryNodeId::Module(_)))
        };
        let around = scopes.take_while(|scope| !is_module(scope));
        let around = around.copied().find_map(DefnScope::block);
        let Some(module) = self.module_here() else {
            unreachable!("the item with the code is in a module");
        };
        self.code_graph.code_blocks.push(CodeBlock {
            key,
            around,
            module,
            items: Vec::new(),
            others: Vec::new(),
            has_unread: false,
            in_one: false,
        });
        self.current_primary_defn_scope.push(DefnScope::Code(key));
        self.enter_block();
    }

    /// Notes an item of the block that is visited.
    pub(super) fn add_to_block(&mut self, key: BlockKey, item: PrimaryNodeId) {
        let mut blocks = self.code_graph.code_blocks.iter_mut().rev();
        let block = blocks.find(|block| block.key == key);
        block.expect("it was entered").items.push(item);
        self.code_graph.relations.push(SyntacticRelation::CodeItem {
            source: key.owner,
            target: item,
        });
    }

    fn unread_body(&mut self, owner: BodyOwnerId) {
        self.code_graph.codes.push(Code::unread(owner).into());
    }

    /// The code of a derive can be a gap: see `NoCode::Derived`.
    fn keeps_bodies(&self) -> bool {
        let derived = self.source.derived();
        let is_known = derived.is_none_or(|it| match it.by {
            DerivedBy::Compiler(code) => code == DerivedCode::Known,
            DerivedBy::Recorded => true,
            DerivedBy::Package => false,
        });
        cfg!(feature = "body_uses") && is_known
    }
}

impl CodeVisitor<'_> {
    /// Visits the items in code like all others. `cfgs`: what the owner of the code asks.
    ///
    /// What a `cfg` on a block around an item asks is not among the conditions of the item. The block is read, so it holds for
    /// one of the builds at least. That another may not have it is in `CodeBlock::in_one`.
    pub(super) fn visit_inner(&mut self, inner: InnerItems, cfgs: &[String]) {
        let InnerItems { owner, steps } = inner;
        if steps.is_empty() {
            return;
        }
        let around = std::mem::replace(&mut self.state.current_scope_cfgs, cfgs.to_vec());
        for step in steps {
            match step {
                InnerStep::Enter(number) => self.state.enter_code(BlockKey { owner, number }),
                InnerStep::Item(item) => self.visit_item(&item),
                InnerStep::Leave => {
                    self.state.leave_block();
                    self.state.current_primary_defn_scope.pop();
                }
            }
        }
        self.state.current_scope_cfgs = around;
    }
}
