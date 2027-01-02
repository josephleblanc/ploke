// TODO: Go through the #needslinking tags in comments to make real links to other doc comments.

use crate::parser::bodies::DefnScope;
use crate::parser::code::lower::{
    argument_can_have_impl, derived_can_have_impl, item_can_have_impl,
};
use crate::parser::code::{DOLLAR_CRATE, FirstToken, Front};
use crate::parser::expand::{
    AttributeCall, Call, CallKind, Definition, Derives, Entered, Entry, Hides, Home, ItemOfDerive,
    Marks, NamedType, Reserved, RestatedItems, Site, Source, Step, TypesOfCalls, Use, context_at,
};
use crate::parser::graph::CodeGraph;
use crate::parser::nodes::{
    AnyNodeId, AnyNodeIdConversionError, GeneratesAnyNodeId, GenericParamNodeId, SecondaryNodeId,
}; // Import AnyNodeIdConversionError, GenericParamNodeId
use crate::parser::nodes::{
    AnyTypeId, AssociatedItemNodeId, AttributeInputId, CallGap, CallOutcome, CallPlace,
    DeriveInputId, ItemSpan, MacroCall, MacroCallOwner, MacroNodeId, PrimaryNodeId, ReadFile,
    UnreadCause, UnreadItem, paths_of_use,
};
use crate::parser::types::{
    GenericParamKind, GenericParamNode, TypeWherePredicate, VisibilityKind, WherePredicate,
};
use crate::parser::visitor::cfg_evaluator::ActiveCfg;
use crate::parser::visitor::rustversion::Decided;
use crate::utils::logging::LogErrorConversion; // Import the new logging trait
use log::error;
use ploke_core::file_hash::FileHash;
use ploke_core::{ItemKind, PackagePath};
use ploke_mbe::{BuiltinDerive, DeriveFault, DeriveInput, DeriveItem, DerivePath, ModelledDerive};
use proc_macro2::TokenStream;
use quote::ToTokens;
use syn::parse::{ParseStream, Parser as _};
use syn::spanned::Spanned as _;
use syn::{Attribute, FnArg, Generics, Pat, PatIdent, PatType, TypeParam, Visibility};

use super::attribute_processing::{
    AttributePath, decided_attributes, extract_cfg_strings, is_unclear, possible_macros,
    refused_derive, should_include_item, unclear_attribute,
};
use super::calculate_cfg_hash_bytes;
use super::cfg_attr::is_by_script;
use super::new_words::NewWords;
use super::type_processing::{as_written, for_lifetimes, get_or_create_type, split_bounds};

use {
    crate::parser::nodes::ParamData,
    fxhash::{FxHashMap, FxHashSet},
    ploke_core::TrackingHash,
    std::ops::Range,
    std::sync::Arc,
    uuid::Uuid,
};

pub struct VisitorState {
    pub(crate) code_graph: CodeGraph,
    pub(crate) crate_namespace: Uuid, // Namespace for the crate being parsed
    pub(crate) current_file_path: PackagePath, // Path of the file being parsed by this visitor instance
    // --- End Conditional Fields ---

    // Removed type_map cache (Arc<DashMap<String, TypeId>>)

    // TODO: AI comment: Re-evaluate if both current_module_path and current_module are needed.
    // current_module_path seems more aligned with UUID generation needs.
    // USER response: Agreed, should re-evaluate post-refactor of uuid system.
    pub(crate) current_module_path: Vec<String>, // e.g., ["crate", "parser", "visitor"]
    pub(crate) current_module: Vec<String>,      // Stack of module IDs/names? Needs clarification.
    /// Stack tracking the NodeId of the current primary node definition scope (e.g., struct, fn, impl, trait)
    pub(crate) current_primary_defn_scope: Vec<DefnScope>,
    /// Stack tracking the NodeId of the current secondary node definition scope (e.g., enum
    /// variant). See the `push_secondary_scope` method for more. #needslinking
    pub(crate) current_secondary_defn_scope: Vec<SecondaryNodeId>,
    /// Stack tracking the NodeId of the current primary node definition scope (e.g., struct, fn, impl, trait)
    pub(crate) current_assoc_defn_scope: Vec<AssociatedItemNodeId>,
    /// The combined raw CFG strings inherited from the current scope (file, module, struct, field, etc.)
    pub(crate) current_scope_cfgs: Vec<String>,
    /// Stack to save/restore `current_scope_cfgs` when entering/leaving scopes.
    pub(crate) cfg_stack: Vec<Vec<String>>,
    /// Active configuration for cfg evaluation
    #[cfg(feature = "cfg_eval")]
    pub active_cfg: Arc<ActiveCfg>,

    /// The text that is visited.
    pub(crate) source: Source,
    /// Where the piece that was parsed starts in it. The visitor counts from there.
    pub(crate) text_start: usize,
    /// Whether the target of the file has edition 2015.
    pub(crate) in_2015: bool,
    /// Of a dependency: whether its types are empty, see [`keep_names`](crate::parser::expand::keep_names).
    pub(crate) only_names: bool,
    pub(crate) types: TypesOfCalls,
    /// For the item that is visited, see [`Self::repeatable_node_id`].
    pub(crate) reserved: Option<Reserved>,
    /// Its path in the package, and what it was read as.
    pub(in crate::parser) file: Arc<ReadFile>,
    /// Definitions of macros, calls and `mod` lines, in the order of the text.
    pub(crate) entries: Vec<Entry>,
    pub(crate) restated: RestatedItems,
    /// How many blocks the file has so far.
    blocks: usize,

    /// The targets of the first links in `code_graph`, and how many links that is. See
    /// [`Self::is_named_again`].
    linked: (FxHashSet<AnyNodeId>, usize),

    /// How often each ID of something repeatable was asked for. See [`Self::repeatable_node_id`].
    pub(crate) repeats: FxHashMap<AnyNodeId, usize>,

    /// The types in `code_graph`.
    pub(crate) type_ids: FxHashSet<AnyTypeId>,
    /// The owner of the type that is read, if it is not the scope around it. See `with_type_owner`.
    pub(crate) type_owner: Option<AnyNodeId>,
    /// What the parsed text is missing. Only `code_visitor_syn1.rs` has such words.
    pub(super) new_words: NewWords,
    /// What the conditions of `rustversion` in the text say.
    pub(super) decided: Decided,
    /// The modules with an attribute that can be a macro: what they have is there as it is written only if it leaves that.
    pub(super) unclear_modules: FxHashSet<PrimaryNodeId>,
    /// The attributes that it leaves on an item, by their place among those of the item.
    pub(crate) inert: Vec<(AnyNodeId, usize)>,
}

impl VisitorState {
    /// An ID for something that Rust lets a module repeat, such as a `macro_rules!` that replaces an earlier one.
    ///
    /// The first keeps the ID it would have alone. Later ones get a number, as rustc numbers equal definitions.
    pub(crate) fn repeatable_node_id(
        &mut self,
        name: &str,
        kind: ItemKind,
        cfg_bytes: Option<&[u8]>,
    ) -> AnyNodeId {
        let first = self.generate_synthetic_node_id(name, kind, cfg_bytes);
        if let Some(reserved) = self.reserved.take_if(|reserved| reserved.first == first) {
            return reserved.id;
        }
        let count = self.repeats.entry(first).or_insert(0);
        *count += 1;
        match *count - 1 {
            0 => first,
            number => self.generate_synthetic_node_id(&format!("{name}#{number}"), kind, cfg_bytes),
        }
    }

    /// Takes the ID that a repeatable item would get now, for when it is visited later.
    pub(crate) fn reserve_node_id(
        &mut self,
        name: &str,
        kind: ItemKind,
        own_cfgs: Vec<String>,
    ) -> Reserved {
        let cfgs = [&self.current_scope_cfgs[..], &self.with_call_cfgs(own_cfgs)].concat();
        let cfg_bytes = calculate_cfg_hash_bytes(&cfgs);
        let first = self.generate_synthetic_node_id(name, kind, cfg_bytes.as_deref());
        let id = self.repeatable_node_id(name, kind, cfg_bytes.as_deref());
        Reserved { first, id }
    }

    pub(crate) fn new(
        crate_namespace: Uuid,
        current_file_path: PackagePath,
        active_cfg: Arc<ActiveCfg>,
        text: Arc<str>,
        in_2015: bool,
    ) -> Self {
        let file = Arc::new(ReadFile {
            path: current_file_path.as_path().to_path_buf(),
            hash: FileHash::from_bytes(text.as_bytes()),
        });
        Self {
            code_graph: CodeGraph {
                functions: Vec::new(),
                defined_types: Vec::new(),
                type_graph: Vec::new(),
                impls: Vec::new(),
                traits: Vec::new(),
                relations: Vec::new(),
                modules: Vec::new(),
                consts: Vec::new(),  // Initialize consts
                statics: Vec::new(), // Initialize statics
                macros: Vec::new(),
                use_statements: Vec::new(),
                macro_calls: Vec::new(),
                foreign_types: Vec::new(),
                unread_items: Vec::new(),
                codes: Vec::new(),
                code_words: Vec::new(),
                code_blocks: Vec::new(),
            },
            // New values needed for Uuid generation of Synthetic NodeId/TypeId variants
            crate_namespace,
            current_file_path,
            // New fields are conditionally compiled out
            // type_map removed
            current_module_path: Vec::new(),
            current_module: Vec::new(),
            current_primary_defn_scope: Vec::new(), // Initialize empty scope stack
            // Initialize new CFG fields
            current_scope_cfgs: Vec::new(),
            cfg_stack: Vec::new(),
            current_secondary_defn_scope: Vec::new(),
            current_assoc_defn_scope: Vec::new(),
            #[cfg(feature = "cfg_eval")]
            active_cfg,
            source: Source::File(text),
            text_start: 0,
            in_2015,
            only_names: false,
            types: TypesOfCalls::default(),
            reserved: None,
            file,
            entries: Vec::new(),
            restated: RestatedItems::default(),
            blocks: 0,
            linked: Default::default(),
            repeats: FxHashMap::default(),
            type_ids: FxHashSet::default(),
            type_owner: None,
            new_words: NewWords::default(),
            decided: Decided::default(),
            unclear_modules: FxHashSet::default(),
            inert: Vec::new(),
        }
    }

    /// Bytes of the piece that was parsed as bytes of the whole text.
    pub(crate) fn in_source(&self, range: Range<usize>) -> Range<usize> {
        range.start + self.text_start..range.end + self.text_start
    }

    /// Where the text of an item is, from its place in the text that is being visited.
    pub(crate) fn item_span(&mut self, range: Range<usize>) -> ItemSpan {
        let range = self.in_source(range);
        match &self.source {
            Source::File(_) => ItemSpan::in_file(range),
            Source::Made(made) => self.restated.span_of(made, range),
        }
    }

    /// The conditions of an item with those of the macro call that made it, as if they stood on the item.
    pub(crate) fn with_call_cfgs(&self, own: Vec<String>) -> Vec<String> {
        match &self.source {
            Source::Made(made) if made.depth == self.current_primary_defn_scope.len() => {
                [&made.cfgs[..], &own].concat()
            }
            _ => own,
        }
    }

    /// Records a macro call in the place of an item. In a function body it is a statement, which is not
    /// part of the graph.
    pub(crate) fn record_macro_call(
        &mut self,
        path: Vec<String>,
        own_cfgs: Vec<String>,
        range: Range<usize>,
        kind: CallKind,
    ) {
        let scope = self.current_primary_defn_scope.last().copied();
        let Some(owner) = scope.and_then(MacroCallOwner::in_scope) else {
            return;
        };
        let span = self.item_span(range.clone());
        let own_cfgs = self.with_call_cfgs(own_cfgs);
        let mut cfgs = self.current_scope_cfgs.clone();
        cfgs.extend(own_cfgs.iter().cloned());
        let outer = match &self.source {
            Source::File(_) => None,
            Source::Made(made) => Some(made.call),
        };
        let (path_start, place, parent) = match &kind {
            CallKind::Rules { path_start, .. } => (*path_start, CallPlace::Items(owner), None),
            CallKind::Attribute {
                path_start,
                on,
                index,
            } => {
                let (on, index) = (*on, *index);
                let place = CallPlace::Attribute { owner, on, index };
                (*path_start, place, on.map(AnyNodeId::from))
            }
            CallKind::WrongDerive(on) => {
                let place = CallPlace::Derive { owner, on: *on };
                (range.start, place, on.map(AnyNodeId::from))
            }
        };
        let (path, home) = self.macro_path(path, path_start);
        let parent = parent.or(outer.map(AnyNodeId::from));
        let id = self.macro_call_id(&path.join("::"), parent, &cfgs);
        let index = self.code_graph.macro_calls.len();
        let builds = self.active_cfg.builds(&cfgs);
        let (has_impl, statics) = match &kind {
            CallKind::Rules {
                has_impl, statics, ..
            } => (*has_impl, statics.clone()),
            CallKind::Attribute { .. } | CallKind::WrongDerive(_) => (false, None),
        };
        let mut gap = CallGap::TurnedOff;
        match kind {
            CallKind::Rules {
                argument,
                in_extern_block,
                ..
            } => self.entries.push(Entry::Call(Call {
                index,
                source: self.source.clone(),
                range: self.in_source(range),
                argument: self.in_source(argument),
                home,
                in_extern_block,
                is_type: false,
                site: Site {
                    owner,
                    module_path: self.current_module_path.clone(),
                    scopes: self.current_primary_defn_scope.clone(),
                    scope_cfgs: self.current_scope_cfgs.clone(),
                    own_cfgs,
                },
                builds,
            })),
            CallKind::Attribute { on: None, .. } if is_unclear(&path) => {
                gap = CallGap::BuiltIn(path[0].clone());
            }
            CallKind::Attribute { .. } => self.entries.push(Entry::Attribute(AttributeCall {
                index,
                home,
                scopes: self.current_primary_defn_scope.clone(),
                builds,
            })),
            CallKind::WrongDerive(_) => gap = CallGap::Derive(DeriveFault::Place.to_string()),
        }
        self.code_graph.macro_calls.push(MacroCall {
            id,
            path,
            place,
            span,
            cfgs,
            outer,
            has_impl,
            statics,
            is_compared: false,
            definition: None,
            package: None,
            included: None,
            made_text: None,
            written: Vec::new(),
            outcome: CallOutcome::Gap(gap),
        });
    }

    /// See [`unclear_attribute`]. In the standard library the effect of each attribute is known.
    pub(crate) fn unclear_attribute(&self, attributes: &[syn::Attribute]) -> Option<AttributePath> {
        match self.active_cfg.is_std() {
            true => None,
            false => unclear_attribute(attributes, &self.decided),
        }
    }

    /// Whether something without a node of its own is there as it is written: no macro gets it, or a module around it.
    pub(crate) fn is_as_written(&self, attributes: &[syn::Attribute]) -> bool {
        let around = self.current_primary_defn_scope.iter();
        self.unclear_attribute(attributes).is_none()
            && !around
                .filter_map(|scope| scope.item())
                .any(|scope| self.unclear_modules.contains(&scope))
    }

    /// Records each attribute of an item that can be a macro, and a derive on what is not a type. The scope has to be the one around the item. `block`: the
    /// conditions on the `extern` block around it.
    pub(crate) fn record_attributes(
        &mut self,
        on: AttributeInputId,
        attributes: &[syn::Attribute],
        block: &[String],
    ) {
        if DeriveInputId::try_from(AnyNodeId::from(on)).is_err() {
            self.refuse_derive(Some(on), attributes, block);
        }
        if self.active_cfg.is_std() {
            return;
        }
        let cfgs = [block, &extract_cfg_strings(attributes)].concat();
        let inert = decided_attributes(attributes, &self.decided).into_iter();
        self.inert.extend(inert.map(|index| (on.into(), index)));
        let paths: Vec<_> = possible_macros(attributes, &self.decided).collect();
        for path in paths {
            let kind = CallKind::Attribute {
                path_start: path.bytes.start,
                on: Some(on),
                index: path.index,
            };
            let (attribute, first) = (&attributes[path.index], self.code_graph.macro_calls.len());
            self.record_macro_call(path.names, cfgs.clone(), path.bytes, kind);
            for call in &mut self.code_graph.macro_calls[first..] {
                call.has_impl = argument_can_have_impl(attribute.meta.to_token_stream());
            }
        }
    }

    /// Records a derive on something that is not a type, if rustc refuses it. `on`: its node, if it has one.
    pub(crate) fn refuse_derive(
        &mut self,
        on: Option<AttributeInputId>,
        attributes: &[syn::Attribute],
        block: &[String],
    ) {
        let Some(place) = refused_derive(attributes, &self.decided) else {
            return;
        };
        let cfgs = [block, &extract_cfg_strings(attributes)].concat();
        let (path, range) = (vec!["derive".into()], attributes[place].span().byte_range());
        self.record_macro_call(path, cfgs, range, CallKind::WrongDerive(on));
    }

    /// The path of a macro that is called, and the crate that `$crate` means if the path starts with it there.
    pub(crate) fn macro_path(
        &self,
        mut path: Vec<String>,
        start: usize,
    ) -> (Vec<String>, Option<Home>) {
        let home = self.crate_at(start);
        // The text has `crate` or the name of the crate for it.
        if home.is_some() && path.len() > 1 {
            path.retain(|name| !name.is_empty());
            path[0] = DOLLAR_CRATE.to_string();
        } else if home.is_none() && path[0].is_empty() {
            path.splice(..1, self.front(Some(start)).words());
        }
        (path, home)
    }

    /// Records each entry of the `#[derive(..)]` on an item. The scope has to be the one around the item.
    pub(crate) fn record_derives(&mut self, on: DeriveInputId, item: DeriveInput) {
        let attributes = item.attributes();
        if !DerivePath::has_some(attributes) {
            return;
        }
        let own_cfgs = extract_cfg_strings(attributes);
        match DerivePath::all(attributes) {
            Ok(paths) => {
                let active_cfg = &self.active_cfg;
                let is_active = |attributes: &[_]| should_include_item(attributes, active_cfg);
                let is_other = |path: &DerivePath| {
                    let name = path.names.last().expect("a path has a name");
                    BuiltinDerive::from_name(name).is_none()
                };
                let has_other = paths.iter().any(is_other);
                // A procedural macro gets a call in a type as it is written. Serde then gives `T` in `call!(T)` no bound.
                let text = has_other.then(|| ModelledDerive::text_of(item, &is_active));
                let around = [
                    &self.current_scope_cfgs[..],
                    &self.with_call_cfgs(own_cfgs.clone()),
                ]
                .concat();
                let builds = active_cfg.builds(&around);
                let recorded = has_other.then(|| {
                    let in_builds =
                        |attributes: &[_]| active_cfg.builds(&extract_cfg_strings(attributes));
                    ItemOfDerive::read(item, builds, &in_builds, &self.source, self.text_start)
                });
                let recorded = recorded.flatten();
                let contexts = paths
                    .iter()
                    .map(|path| context_at(&self.source, path.bytes.start + self.text_start));
                let contexts = contexts.collect();
                let marks = self.source.marks().to_vec();
                let params = item.names_of_params().into();
                let tokens = match item {
                    DeriveInput::Struct(item) => item.to_token_stream(),
                    DeriveInput::Enum(item) => item.to_token_stream(),
                    DeriveInput::Union(item) => item.to_token_stream(),
                };
                let fronts = self.fronts_of(tokens).map(Arc::new);
                let item = match self.types.has_some() {
                    true => self.read_with_types(item, &is_active),
                    false => DeriveItem::read(item, &is_active).map_err(|error| error.to_string()),
                };
                let outcome = CallOutcome::Gap(CallGap::TurnedOff);
                let attributes = paths.iter().map(|path| path.attribute).collect();
                let named = paths.into_iter().map(|path| {
                    let (names, home) = self.macro_path(path.names, path.bytes.start);
                    ((names, path.bytes), home)
                });
                let (calls, homes): (Vec<_>, _) = named.unzip();
                let Some((calls, site)) = self.push_derives(on, own_cfgs, calls, outcome) else {
                    return;
                };
                let tokens = text.as_ref().and_then(|text| text.parse().ok());
                let scope = self.current_primary_defn_scope.last();
                let can_have_impl = match scope {
                    Some(DefnScope::Code(_)) => derived_can_have_impl,
                    _ => item_can_have_impl,
                };
                let has_impl = tokens.is_none_or(can_have_impl);
                for call in &mut self.code_graph.macro_calls[calls.clone()] {
                    call.has_impl = has_impl;
                }
                let builds = &self.code_graph.macro_calls[calls.clone()];
                let builds = builds.first().map_or(&[][..], |call| &call.cfgs);
                let failed = self.failed_calls().into();
                self.entries.push(Entry::Derives(Derives {
                    params,
                    fronts,
                    failed,
                    recorded,
                    contexts,
                    homes,
                    marks,
                    item,
                    text,
                    builds: self.active_cfg.builds(builds),
                    calls,
                    attributes,
                    level: match &self.source {
                        Source::File(_) => 0,
                        Source::Made(made) => made.level,
                    },
                    site,
                }));
            }
            Err(error) => {
                let is_derive =
                    |it: &&syn::Attribute| DerivePath::has_some(std::slice::from_ref(*it));
                let attribute = attributes.iter().find(is_derive).expect("there is one");
                let bytes = attribute.span().byte_range();
                self.record_unread_derive(on, own_cfgs, bytes, error.to_string());
            }
        }
    }

    /// Reads what derives need of an item with the types that the calls in it made.
    fn read_with_types(
        &self,
        item: DeriveInput,
        is_active: &dyn Fn(&[Attribute]) -> bool,
    ) -> Result<DeriveItem, String> {
        let written = DeriveItem::read(item, is_active).map_err(|error| error.to_string())?;
        let tokens = match item {
            DeriveInput::Struct(item) => self.with_types(item),
            DeriveInput::Enum(item) => self.with_types(item),
            DeriveInput::Union(item) => self.with_types(item),
        };
        let item = syn::parse2(tokens).map_err(|error| error.to_string())?;
        let item = match &item {
            syn::Item::Struct(item) => DeriveInput::Struct(item),
            syn::Item::Enum(item) => DeriveInput::Enum(item),
            syn::Item::Union(item) => DeriveInput::Union(item),
            _ => unreachable!("only types change"),
        };
        let read = DeriveItem::read(item, is_active).map_err(|error| error.to_string())?;
        Ok(read.as_written(written))
    }

    /// Records a `#[derive(..)]` whose entries or whose item cannot be read.
    pub(crate) fn record_unread_derive(
        &mut self,
        on: DeriveInputId,
        own_cfgs: Vec<String>,
        bytes: Range<usize>,
        error: String,
    ) {
        let names = vec!["derive".to_string()];
        let outcome = CallOutcome::Gap(CallGap::Derive(error));
        self.push_derives(on, own_cfgs, [(names, bytes)], outcome);
    }

    fn push_derives(
        &mut self,
        on: DeriveInputId,
        own_cfgs: Vec<String>,
        paths: impl IntoIterator<Item = (Vec<String>, Range<usize>)>,
        outcome: CallOutcome,
    ) -> Option<(Range<usize>, Site)> {
        let scope = self.current_primary_defn_scope.last().copied();
        let owner = scope.and_then(MacroCallOwner::in_scope)?;
        let own_cfgs = self.with_call_cfgs(own_cfgs);
        let cfgs = [&self.current_scope_cfgs[..], &own_cfgs].concat();
        let outer = match &self.source {
            Source::File(_) => None,
            Source::Made(made) => Some(made.call),
        };
        let first = self.code_graph.macro_calls.len();
        for (path, bytes) in paths {
            let id = self.macro_call_id(&path.join("::"), Some(on.into()), &cfgs);
            let span = self.item_span(bytes);
            self.code_graph.macro_calls.push(MacroCall {
                id,
                path,
                place: CallPlace::Derive {
                    owner,
                    on: Some(on.into()),
                },
                written: Vec::new(),
                span,
                cfgs: cfgs.clone(),
                outer,
                has_impl: false,
                statics: None,
                is_compared: false,
                definition: None,
                package: None,
                included: None,
                made_text: None,
                outcome: outcome.clone(),
            });
        }
        let site = Site {
            owner,
            module_path: self.current_module_path.clone(),
            scopes: self.current_primary_defn_scope.clone(),
            scope_cfgs: self.current_scope_cfgs.clone(),
            own_cfgs,
        };
        Some((first..self.code_graph.macro_calls.len(), site))
    }

    /// Records code in the place of an item that the parser cannot name. In a function body it is no part of the graph.
    pub(super) fn record_unread_item(&mut self, item: impl ToTokens) {
        let item = item.to_token_stream();
        let range = self.new_words.start_of(&item)..item.span().byte_range().end;
        let item = self.new_words.restore(item);
        let split = |input: ParseStream| {
            let attributes = input.call(Attribute::parse_outer)?;
            Ok((attributes, input.parse::<TokenStream>()?))
        };
        // If they cannot be read either, no condition is known, and the item is reported.
        let (attributes, code) = split.parse2(item.clone()).unwrap_or((Vec::new(), item));
        let own_cfgs = self.with_call_cfgs(extract_cfg_strings(&attributes));
        let cause = match should_include_item(&attributes, &self.active_cfg) {
            true => UnreadCause::Syntax,
            false if self.active_cfg.is_by_script(&own_cfgs) => {
                self.hide_names(&attributes, &code);
                UnreadCause::Script
            }
            false => return,
        };
        let scope = self.current_primary_defn_scope.last().copied();
        let Some(owner) = scope.and_then(MacroCallOwner::in_scope) else {
            return;
        };
        let used = match syn::parse2(code.clone()) {
            Ok(syn::Item::Use(item)) if cause == UnreadCause::Script => {
                let colons = item.leading_colon;
                let front = self.front(colons.map(|colons| colons.spans[0].byte_range().start));
                let of_part = |first: &syn::Ident| {
                    self.front_in_use(&first.to_string(), first.span().byte_range().start)
                };
                let mut paths = Vec::new();
                paths_of_use(&item.tree, front.words(), &of_part, &mut paths);
                Some(paths)
            }
            _ => None,
        };
        let is_doc = |attribute: &&Attribute| attribute.path().is_ident("doc");
        let shown = attributes.iter().filter(|attribute| !is_doc(attribute));
        let shown = shown.map(ToTokens::to_token_stream).chain([code]);
        let item = UnreadItem {
            text: shown.collect::<TokenStream>().to_string(),
            file: self.current_file_path.as_path().to_path_buf(),
            owner,
            span: self.item_span(range),
            cfgs: [&self.current_scope_cfgs[..], &own_cfgs].concat(),
            cause,
            perhaps_used: used,
        };
        self.code_graph.unread_items.push(item);
    }

    /// Records an item that is not there as far as is known, if nobody knows what the build script says about it. Nothing else of
    /// it is in the graph. `false` if it is there, or if it is sure that it is not.
    pub(super) fn is_left_open(
        &mut self,
        attributes: &[syn::Attribute],
        item: impl ToTokens,
    ) -> bool {
        if self.active_cfg.is_settled() {
            return false;
        }
        let conditions = extract_cfg_strings(attributes);
        let is_open =
            self.active_cfg.is_by_script(&conditions) && !self.active_cfg.includes(&conditions);
        if is_open {
            self.record_unread_item(item);
        }
        is_open
    }

    /// The same for a file whose own `#![cfg(..)]` only the build script could set. Comes before all in it.
    pub(super) fn hide_names_of_file(&mut self, conditions: &[String]) {
        if self.active_cfg.is_by_script(conditions) && !self.active_cfg.includes(conditions) {
            let hides = [Hides::Below(None), Hides::Any];
            let steps = hides.map(|hides| Step::Hide {
                hides,
                is_made: false,
            });
            self.entries.extend(steps.map(Entry::Step));
        }
    }

    /// Only the build script can say whether a `cfg_attr` adds `#[macro_use]`. Then nobody knows what comes out of a module, or
    /// into the prelude.
    pub(super) fn hide_if_macro_use(&mut self, attributes: &[syn::Attribute], hides: Hides) {
        if self.active_cfg.is_settled() {
            return;
        }
        let adds = |own: &&syn::Attribute| is_by_script(own, &self.active_cfg);
        let mut added = attributes.iter().filter(adds);
        if added.any(|own| own.to_token_stream().to_string().contains("macro_use")) {
            let is_made = matches!(self.source, Source::Made(_));
            self.entries
                .push(Entry::Step(Step::Hide { hides, is_made }));
        }
    }

    /// For the macros: what an item that is left out could mean for the names beside and below it.
    fn hide_names(&mut self, attributes: &[syn::Attribute], code: &TokenStream) {
        let has = |name: &str| attributes.iter().any(|own| own.path().is_ident(name));
        let scope = self.current_primary_defn_scope.last();
        if matches!(
            scope,
            Some(DefnScope::Item(
                PrimaryNodeId::Impl(_) | PrimaryNodeId::Trait(_)
            ))
        ) {
            return;
        }
        let any = Hides::Below(None);
        let hides = match syn::parse2::<syn::Item>(code.clone()) {
            Ok(syn::Item::Macro(item)) => match &item.ident {
                Some(name) => vec![Hides::Below(Some(name.to_string()))],
                None => vec![any, Hides::Any],
            },
            Ok(syn::Item::Mod(item)) => {
                let name = Hides::Name(item.ident.to_string());
                [name]
                    .into_iter()
                    .chain(has("macro_use").then_some(any))
                    .collect()
            }
            Ok(syn::Item::ExternCrate(item)) => {
                let name = item.rename.as_ref().map_or(&item.ident, |(_, name)| name);
                let name = Hides::Name(name.to_string());
                let prelude = has("macro_use").then_some(Hides::Prelude);
                [name].into_iter().chain(prelude).collect()
            }
            Ok(syn::Item::Use(item)) => {
                let mut names = Vec::new();
                add_names(&item.tree, &mut names);
                names
            }
            Ok(
                syn::Item::Enum(syn::ItemEnum { ident, .. })
                | syn::Item::Struct(syn::ItemStruct { ident, .. })
                | syn::Item::Trait(syn::ItemTrait { ident, .. })
                | syn::Item::TraitAlias(syn::ItemTraitAlias { ident, .. })
                | syn::Item::Type(syn::ItemType { ident, .. })
                | syn::Item::Union(syn::ItemUnion { ident, .. }),
            ) => vec![Hides::Type(ident.to_string())],
            Ok(
                syn::Item::Const(_)
                | syn::Item::Fn(_)
                | syn::Item::ForeignMod(_)
                | syn::Item::Impl(_)
                | syn::Item::Static(_),
            ) => Vec::new(),
            _ => vec![any, Hides::Any, Hides::Prelude],
        };
        let is_made = matches!(self.source, Source::Made(_));
        let steps = hides.into_iter().map(|hides| Step::Hide { hides, is_made });
        self.entries.extend(steps.map(Entry::Step));
    }

    /// Whether a macro call makes a second item with this name. `macro_rules!` cannot put names together, so
    /// `#[rename_item::rename(..)] mod foo { .. }` stands in some macros. The attribute macro, which is not
    /// expanded, would give each its real name.
    pub(crate) fn is_named_again(&mut self, kind: ItemKind, name: &str, cfgs: &[String]) -> bool {
        // In code each block can have one.
        let scope = self.current_primary_defn_scope.last();
        let is_in_code = scope.is_some_and(|scope| matches!(scope, DefnScope::Code(_)));
        if matches!(self.source, Source::File(_)) || is_in_code {
            return false;
        }
        let cfgs = [&self.current_scope_cfgs, cfgs].concat();
        let cfg_bytes = calculate_cfg_hash_bytes(&cfgs);
        let id = self.generate_synthetic_node_id(name, kind, cfg_bytes.as_deref());
        let (targets, count) = &mut self.linked;
        let relations = &self.code_graph.relations;
        targets.extend(relations[*count..].iter().map(|relation| relation.target()));
        *count = relations.len();
        !targets.insert(id)
    }

    pub(crate) fn enter_block(&mut self) {
        self.blocks += 1;
        let block = Entered::Block(self.blocks);
        self.entries.push(Entry::Step(Step::Enter(block)));
    }

    pub(crate) fn leave_block(&mut self) {
        let keeps_macros = false;
        self.entries.push(Entry::Step(Step::Leave { keeps_macros }));
    }

    /// Records a `macro_rules!` whose rules stand in these bytes of the text.
    pub(crate) fn define_macro(
        &mut self,
        id: MacroNodeId,
        name: &str,
        hash: TrackingHash,
        rules: Range<usize>,
        cfgs: &[String],
        mut marks: Marks,
    ) {
        marks.is_sure &= !self.active_cfg.is_by_script(cfgs);
        self.entries.push(Entry::Step(Step::Define(Definition::new(
            id,
            name,
            hash,
            Arc::clone(&self.file),
            self.source.clone(),
            self.in_source(rules),
            self.active_cfg.builds(cfgs),
            marks,
        ))));
    }

    /// Records the name of a type or trait: no glob brings a module of this name past it.
    pub(super) fn record_type(
        &mut self,
        name: String,
        visibility: VisibilityKind,
        attributes: &[syn::Attribute],
    ) {
        let cfgs = self.with_call_cfgs(extract_cfg_strings(attributes));
        let is_made = matches!(self.source, Source::Made(_));
        if !self.active_cfg.includes(&cfgs) {
            if self.active_cfg.is_by_script(&cfgs) {
                let hides = Hides::Type(name);
                self.entries
                    .push(Entry::Step(Step::Hide { hides, is_made }));
            }
            return;
        }
        let cfgs = [&self.current_scope_cfgs[..], &cfgs].concat();
        self.entries.push(Entry::Step(Step::Type(NamedType {
            name,
            visibility,
            builds: self.active_cfg.builds(&cfgs),
            // An attribute macro could give it another name.
            is_open: self.active_cfg.is_by_script(&cfgs) || !self.is_as_written(attributes),
            is_made,
        })));
    }

    /// Records the last nodes of `use_statements`, from the number `first` on. `parts`: how many of them share a
    /// path, and where it starts in the text.
    pub(crate) fn record_uses(
        &mut self,
        mut first: usize,
        parts: &[(usize, usize)],
        cfgs: &[String],
        attributes: &[syn::Attribute],
    ) {
        if !self.is_as_written(attributes) {
            // Which macros it names is not known.
            return;
        }
        let builds = self.active_cfg.builds(cfgs);
        let is_open = self.active_cfg.is_by_script(cfgs);
        for (count, path_start) in parts {
            // A tree that could not be read has no nodes.
            let last = (first + count).min(self.code_graph.use_statements.len());
            self.entries.push(Entry::Step(Step::Use(Use {
                imports: first..last,
                home: self.crate_at(*path_start),
                builds,
                is_open,
            })));
            first = last;
        }
    }

    /// What stands in front of the names of a path. `colons`: where its `::` starts in the piece that was parsed.
    pub(crate) fn front(&self, colons: Option<usize>) -> Front {
        Front::read(colons.map(|start| self.first_token(start)))
    }

    /// The same for a `use` without `::`, or for a part of one in braces. `start`: where its first name starts.
    pub(crate) fn front_in_use(&self, first: &str, start: usize) -> Front {
        Front::read_in_use(first, self.first_token(start))
    }

    pub(crate) fn first_token(&self, byte: usize) -> FirstToken {
        let in_2015 = self.in_2015;
        match &self.source {
            Source::File(_) => FirstToken {
                is_crate: false,
                is_2015: in_2015,
                in_2015,
            },
            Source::Made(made) => made.first_token(byte + self.text_start, in_2015),
        }
    }

    /// The crate that `$crate` means, if it stands at this byte of the piece that was parsed.
    pub(crate) fn crate_at(&self, byte: usize) -> Option<Home> {
        match &self.source {
            Source::File(_) => None,
            Source::Made(made) => made.crate_at(byte + self.text_start),
        }
    }

    pub(crate) fn generate_tracking_hash(
        &self,
        item_tokens: &proc_macro2::TokenStream,
    ) -> TrackingHash {
        // Directly call the core generation function using state context
        let item_tokens = self.new_words.restore(item_tokens.clone());
        TrackingHash::generate(self.crate_namespace, &self.current_file_path, &item_tokens)
    }

    /// The code of a body or value.
    pub(super) fn source_text(&self, code: impl ToTokens) -> String {
        self.new_words.restore(code.to_token_stream()).to_string()
    }

    /// The same from the text of the tokens.
    pub(crate) fn tracking_hash_of(&self, text: &str) -> TrackingHash {
        TrackingHash::of_text(self.crate_namespace, &self.current_file_path, text)
    }

    // --- End Conditional Methods ---

    pub(crate) fn convert_visibility(&self, vis: &syn::Visibility) -> VisibilityKind {
        match vis {
            Visibility::Public(_) => VisibilityKind::Public,
            Visibility::Restricted(restricted) => {
                let path_segments: Vec<_> = restricted
                    .path
                    .segments
                    .iter()
                    .map(|seg| seg.ident.to_string())
                    .collect();

                if path_segments.is_empty() {
                    // This case handles `pub(in )` or similar where the path inside VisRestricted is empty.
                    // According to VisibilityKind docs, an empty path in Restricted might imply Public,
                    // but we will represent it as Restricted(empty_path) and log an error.
                    error!(
                        "Encountered syn::Visibility::Restricted with an empty path. \
                        This might be due to an unusual 'pub(in )' construct. \
                        Proceeding with VisibilityKind::Restricted(empty_path). Original syn::Visibility: {}",
                        vis.to_token_stream().to_string()
                    );
                    VisibilityKind::Restricted(Vec::new())
                } else if restricted.path.leading_colon.is_none()
                    && path_segments.len() == 1
                    && path_segments[0] == "crate"
                {
                    // This is the specific check for `pub(crate)`
                    VisibilityKind::Crate
                } else {
                    // For all other restricted paths like `pub(super)`, `pub(in some::path)`
                    VisibilityKind::Restricted(path_segments)
                }
            }
            // Changed handling of inherited visibility
            Visibility::Inherited => VisibilityKind::Inherited,
        }
    }

    /// Processes a function argument (`syn::FnArg`) to extract its metadata
    /// and the TypeId of its type. Does NOT generate a NodeId for the parameter itself.
    ///
    /// # Arguments
    /// * `state` - Mutable visitor state.
    /// * `arg` - The syn::FnArg to process.
    ///
    /// # Returns
    /// An `Option<ParamData>` containing parameter name, TypeId, mutability, and self status.
    pub(crate) fn process_fn_arg(&mut self, arg: &FnArg) -> Option<ParamData> {
        match arg {
            FnArg::Typed(PatType { pat, ty, .. }) => {
                // Get the TypeId for the parameter's type
                let type_id = get_or_create_type(self, ty);

                // Extract parameter name and mutability from the pattern
                let (name, is_mutable) = match &**pat {
                    Pat::Ident(PatIdent {
                        ident, mutability, ..
                    }) => (Some(ident.to_string()), mutability.is_some()),
                    _ => (None, false), // Handle other patterns like tuple/struct destructuring if needed
                };

                Some(ParamData {
                    name,
                    type_id,
                    is_mutable,
                    is_self: false,
                })
            }
            FnArg::Receiver(receiver) => {
                // The receiver's type (`Self`, `Box<Self>`, etc.)
                let receiver_type = &receiver.ty;
                // Get the TypeId for the receiver's type
                let type_id = get_or_create_type(self, receiver_type);

                Some(ParamData {
                    name: Some("self".to_string()),
                    type_id,
                    is_mutable: receiver.mutability.is_some(),
                    is_self: true,
                })
            }
        }
    }
    // Process generic parameters
    pub(crate) fn process_generics(&mut self, generics: &Generics) -> Vec<GenericParamNode> {
        let mut params = Vec::new();

        for (i, param) in generics.params.iter().enumerate() {
            let attributes = super::attribute_processing::generic_param_attributes(param);
            #[cfg(feature = "cfg_eval")]
            if !super::attribute_processing::should_include_item(attributes, &self.active_cfg) {
                continue;
            }
            match param {
                syn::GenericParam::Type(TypeParam {
                    ident,
                    bounds,
                    default,
                    ..
                }) => {
                    let bounds = split_bounds(self, bounds);

                    let default_type = default.as_ref().map(|expr| {
                        // Use get_or_create_type for default types
                        get_or_create_type(self, expr)
                    });

                    // Calculate CFG hash based on the *current scope* where the generic is defined
                    let generic_cfg_bytes = calculate_cfg_hash_bytes(&self.current_scope_cfgs);

                    // Generate ID for the generic parameter node, pass ItemKind::GenericParam and cfg_bytes
                    let generated_any_id = self.generate_synthetic_node_id(
                        &format!("generic_type_{}_{}", ident, i), // Use a distinct name format
                        ItemKind::GenericParam,
                        generic_cfg_bytes.as_deref(), // Pass calculated bytes
                    );
                    let param_node_id: GenericParamNodeId = generated_any_id
                        .try_into()
                        .inspect_err(|e: &AnyNodeIdConversionError| {
                            self.log_generic_param_id_conversion_error(
                                &ident.to_string(),
                                ItemKind::GenericParam, // Explicitly pass the kind
                                *e,
                            ); // Return the error for the unwrap
                        })
                        .unwrap(); // Keep the unwrap as requested

                    params.push(GenericParamNode {
                        id: param_node_id, // Now correctly typed
                        kind: GenericParamKind::Type {
                            name: ident.to_string(),
                            bounds: bounds.traits,
                            lifetimes: bounds.lifetimes,
                            default: default_type,
                        },
                    });
                }
                syn::GenericParam::Lifetime(lifetime_def) => {
                    let bounds = lifetime_names(&lifetime_def.bounds);

                    // Calculate CFG hash based on the *current scope*
                    let generic_cfg_bytes = calculate_cfg_hash_bytes(&self.current_scope_cfgs);

                    // Generate ID for the generic parameter node, pass ItemKind::GenericParam and cfg_bytes
                    let generated_any_id = self.generate_synthetic_node_id(
                        &format!("generic_lifetime_{}", lifetime_def.lifetime.ident), // Use a distinct name format
                        ItemKind::GenericParam,
                        generic_cfg_bytes.as_deref(), // Pass calculated bytes
                    );
                    let param_node_id: GenericParamNodeId = generated_any_id
                        .try_into()
                        .inspect_err(|e: &AnyNodeIdConversionError| {
                            self.log_generic_param_id_conversion_error(
                                &lifetime_def.lifetime.ident.to_string(),
                                ItemKind::GenericParam,
                                *e,
                            );
                        })
                        .unwrap();

                    params.push(GenericParamNode {
                        id: param_node_id, // Now correctly typed
                        kind: GenericParamKind::Lifetime {
                            name: lifetime_def.lifetime.ident.to_string(),
                            bounds,
                        },
                    });
                }
                syn::GenericParam::Const(const_param) => {
                    let type_id = super::type_processing::get_or_create_type(self, &const_param.ty);

                    // Calculate CFG hash based on the *current scope*
                    let generic_cfg_bytes = calculate_cfg_hash_bytes(&self.current_scope_cfgs);

                    // Generate ID for the generic parameter node, pass ItemKind::GenericParam and cfg_bytes
                    let generated_any_id = self.generate_synthetic_node_id(
                        &format!("generic_const_{}", const_param.ident), // Use a distinct name format
                        ItemKind::GenericParam,
                        generic_cfg_bytes.as_deref(), // Pass calculated bytes
                    );
                    let param_node_id: GenericParamNodeId = generated_any_id
                        .try_into()
                        .inspect_err(|e: &AnyNodeIdConversionError| {
                            self.log_generic_param_id_conversion_error(
                                &const_param.ident.to_string(),
                                ItemKind::GenericParam,
                                *e,
                            );
                        })
                        .unwrap(); // Keep the unwrap as requested

                    params.push(GenericParamNode {
                        id: param_node_id, // Now correctly typed
                        kind: GenericParamKind::Const {
                            name: const_param.ident.to_string(),
                            type_id,
                            default: const_param.default.as_ref().map(as_written),
                        },
                    });
                }
            }
        }

        params
    }

    pub(crate) fn process_where_predicates(&mut self, generics: &Generics) -> Vec<WherePredicate> {
        let Some(where_clause) = &generics.where_clause else {
            return Vec::new();
        };

        where_clause
            .predicates
            .iter()
            .map(|predicate| match predicate {
                syn::WherePredicate::Type(predicate) => {
                    let bounds = split_bounds(self, &predicate.bounds);
                    WherePredicate::Type(TypeWherePredicate {
                        for_lifetimes: for_lifetimes(&predicate.lifetimes),
                        subject: get_or_create_type(self, &predicate.bounded_ty),
                        bounds: bounds.traits,
                        lifetimes: bounds.lifetimes,
                    })
                }
                syn::WherePredicate::Lifetime(predicate) => WherePredicate::Lifetime {
                    lifetime: predicate.lifetime.ident.to_string(),
                    bounds: lifetime_names(&predicate.bounds),
                },
                _ => unreachable!(
                    "`supported_syntax` rejects other predicates before the visitor runs"
                ),
            })
            .collect()
    }

    // Move extract_docstring and extract_attributes to attribute_processing.rs
}

fn lifetime_names<'a>(names: impl IntoIterator<Item = &'a syn::Lifetime>) -> Vec<String> {
    let names = names.into_iter();
    names.map(|name| name.ident.to_string()).collect()
}

/// What a `use` gives a name to.
fn add_names(tree: &syn::UseTree, names: &mut Vec<Hides>) {
    match tree {
        syn::UseTree::Path(path) => match &*path.tree {
            syn::UseTree::Name(own) if own.ident == "self" => {
                names.push(Hides::Name(path.ident.to_string()));
            }
            tree => add_names(tree, names),
        },
        syn::UseTree::Group(group) => {
            for tree in &group.items {
                add_names(tree, names);
            }
        }
        syn::UseTree::Glob(_) => names.push(Hides::Any),
        // `a::{self}`
        syn::UseTree::Name(own) if own.ident == "self" => names.push(Hides::Any),
        syn::UseTree::Name(own) => names.push(Hides::Name(own.ident.to_string())),
        syn::UseTree::Rename(own) => names.push(Hides::Name(own.rename.to_string())),
    }
}
