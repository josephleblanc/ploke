//! Makes nodes of the items of a file in edition 2015, which `syn` 1 reads.
//!
//! This is no copy by mistake. `syn` 2 refuses code that edition 2015 allows: `Arc<Fn(&A) + Send>` without `dyn`, and `async`,
//! `dyn` and `try` as names (tried with 2.0.100 and 2.0.119; 3.0.15 is the same). So these files need `syn` 1. Its syntax trees
//! are other types than those of `syn` 2, and a visitor is written for one of them. So there are two visitors, and a change to
//! one of them mostly belongs in the other one too: `code_visitor.rs`.
//!
//! What else was considered, and why it was turned down:
//! `docs/active/bugs/2026-04-10-syn-2-fails-on-rust-2015-bare-trait-objects.md`.

// TODO: Consider using a builder pattern for these nodes. The way we repeat code for the
// ImportNodeIds is just so painful.
// TODO: Start moving the logic for processing secondary/associated nodes into their own
// visit_item_* methods,
// e.g.
// fn visit_trait_item_fn(&mut self, i: &'ast syn1::TraitItemFn)
// fn visit_trait_item_const(&mut self, i: &'ast syn1::TraitItemConst)
// fn visit_impl_item_fn(&mut self, i: &'ast syn1::ImplItemFn)
// fn visit_impl_item_const(&mut self, i: &'ast syn1::ImplItemConst)

use super::MadePlace;
use super::assoc_items::{AssocItem, AssocItems, listed_bounds};
use super::attribute_processing_syn1::{
    convert, extract_attributes, extract_cfg_strings, extract_docstring, refused_derive,
    unclear_attribute,
};
use super::bodies::InnerItems;
use super::signatures::{ExternBlock, Signature};
use super::state::VisitorState;
use super::type_processing_syn1::{
    convert_bounds, get_or_create_trait_ref, get_or_create_type, split_bounds,
};
use crate::parser::nodes::{
    Abi, AttributeInputId, DeriveInputId, FnHeader, ForeignType, FunctionNodeId,
    GeneratesAnyNodeId, InitializerId, Variadic,
};
// NodeId wrapper types for individual node types
use crate::parser::nodes::{
    EnumNodeId, FieldNodeId, ImplNodeId, ImportNodeId, MethodNodeId, ModuleNodeId, StaticNodeId,
    StructNodeId, TraitNodeId, TypeAliasNodeId, UnionNodeId, VariantNodeId,
};
// Wrapper enums for catogories of individual node id wrapper types.
use crate::parser::nodes::{AnyNodeId, AssociatedItemNodeId, PrimaryNodeId, SecondaryNodeId};
// Nodes
use crate::parser::nodes::{
    ConstNode, EnumNode, FieldNode, FunctionNode, ImplNode, ImportNode, MacroCallOwner, MacroNode,
    MethodNode, ModuleNode, StaticNode, StructNode, TraitNode, TypeAliasNode, TypeDefNode,
    UnionNode, VariantNode,
};
// Kinds of nodes
use crate::parser::nodes::{ImportKind, ItemSpan, MacroKind, ModuleKind, ProcMacroKind};
// Imported Kinds from ploke-core
use ploke_core::ItemKind;
use ploke_mbe::DeriveInput;

// Helper function to convert syn1 visibility to our VisibilityKind
fn convert_visibility_syn1(vis: &syn1::Visibility) -> VisibilityKind {
    use syn1::Visibility;
    match vis {
        Visibility::Public(_) => VisibilityKind::Public,
        Visibility::Crate(_) => VisibilityKind::Crate,
        Visibility::Restricted(restricted) => {
            let path_segments: Vec<_> = restricted
                .path
                .segments
                .iter()
                .map(|seg| seg.ident.to_string())
                .collect();

            if path_segments.is_empty() {
                VisibilityKind::Restricted(Vec::new())
            } else if restricted.path.leading_colon.is_none()
                && path_segments.len() == 1
                && path_segments[0] == "crate"
            {
                VisibilityKind::Crate
            } else {
                VisibilityKind::Restricted(path_segments)
            }
        }
        Visibility::Inherited => VisibilityKind::Inherited,
    }
}

use crate::parser::code::lower::can_have_impl;
use crate::parser::expand::{CallKind, Entered, Entry, Hides, Marks, Source, Step};
use crate::parser::nodes::local_statics;
use crate::parser::relations::*;
use crate::parser::types::{GenericParamNode, *};
use crate::parser::visitor::calculate_cfg_hash_bytes;

use crate::error::CodeVisitorError; // Import the new error type
use crate::parser::utils::{
    convert_abi_syn1_to_syn2, convert_generics_syn1_to_syn2, convert_type_syn1_to_syn2,
    variadic_param,
};
use crate::utils::LogStyleDebug;
use crate::utils::logging::LogErrorConversion as _;
use colored::*;
use itertools::Itertools;
use quote::ToTokens;
use std::ops::Range;
use syn1::spanned::Spanned;
use syn1::{
    ItemEnum, ItemFn, ItemImpl, ItemStruct, ItemTrait,
    visit::{self, Visit},
};
use tracing::{error, trace}; // Import error macro

pub struct CodeVisitor<'a> {
    state: &'a mut VisitorState,
}

const VISITOR_TARGET_TRACE: &str = "visitor_trace"; // Define log target for trace logs
const VISITOR_TARGET_STACK_TRACE: &str = "stack_trace";

/// A function of a module, or one of an `extern` block, which has no body.
struct FunctionItem<'a> {
    attrs: &'a [syn1::Attribute],
    vis: &'a syn1::Visibility,
    sig: &'a syn1::Signature,
    body: Option<String>,
    code: Option<&'a syn1::Block>,
    span: ItemSpan,
    tokens: proc_macro2::TokenStream,
    block: Option<ExternBlock<'a>>,
}

impl FunctionItem<'_> {
    fn cfgs(&self) -> Vec<String> {
        let of_block = self.block.map_or(&[][..], |block| block.cfgs);
        [of_block, &extract_cfg_strings(self.attrs)].concat()
    }
}

/// A static of a module, or one of an `extern` block, which has no value.
struct StaticItem<'a> {
    attrs: &'a [syn1::Attribute],
    vis: &'a syn1::Visibility,
    name: &'a syn1::Ident,
    ty: &'a syn1::Type,
    is_mutable: bool,
    value: Option<String>,
    span: ItemSpan,
    tokens: proc_macro2::TokenStream,
    /// The conditions on the `extern` block.
    block_cfgs: &'a [String],
}

impl StaticItem<'_> {
    fn cfgs(&self) -> Vec<String> {
        [self.block_cfgs, &extract_cfg_strings(self.attrs)].concat()
    }
}

impl<'a> CodeVisitor<'a> {
    pub fn new(state: &'a mut VisitorState) -> Self {
        Self { state }
    }

    /// See [`VisitorState::signature`].
    fn signature(&mut self, signature: &syn1::Signature) -> Signature {
        let syn1::Signature {
            constness,
            asyncness,
            unsafety,
            abi,
            fn_token: _,
            ident: _,
            generics,
            paren_token: _,
            inputs,
            variadic,
            output,
        } = signature;
        let attributes = super::attribute_processing::fn_arg_attributes_syn1;
        let mut parameters = Vec::new();
        let named = variadic_param(signature);
        let inputs = inputs.iter().take(inputs.len() - named.iter().len());
        for argument in self.active(inputs, attributes) {
            parameters.extend(self.process_fn_arg_syn1(argument));
        }
        let return_type = match output {
            syn1::ReturnType::Default => None,
            syn1::ReturnType::Type(_, ty) => Some(get_or_create_type(self.state, ty)),
        };
        let variadic = variadic.as_ref().and_then(|variadic| {
            let syn1::Variadic { attrs, dots: _ } = variadic;
            let attrs = named.map_or(attrs, |named| &named.attrs);
            let name = named.and_then(|named| match &*named.pat {
                syn1::Pat::Ident(pattern) => Some(pattern.ident.to_string()),
                syn1::Pat::Wild(_) => Some("_".to_string()),
                _ => None,
            });
            self.is_active(attrs).then_some(Variadic { name })
        });
        Signature {
            header: FnHeader {
                is_const: constness.is_some(),
                is_async: asyncness.is_some(),
                is_unsafe: unsafety.is_some(),
                abi: abi.as_ref().map(convert_abi_syn1_to_syn2).as_ref().into(),
            },
            parameters,
            variadic,
            return_type,
            generic_params: self.process_generics_syn1(generics),
            where_predicates: self.process_where_predicates_syn1(generics),
        }
    }

    // Process function arguments for syn1 compatibility
    fn process_fn_arg_syn1(
        &mut self,
        arg: &syn1::FnArg,
    ) -> Option<crate::parser::nodes::ParamData> {
        use syn1::{FnArg, Pat, PatIdent, PatType};

        match arg {
            FnArg::Typed(PatType { pat, ty, .. }) => {
                // Get the TypeId for the parameter's type
                let type_id = get_or_create_type(self.state, ty);

                // Extract parameter name and mutability from the pattern
                let (name, is_mutable) = match &**pat {
                    Pat::Ident(PatIdent {
                        ident, mutability, ..
                    }) => (Some(ident.to_string()), mutability.is_some()),
                    _ => (None, false), // Handle other patterns like tuple/struct destructuring if needed
                };

                Some(crate::parser::nodes::ParamData {
                    // `self: Box<Self>` is no receiver in `syn` 1.
                    is_self: name.as_deref() == Some("self"),
                    name,
                    type_id,
                    is_mutable,
                })
            }
            FnArg::Receiver(receiver) => {
                let type_source = if let Some((_and_token, lifetime)) = &receiver.reference {
                    let lifetime = lifetime
                        .as_ref()
                        .map(|lt| format!("{} ", lt.to_token_stream()))
                        .unwrap_or_default();
                    let mutability = if receiver.mutability.is_some() {
                        "mut "
                    } else {
                        ""
                    };
                    format!("&{lifetime}{mutability}Self")
                } else {
                    "Self".to_string()
                };
                let self_type = syn1::parse_str::<syn1::Type>(&type_source)
                    .expect("constructed syn1 receiver type should parse");
                let type_id = get_or_create_type(self.state, &self_type);

                Some(crate::parser::nodes::ParamData {
                    name: Some("self".to_string()),
                    type_id,
                    is_mutable: receiver.mutability.is_some(),
                    is_self: true,
                })
            }
        }
    }

    /// The part that associated consts and associated types share. `item` is the whole of one.
    fn assoc_item(
        &mut self,
        name: &syn1::Ident,
        attrs: &[syn1::Attribute],
        visibility: VisibilityKind,
        item: &(impl ToTokens + syn1::spanned::Spanned),
    ) -> AssocItem {
        AssocItem {
            name: name.to_string(),
            span: self.state.item_span(item.span().byte_range()),
            visibility,
            attributes: extract_attributes(attrs),
            docstring: extract_docstring(attrs),
            cfgs: self.state.with_call_cfgs(extract_cfg_strings(attrs)),
            tracking_hash: self.state.generate_tracking_hash(&item.to_token_stream()),
        }
    }

    fn process_generics_syn1(&mut self, generics: &syn1::Generics) -> Vec<GenericParamNode> {
        let attributes = super::attribute_processing::generic_param_attributes_syn1;
        let mut generics = generics.clone();
        let params = generics.params.clone();
        generics.params = self.active(params.iter(), attributes).cloned().collect();
        let generics = convert_generics_syn1_to_syn2(&generics);
        self.state.process_generics(&generics)
    }

    fn process_where_predicates_syn1(&mut self, generics: &syn1::Generics) -> Vec<WherePredicate> {
        let generics = convert_generics_syn1_to_syn2(generics);
        self.state.process_where_predicates(&generics)
    }

    /// What stands in front of `first`, if it is the first name of a `use` or of a part of one in braces.
    fn start_in_use(&self, first: &syn1::Ident, path: &mut Vec<String>) {
        if path.is_empty() {
            let start = first.span().byte_range().start;
            let front = self.state.front_in_use(&first.to_string(), start);
            path.extend(front.words());
        }
    }

    // Helper method to extract path segments from a use tree
    // Needs cfg_bytes passed down from visit_item_use
    /// Recursively processes a `syn1::UseTree` to extract `ImportNode`s.
    ///
    /// Returns a `Result` containing a `Vec` of `ImportNode`s or a `CodeVisitorError`
    /// if registration fails for any item within the tree.
    fn process_use_tree(
        &mut self,
        tree: &syn1::UseTree,
        // Accept base_path by value (Vec<String>)
        mut base_path: Vec<String>,
        cfg_bytes: Option<&[u8]>,
        vis_kind: &VisibilityKind,
    ) -> Result<Vec<ImportNode>, CodeVisitorError> {
        // Fully recursive approach: each match arm returns the result directly.

        match tree {
            syn1::UseTree::Path(path) => {
                self.start_in_use(&path.ident, &mut base_path);
                // Push the current segment onto the path and recurse.
                base_path.push(path.ident.to_string());
                // The result of the recursive call is the result for this path segment.
                self.process_use_tree(&path.tree, base_path, cfg_bytes, vis_kind)
            }
            syn1::UseTree::Name(name) => {
                // Base case: A specific item is being imported.
                let mut full_path = base_path; // Take ownership
                self.start_in_use(&name.ident, &mut full_path);
                let use_name = name.ident.to_string();
                let mut is_self_import = false;

                let span = self.state.item_span(name.span().byte_range());

                let checked_name = if use_name == "self" {
                    is_self_import = true;
                    full_path.last().cloned().unwrap_or_default() // Handle empty path case
                } else {
                    full_path.push(use_name.clone());
                    use_name // This is the visible name in this case
                };

                // Synthetic import IDs hash a full-path key (not the visible binding name) so
                // distinct imports that share a leaf (e.g. `io::Result` vs `fmt::Result`) stay unique.
                let id_key = if is_self_import {
                    format!("{}::{{self}}", full_path.join("::"))
                } else {
                    full_path.join("::")
                };

                // Register the new node ID (but don't get parent ID, handled later)
                let registration_result = self.register_repeatable(
                    &id_key,
                    ItemKind::Import,
                    cfg_bytes, // Pass down received cfg_bytes
                );
                // Check if registration failed
                if registration_result.is_none() {
                    let err = CodeVisitorError::RegistrationFailed {
                        item_name: checked_name.clone(),
                        item_kind: ItemKind::Import,
                    };
                    // Log the error before returning
                    error!(target: VISITOR_TARGET_TRACE, "{}", err);
                    return Err(err);
                }
                // If registration succeeded, unwrap and proceed
                let (import_any_id, _) = registration_result.unwrap();
                let import_typed_id: ImportNodeId = import_any_id.try_into().map_err(|e| {
                    // Use the logging trait method
                    self.state
                        .log_import_id_conversion_error(&checked_name, &full_path, e);
                    // Return the specific CodeVisitorError variant
                    CodeVisitorError::IdConversionFailed {
                        item_name: checked_name.clone(),
                        item_kind: ItemKind::Import,
                        expected_type: "ImportNodeId",
                        source_error: e,
                    }
                })?; // Use ? to propagate the error

                let import_node = ImportNode {
                    id: import_typed_id,
                    source_path: full_path,
                    kind: ImportKind::UseStatement(vis_kind.to_owned()),
                    visible_name: checked_name,
                    original_name: None,
                    is_glob: false,
                    span,
                    is_self_import,
                    attributes: Vec::new(), // set at the ItemUse level, as the next two
                    docstring: None,
                    cfgs: Vec::new(),
                };
                // Return a Vec containing just this single import node.
                Ok(vec![import_node])
            }
            syn1::UseTree::Rename(rename) => {
                // Base case: Renaming an imported item.
                let original_name = rename.ident.to_string();
                let visible_name = rename.rename.to_string(); // The 'as' name

                let span = self.state.item_span(rename.span().byte_range());

                let mut source_path = base_path; // Take ownership
                self.start_in_use(&rename.ident, &mut source_path);
                source_path.push(original_name.clone());

                // Full source path disambiguates `use a::X as Y` vs `use b::X as Y`; append the
                // visible binding so two renames of the same path (`as A` vs `as B`) stay distinct.
                let id_key = format!("{}::{}", source_path.join("::"), visible_name);
                // `a::{self as b}` is the module `a`, as `a::{self}` is.
                let is_self_import = original_name == "self" && source_path.len() > 1;
                if is_self_import {
                    source_path.pop();
                }
                let original_name = source_path.last().cloned();

                // Register using a path-qualified key (not the visible binding alone).
                let registration_result = self.register_repeatable(
                    &id_key,
                    ItemKind::Import,
                    cfg_bytes, // Pass down received cfg_bytes
                );
                // Check if registration failed
                if registration_result.is_none() {
                    let err = CodeVisitorError::RegistrationFailed {
                        item_name: visible_name.clone(),
                        item_kind: ItemKind::Import,
                    };
                    error!(target: VISITOR_TARGET_TRACE, "{}", err);
                    return Err(err);
                }
                let (import_any_id, _) = registration_result.unwrap();
                let import_node_id: ImportNodeId = import_any_id.try_into().map_err(|e| {
                    // Use the logging trait method
                    self.state
                        .log_import_id_conversion_error(&visible_name, &source_path, e);
                    // Return the specific CodeVisitorError variant
                    CodeVisitorError::IdConversionFailed {
                        item_name: visible_name.clone(),
                        item_kind: ItemKind::Import,
                        expected_type: "ImportNodeId",
                        source_error: e,
                    }
                })?; // Use ? to propagate the error

                let import_node = ImportNode {
                    id: import_node_id,
                    source_path,
                    kind: ImportKind::UseStatement(vis_kind.to_owned()),
                    visible_name,
                    original_name, // The original name before 'as'
                    is_glob: false,
                    span,
                    is_self_import,
                    attributes: Vec::new(), // set at the ItemUse level, as the next two
                    docstring: None,
                    cfgs: Vec::new(),
                };
                // Return a Vec containing just this single import node.
                Ok(vec![import_node])
            }
            syn1::UseTree::Glob(glob) => {
                // Base case: A glob import.
                // NOTE: Previously the '*" glob was being replaced with the str, "<glob>", for ID
                // generation, but this doesn't really make any sense, especially if the original
                // name is not differentiated. Instead, we will just use the "*" as the name, and
                // then if we run into issues later, we can use a replacement and store the "*" as
                // the `original_name`.
                // WARN: Using a simple "*" for the name, as we did previously, leads to id
                // collisions among globs in the same module path. Instead we need to use the
                // entire path of the glob import. `full_path_string` is the canonical synthetic-ID input.
                let mut full_path_string = base_path.join("::");
                full_path_string.push_str("::*");
                let registration_result = self.register_repeatable(
                    &full_path_string, // Use the literal "*" glob symbol directly.
                    ItemKind::Import,
                    cfg_bytes, // Pass down received cfg_bytes
                );
                // Check if registration failed
                if registration_result.is_none() {
                    let mut glob_name_err_msg = base_path.clone();
                    glob_name_err_msg.push("*".to_string());
                    let err = CodeVisitorError::RegistrationFailed {
                        item_name: glob_name_err_msg.join("::"),
                        item_kind: ItemKind::Import,
                    };
                    error!(target: VISITOR_TARGET_TRACE, "{}", err);
                    return Err(err);
                }
                let (import_any_id, _) = registration_result.unwrap();
                // Convert AnyNodeId to the specific ImportNodeId
                let import_typed_id: ImportNodeId = import_any_id.try_into().map_err(|e| {
                    // Use the logging trait method
                    self.state
                        .log_import_id_conversion_error("<glob>", &base_path, e); // Use placeholder and base_path
                    // Return the specific CodeVisitorError variant
                    CodeVisitorError::IdConversionFailed {
                        item_name: "<glob>".to_string(),
                        item_kind: ItemKind::Import,
                        expected_type: "ImportNodeId",
                        source_error: e,
                    }
                })?; // Use ? to propagate the error

                // Use the original base_path
                let full_path = base_path; // Take ownership

                // Construct ImportNode directly, removing ImportNode
                let import_node = ImportNode {
                    id: import_typed_id, // Use the typed ID
                    source_path: full_path,
                    kind: ImportKind::UseStatement(vis_kind.to_owned()),
                    visible_name: full_path_string, // Glob imports use "*" as the visible name placeholder
                    original_name: None,
                    is_glob: true,
                    span: self.state.item_span(glob.span().byte_range()),
                    is_self_import: false,
                    attributes: Vec::new(), // set at the ItemUse level, as the next two
                    docstring: None,
                    cfgs: Vec::new(),
                };

                // Return a Vec containing just this single import node.
                Ok(vec![import_node]) // Return the directly constructed node
            }
            syn1::UseTree::Group(group) => {
                // Recursive case: A group import like `use std::{fs, io};`
                let mut group_imports = Vec::new();
                for item in &group.items {
                    // Recursively process each item within the group.
                    // Crucially, clone `base_path` for each recursive call,
                    // as they represent different branches from the same base.
                    match self.process_use_tree(item, base_path.clone(), cfg_bytes, vis_kind) {
                        Ok(item_imports) => group_imports.extend(item_imports),
                        Err(e) => return Err(e), // Propagate the first error encountered.
                    }
                }
                // Return the aggregated imports from all items in the group.
                Ok(group_imports)
            }
        }
    }

    fn debug_mod_stack(&mut self) {
        // The text below lists every module so far, and this runs for each `mod` line.
        if !tracing::enabled!(target: VISITOR_TARGET_TRACE, tracing::Level::TRACE) {
            return;
        }
        if let Some(current_mod) = self.state.code_graph.modules.last() {
            let modules: Vec<(String, String)> = self // Changed to String tuples for display
                .state
                .code_graph
                .modules
                .iter() // Add .iter() here
                .map(|m| (m.id.to_string(), m.name.clone())) // Convert ID to string
                .collect();

            // Adjusted to only show first/last 3 items. This field gets a bit big and might not be
            // very helful for debugging (long lists of Uuids clutter everything), but maybe the
            // first/last 3 will be helpful.
            // Might want to switch it back to old version depending on usefulness
            let items_str = current_mod
                .items()
                .map(|items| {
                    items
                        .iter()
                        // new lines for condensed items
                        .take(3)
                        .chain(current_mod.items().into_iter().rev().take(3).flatten())
                        // end new condensed items changes
                        .map(|id| id.log_id_debug())
                        .join(", ")
                })
                .unwrap_or_else(|| "<None>".to_string());

            trace!(target: VISITOR_TARGET_TRACE, "{}", "--- Module Stack Debug ---".dimmed());
            trace!(target: VISITOR_TARGET_TRACE, "  Current Mod: {} ({})", current_mod.name.cyan(), current_mod.id.to_string().magenta());
            trace!(target: VISITOR_TARGET_TRACE, "  Items: [{}]", items_str);
            trace!(target: VISITOR_TARGET_TRACE, "  All Modules: {:?}", modules); // Keep this simple for now
            trace!(target: VISITOR_TARGET_TRACE, "{}", "--------------------------".dimmed());
        }
    }

    #[allow(dead_code, reason = "Useful for debugging")]
    fn debug_mod_stack_push(&mut self, name: String, pr_id: PrimaryNodeId) {
        if let Some(current_mod) = self
            .state
            .code_graph
            .modules // Remove extra .code_graph.modules
            .iter()
            .find(|m| m.items().is_some_and(|items| items.contains(&pr_id)))
        {
            let items_str = current_mod
                .items()
                .map(|items| {
                    items
                        .iter()
                        .map(|id| id.to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_else(|| "<None>".to_string());

            trace!(target: VISITOR_TARGET_STACK_TRACE, "  [PUSH ITEM] Mod: {} -> Item: {} ({}) | Items now: [{}]",
                current_mod.name.cyan(),
                name.yellow(),
                pr_id.to_string().magenta(),
                items_str.dimmed()
            );
        } else {
            // Log warning instead of panic
            tracing::warn!(target: VISITOR_TARGET_TRACE, "Could not find containing module for node with name {}, id {}", name, pr_id);
        }
    }
    // Removed #[cfg(feature = "verbose_debug")]
    fn debug_new_id(&mut self, name: &str, node_id: AnyNodeId) {
        if let Some(current_mod) = self.state.code_graph.modules.last() {
            trace!(target: VISITOR_TARGET_TRACE, "  [NEW ID] In Mod: {} -> Item: {} ({})",
                current_mod.name.cyan(),
                name.yellow(),
                node_id.to_string().magenta()
            );
        }
    }
    // Removed #[cfg(feature = "verbose_debug")]
    fn log_push(&self, stack_name: &str, stack: &[String]) {
        trace!(target: VISITOR_TARGET_STACK_TRACE, "  [PUSH STACK] {}: {} -> {:?}",
            stack_name.blue(),
            stack.last().unwrap_or(&"<empty>".to_string()).green(),
            stack
        );
    }

    // Removed #[cfg(feature = "verbose_debug")]
    fn log_pop(&self, stack_name: &str, popped: Option<String>, stack: &[String]) {
        trace!(target: VISITOR_TARGET_STACK_TRACE, "  [POP STACK] {}: {} -> {:?}",
            stack_name.blue(),
            popped.unwrap_or("<empty>".to_string()).red(),
            stack
        );
    }
    /// Visits the items of a const or static whose value is a block. Items deeper in the value are in
    /// executable code, which is not part of the graph (ADR-024).
    /// Visits the items of a const or static whose value is a block, then those deeper in the value.
    fn visit_items_of_value(&mut self, value: &syn1::Expr, inner: InnerItems, cfgs: &[String]) {
        let syn1::Expr::Block(value) = value else {
            return self.visit_inner(inner, cfgs);
        };
        self.state.enter_block();
        self.visit_statements(&value.block.stmts);
        self.visit_inner(inner, cfgs);
        self.state.leave_block();
    }

    /// The code was read again by `syn` 2, and its visitor goes on.
    fn visit_inner(&mut self, inner: InnerItems, cfgs: &[String]) {
        super::code_visitor::CodeVisitor::new(self.state).visit_inner(inner, cfgs);
    }

    fn visit_statements(&mut self, statements: &[syn1::Stmt]) {
        for statement in statements {
            match statement {
                syn1::Stmt::Item(item) => self.visit_item(item),
                syn1::Stmt::Expr(syn1::Expr::Macro(call))
                | syn1::Stmt::Semi(syn1::Expr::Macro(call), _) => {
                    let range = call.span().byte_range();
                    self.record_macro_call(&call.attrs, &call.mac, range, None);
                }
                _ => {}
            }
        }
    }

    fn record_type(&mut self, item: &syn1::Item) {
        if let Some((name, visibility, attributes)) = type_item(item) {
            let visibility = convert_visibility_syn1(visibility);
            self.state
                .record_type(name.to_string(), visibility, &convert(attributes));
        }
    }

    /// Lets an item wait if there are macro calls in its types that are not expanded yet. `list`: where the items
    /// are that `made_file` put into this one.
    fn waits_for_types(&mut self, item: &syn1::Item, list: Option<MadePlace>) -> bool {
        if !self.state.types.are_here {
            return false;
        }
        let calls =
            super::type_calls::in_item_syn1(item, &self.state.active_cfg, &self.state.decided);
        if self.state.has_types_of(&calls) {
            return false;
        }
        if let Some(place) = list {
            self.state.wait_for_types(calls, place, None, None);
            return true;
        }
        let scope = self.state.current_primary_defn_scope.last().copied();
        let Some(owner) = scope.and_then(MacroCallOwner::in_scope) else {
            return false;
        };
        let repeatable = match item {
            syn1::Item::Impl(item) => {
                Some((name_impl(item, self.state), ItemKind::Impl, &item.attrs))
            }
            syn1::Item::Const(item) if item.ident == "_" => {
                Some(("_".to_string(), ItemKind::Const, &item.attrs))
            }
            _ => None,
        };
        let reserved = repeatable.map(|(name, kind, attributes)| {
            let cfgs = extract_cfg_strings(attributes);
            self.state.reserve_node_id(&name, kind, cfgs)
        });
        let place = MadePlace {
            owner,
            in_extern_block: false,
        };
        let start = self.state.new_words.start_of(&item.to_token_stream());
        let range = start..item.span().byte_range().end;
        self.state
            .wait_for_types(calls, place, Some(range), reserved);
        true
    }

    /// Visits what a macro call made. Around a list that is not one of items stands the item that
    /// `made_file` put there.
    pub(super) fn visit_made(&mut self, made: &syn1::File, place: MadePlace) {
        let is_list = matches!(
            place.owner,
            MacroCallOwner::Impl(_) | MacroCallOwner::Trait(_)
        ) || place.in_extern_block;
        if is_list && self.waits_for_types(&made.items[0], Some(place)) {
            return;
        }
        match (place.owner, &made.items[..]) {
            (MacroCallOwner::Impl(id), [syn1::Item::Impl(around)]) => {
                let items = self.impl_items(&around.items);
                self.state.add_impl_items(id, items);
            }
            (MacroCallOwner::Trait(id), [syn1::Item::Trait(around)]) => {
                let mut traits = self.state.code_graph.traits.iter().rev();
                let node = traits
                    .find(|node| node.id == id)
                    .expect("the visitor made it");
                let (visibility, types) = (node.visibility.clone(), node.assoc_types.len());
                let items = self.trait_items(&around.items, &visibility, types);
                self.state.add_trait_items(id, items);
            }
            (
                MacroCallOwner::Initializer(_) | MacroCallOwner::Code(_),
                [syn1::Item::Const(around)],
            ) => {
                if let syn1::Expr::Block(value) = &*around.expr {
                    self.visit_statements(&value.block.stmts);
                }
            }
            _ => self.visit_file(made),
        }
    }

    fn impl_items(&mut self, items: &[syn1::ImplItem]) -> AssocItems {
        let mut methods = Vec::new();
        let mut assoc_consts = Vec::new();
        let mut assoc_types = Vec::new();
        for item in items {
            let attributes = super::attribute_processing_syn1::impl_item_attributes(item);
            self.is_left_open(attributes, item);
        }
        for item in self.active(
            items.iter(),
            super::attribute_processing_syn1::impl_item_attributes,
        ) {
            if let Some((kind, name)) = named_impl_item(item) {
                let attributes = super::attribute_processing_syn1::impl_item_attributes(item);
                if self.is_renamed(kind, name, attributes, &[], item) {
                    continue;
                }
            }
            // for (item, i) in item_impl.items.iter().zip(u8::MIN..u8::MAX) {
            //     // NOTE: There are NO other match arms or if-let chains here
            //     //       to handle syn1::ImplItem::Const or syn1::ImplItem::Type
            // Note: In syn1, ImplItem::Method is the equivalent of syn2's ImplItem::Fn
            if let syn1::ImplItem::Method(method) = item {
                let method_name = method.sig.ident.to_string();
                // NOTE: We may not actually want to change this to the above enumerated loop,
                // since we shouldn't ever have a situation in which the same impl block has the
                // same name repeat for each method.
                // let method_name = method.sig.ident.to_string();
                // let mut method_name: String = method
                //     .sig
                //     .ident
                //     .to_string()
                //     .chars()
                //     .chain("unnamed_method".chars())
                //     .chain(impl_name.as_str().chars())
                //     .collect();
                // method_name.push(i.into());

                // --- CFG Handling for Method (Raw Strings) ---
                let method_scope_cfgs = self.state.current_scope_cfgs.clone(); // Inherited scope
                let method_item_cfgs = self.state.with_call_cfgs(
                    super::attribute_processing_syn1::extract_cfg_strings(&method.attrs),
                );
                let method_provisional_effective_cfgs: Vec<String> = method_scope_cfgs
                    .iter()
                    .cloned()
                    .chain(method_item_cfgs.iter().cloned())
                    .collect();
                let method_cfg_bytes = calculate_cfg_hash_bytes(&method_provisional_effective_cfgs);
                // --- End CFG Handling ---

                // Generate base ID for the method
                // Methods are contained within the impl, not directly in the module.
                // ANCHOR: method_from_impl_node
                let method_any_id = self.state.generate_synthetic_node_id(
                    &method_name,
                    ItemKind::Method, // Use Method kind
                    method_cfg_bytes.as_deref(),
                );

                self.debug_new_id(&method_name, method_any_id); // Now uses trace!

                // Convert method ID and push scope
                let method_typed_id: MethodNodeId = method_any_id.try_into().unwrap();
                self.push_assoc_scope(
                    &method_name,
                    AssociatedItemNodeId::from(method_typed_id), // Use AssociatedItemNodeId for scope
                    &self.state.current_scope_cfgs.clone(),
                );

                let Signature {
                    header,
                    parameters,
                    variadic,
                    return_type,
                    generic_params,
                    where_predicates,
                } = self.signature(&method.sig);

                // Pop the method's ID from the scope stack AFTER processing its types/generics
                // Use helper function for logging
                self.pop_assoc_scope(&method_name);

                // Extract doc comments and other attributes for methods
                let docstring = extract_docstring(&method.attrs);
                let attributes = extract_attributes(&method.attrs);

                // Extract method body as a string. `syn` 1 has a block for `fn name(&self);` too.
                let has_body = !super::supported_syntax::is_without_body_syn1(method);
                let body = (has_body && !self.state.source.is_derived())
                    .then(|| self.state.source_text(&method.block));

                // Create info struct and then the node
                let method_node_id = method_any_id.try_into().unwrap();
                let method_node = MethodNode {
                    id: method_node_id,
                    name: method_name.clone(),
                    span: self.state.item_span(method.span().byte_range()),
                    visibility: convert_visibility_syn1(&method.vis),
                    header,
                    parameters,
                    variadic,
                    return_type,
                    generic_params,
                    where_predicates,
                    attributes,
                    docstring,
                    body,
                    tracking_hash: Some(
                        self.state.generate_tracking_hash(&method.to_token_stream()),
                    ),
                    cfgs: method_item_cfgs,
                };
                if has_body {
                    let (id, span) = (method_node.id, method_node.span);
                    let inner = self
                        .state
                        .read_body_syn1(id, span, &method.sig, &method.block);
                    self.visit_inner(inner, &method_provisional_effective_cfgs);
                }
                methods.push(method_node);
                self.record_attributes(method_node_id, &method.attrs, &[]);
                // ANCHOR_END: method_from_impl_node
            }
            if let syn1::ImplItem::Verbatim(_) = item {
                self.state.record_unread_item(item);
            }
            if let syn1::ImplItem::Macro(call) = item {
                self.record_macro_call(&call.attrs, &call.mac, call.span().byte_range(), None);
            }
            if let syn1::ImplItem::Const(item) = item {
                let visibility = convert_visibility_syn1(&item.vis);
                let common = self.assoc_item(&item.ident, &item.attrs, visibility, item);
                let ty = convert_type_syn1_to_syn2(&item.ty);
                let value = Some(self.state.source_text(&item.expr));
                let node = self.state.assoc_const(common, &ty, value);
                let inner = self.state.read_value_syn1(node.id, node.span, &item.expr);
                let cfgs = [&self.state.current_scope_cfgs[..], &node.cfgs].concat();
                self.visit_inner(inner, &cfgs);
                self.record_attributes(node.id, &item.attrs, &[]);
                assoc_consts.push(node);
            }
            if let syn1::ImplItem::Type(item) = item {
                let visibility = convert_visibility_syn1(&item.vis);
                let common = self.assoc_item(&item.ident, &item.attrs, visibility, item);
                let generics = convert_generics_syn1_to_syn2(&item.generics);
                let ty = convert_type_syn1_to_syn2(&item.ty);
                let none = syn::punctuated::Punctuated::new();
                let (node, _) = self.state.assoc_type(common, &generics, &none, Some(&ty));
                self.record_attributes(node.id, &item.attrs, &[]);
                assoc_types.push(node);
            }
        }
        AssocItems {
            methods,
            consts: assoc_consts,
            types: assoc_types,
            type_bounds: Vec::new(),
        }
    }

    /// `types_before`: how many associated types the trait has already.
    fn trait_items(
        &mut self,
        items: &[syn1::TraitItem],
        visibility: &VisibilityKind,
        types_before: usize,
    ) -> AssocItems {
        let mut methods = Vec::new();
        let mut assoc_consts = Vec::new();
        let mut assoc_types = Vec::new();
        let mut type_bounds = Vec::new();
        for item in items {
            let attributes = super::attribute_processing_syn1::trait_item_attributes(item);
            self.is_left_open(attributes, item);
        }
        for item in self.active(
            items.iter(),
            super::attribute_processing_syn1::trait_item_attributes,
        ) {
            if let Some((kind, name)) = named_trait_item(item) {
                let attributes = super::attribute_processing_syn1::trait_item_attributes(item);
                if self.is_renamed(kind, name, attributes, &[], item) {
                    continue;
                }
            }
            if let syn1::TraitItem::Method(method) = item {
                let method_name = method.sig.ident.to_string();

                // --- CFG Handling for Trait Method (Raw Strings) ---
                let method_scope_cfgs = self.state.current_scope_cfgs.clone(); // Inherited scope
                let method_item_cfgs = self.state.with_call_cfgs(
                    super::attribute_processing_syn1::extract_cfg_strings(&method.attrs),
                );
                let method_provisional_effective_cfgs: Vec<String> = method_scope_cfgs
                    .iter()
                    .cloned()
                    .chain(method_item_cfgs.iter().cloned())
                    .collect();
                let method_cfg_bytes = calculate_cfg_hash_bytes(&method_provisional_effective_cfgs);
                // --- End CFG Handling ---

                // Generate base ID for the method definition within the trait
                // ANCHOR: method_from_trait_node
                let method_any_id = self.state.generate_synthetic_node_id(
                    &method_name,
                    ItemKind::Method, // Use Method kind
                    method_cfg_bytes.as_deref(),
                );

                self.debug_new_id(&method_name, method_any_id); // Now uses trace!

                let method_node_id: MethodNodeId = method_any_id.try_into().unwrap();
                // Push the method's base ID onto the scope stack BEFORE processing its types/generics
                // Methods don't introduce a new CFG scope, pass current (trait's) scope cfgs
                self.push_assoc_scope(
                    // TODO: Update the `CodeVisitor` to have another field for associated node id
                    // for scope management. See comment on `&variant_name,` for more info on how
                    // to update.
                    &method_name,
                    AssociatedItemNodeId::from(method_node_id),
                    &self.state.current_scope_cfgs.clone(),
                );

                let Signature {
                    header,
                    parameters,
                    variadic,
                    return_type,
                    generic_params,
                    where_predicates,
                } = self.signature(&method.sig);

                // Pop the method's ID from the scope stack AFTER processing its types/generics
                // Use helper function for logging
                self.pop_assoc_scope(&method_name);

                // Extract doc comments and other attributes for methods
                let docstring = extract_docstring(&method.attrs);
                let attributes = extract_attributes(&method.attrs);

                // Extract method body if available (trait methods may have default implementations)
                let body = method
                    .default
                    .as_ref()
                    .map(|block| self.state.source_text(block));

                let method_node_id = method_any_id.try_into().unwrap();
                // Construct MethodNode directly
                let method_node = MethodNode {
                    id: method_node_id, // Use typed ID (assuming method_typed_id is defined earlier)
                    name: method_name,
                    span: self.state.item_span(method.span().byte_range()),
                    visibility: visibility.clone(), // Trait items inherit trait visibility
                    header,
                    parameters,
                    variadic,
                    return_type,
                    generic_params,
                    where_predicates,
                    attributes,
                    docstring,
                    body,
                    tracking_hash: Some(
                        self.state
                            .generate_tracking_hash(&method.clone().to_token_stream()),
                    ),
                    cfgs: method_item_cfgs,
                };
                if let Some(block) = &method.default {
                    let (id, span) = (method_node.id, method_node.span);
                    let inner = self.state.read_body_syn1(id, span, &method.sig, block);
                    self.visit_inner(inner, &method_provisional_effective_cfgs);
                }
                methods.push(method_node);
                self.record_attributes(method_node_id, &method.attrs, &[]);
                // ANCHOR_END: method_from_trait_node
            }
            if let syn1::TraitItem::Verbatim(_) = item {
                self.state.record_unread_item(item);
            }
            if let syn1::TraitItem::Macro(call) = item {
                self.record_macro_call(&call.attrs, &call.mac, call.span().byte_range(), None);
            }
            if let syn1::TraitItem::Const(item) = item {
                let visibility = visibility.clone();
                let common = self.assoc_item(&item.ident, &item.attrs, visibility, item);
                let ty = convert_type_syn1_to_syn2(&item.ty);
                let value = item.default.as_ref().map(|(_, value)| value);
                let value = value.map(|value| self.state.source_text(value));
                let node = self.state.assoc_const(common, &ty, value);
                if let Some((_, value)) = &item.default {
                    let inner = self.state.read_value_syn1(node.id, node.span, value);
                    let cfgs = [&self.state.current_scope_cfgs[..], &node.cfgs].concat();
                    self.visit_inner(inner, &cfgs);
                }
                self.record_attributes(node.id, &item.attrs, &[]);
                assoc_consts.push(node);
            }
            if let syn1::TraitItem::Type(item) = item {
                let visibility = visibility.clone();
                let common = self.assoc_item(&item.ident, &item.attrs, visibility, item);
                let generics = convert_generics_syn1_to_syn2(&item.generics);
                let ty = item.default.as_ref();
                let ty = ty.map(|(_, ty)| convert_type_syn1_to_syn2(ty));
                let (ty, bounds) = (ty.as_ref(), convert_bounds(&item.bounds));
                let (node, bounds) = self.state.assoc_type(common, &generics, &bounds, ty);
                let index = types_before + assoc_types.len();
                type_bounds.extend(listed_bounds(index, &node.name, bounds));
                self.record_attributes(node.id, &item.attrs, &[]);
                assoc_types.push(node);
            }
        }
        AssocItems {
            methods,
            consts: assoc_consts,
            types: assoc_types,
            type_bounds,
        }
    }

    fn add_function(&mut self, item: FunctionItem<'_>) {
        let fn_name = item.sig.ident.to_string();

        // --- CFG Handling (Raw Strings) ---
        let scope_cfgs = self.state.current_scope_cfgs.clone();
        let item_cfgs = self.state.with_call_cfgs(item.cfgs());
        let provisional_effective_cfgs: Vec<String> = scope_cfgs
            .iter()
            .cloned()
            .chain(item_cfgs.iter().cloned())
            .collect();
        let cfg_bytes = calculate_cfg_hash_bytes(&provisional_effective_cfgs);
        // --- End CFG Handling ---

        // Register the new node ID and get parent module ID
        let registration_result =
            self.register_new_node_id(&fn_name, ItemKind::Function, cfg_bytes.as_deref());
        if registration_result.is_none() {
            return;
        } // Skip if parent module not found
        let (fn_any_id, parent_mod_id) = registration_result.unwrap();

        self.debug_new_id(&fn_name, fn_any_id); // Now uses trace!

        let fn_typed_id: FunctionNodeId = fn_any_id.try_into()
            .expect("Invalid State: FunctionNodeId could not be obtained from AnyNodeId generated by register_new_node_id");
        // Push the function's base ID onto the scope stack BEFORE processing types/generics
        // Use helper function for logging
        self.push_primary_scope(&fn_name, fn_typed_id.into(), &provisional_effective_cfgs);

        let Signature {
            mut header,
            parameters,
            variadic,
            return_type,
            generic_params,
            where_predicates,
        } = self.signature(item.sig);
        if let Some(block) = item.block {
            block.complete(&mut header);
        }

        // Pop the function's ID from the scope stack AFTER processing types/generics
        // Use helper function for logging
        self.pop_primary_scope(&fn_name);
        let inner = item.code.map(|code| {
            self.state
                .read_body_syn1(fn_typed_id, item.span, item.sig, code)
        });

        // Extract doc comments and other attributes
        let docstring = extract_docstring(item.attrs);
        let attributes = extract_attributes(item.attrs);

        // Create info struct and then the node
        let function_node = FunctionNode {
            id: fn_typed_id,
            name: fn_name.clone(),
            span: item.span,
            visibility: convert_visibility_syn1(item.vis),
            header,
            parameters,
            variadic,
            return_type,
            generic_params,
            where_predicates,
            attributes,
            docstring,
            body: item.body,
            tracking_hash: Some(self.state.generate_tracking_hash(&item.tokens)),
            cfgs: item_cfgs,
        };
        self.state.code_graph.functions.push(function_node);
        let of_block = item.block.map_or(&[][..], |block| block.cfgs);
        self.record_attributes(fn_typed_id, item.attrs, of_block);

        // Create and add the Contains relation
        let relation = SyntacticRelation::Contains {
            source: parent_mod_id,
            target: PrimaryNodeId::from(fn_typed_id), // Use category enum
        };
        self.state.code_graph.relations.push(relation);
        if let Some(inner) = inner {
            self.visit_inner(inner, &provisional_effective_cfgs);
        }
    }

    /// Returns the ID and the conditions that hold inside the static.
    fn add_static(&mut self, item: StaticItem<'_>) -> Option<(StaticNodeId, Vec<String>)> {
        let static_name = item.name.to_string();

        // --- CFG Handling (Raw Strings) ---
        let scope_cfgs = self.state.current_scope_cfgs.clone();
        let item_cfgs = self.state.with_call_cfgs(item.cfgs());
        let provisional_effective_cfgs: Vec<String> = scope_cfgs
            .iter()
            .cloned()
            .chain(item_cfgs.iter().cloned())
            .collect();
        let cfg_bytes = calculate_cfg_hash_bytes(&provisional_effective_cfgs);
        // --- End CFG Handling ---

        // Register the new node ID and get parent module ID
        let registration_result =
            self.register_new_node_id(&static_name, ItemKind::Static, cfg_bytes.as_deref());
        if registration_result.is_none() {
            return None;
        } // Skip if parent module not found
        let (static_any_id, parent_mod_id) = registration_result.unwrap();

        self.debug_new_id(&static_name, static_any_id); // Now uses trace!

        // Process the type (no need to push/pop scope)
        self.state.types.of_value = static_any_id.try_into().ok();
        let type_id = get_or_create_type(self.state, item.ty);
        self.state.types.of_value = None;

        // Extract doc comments and other attributes
        let docstring = extract_docstring(item.attrs);
        let attributes = extract_attributes(item.attrs);

        // Convert static ID
        let typed_static_id: StaticNodeId = static_any_id.try_into().unwrap();

        // Construct StaticNode directly
        let static_node = StaticNode {
            id: typed_static_id, // Use typed ID
            name: static_name.clone(),
            span: item.span,
            visibility: convert_visibility_syn1(item.vis),
            type_id,
            is_mutable: item.is_mutable,
            value: item.value,
            attributes,
            docstring,
            tracking_hash: Some(self.state.generate_tracking_hash(&item.tokens)),
            cfgs: item_cfgs,
        };

        // Add the static node to the graph
        self.state.code_graph.statics.push(static_node);
        self.record_attributes(typed_static_id, item.attrs, item.block_cfgs);

        // Add the Contains relation
        let contains_relation = SyntacticRelation::Contains {
            source: parent_mod_id,
            target: PrimaryNodeId::from(typed_static_id), // Use typed static ID
        };
        self.state.code_graph.relations.push(contains_relation);

        Some((typed_static_id, provisional_effective_cfgs))
    }

    /// See [`VisitorState::is_left_open`].
    fn is_left_open(&mut self, attributes: &[syn1::Attribute], item: impl ToTokens) -> bool {
        !self.state.active_cfg.is_settled() && self.state.is_left_open(&convert(attributes), item)
    }

    fn is_active(&self, attributes: &[syn1::Attribute]) -> bool {
        super::attribute_processing_syn1::should_include_item(attributes, &self.state.active_cfg)
    }

    /// The parts of an item, such as its fields, that exist in the active configuration. As in rustc, the
    /// others do not count: `struct Pair(#[cfg(off)] u8, u16)` has one field.
    fn active<'part, T>(
        &self,
        parts: impl Iterator<Item = &'part T>,
        attributes: fn(&T) -> &[syn1::Attribute],
    ) -> std::vec::IntoIter<&'part T> {
        let parts = parts.filter(|part| self.is_active(attributes(part)));
        parts.collect::<Vec<_>>().into_iter()
    }

    /// Whether a macro call makes a second item with this name, under an attribute macro. That is not expanded,
    /// and would give each its real name. So the item is recorded as a call of the attribute macro.
    fn is_renamed(
        &mut self,
        kind: ItemKind,
        name: &syn1::Ident,
        attributes: &[syn1::Attribute],
        block_cfgs: &[String],
        item: &impl syn1::spanned::Spanned,
    ) -> bool {
        if matches!(self.state.source, Source::File(_)) {
            return false;
        }
        let own = [
            block_cfgs,
            &super::attribute_processing_syn1::extract_cfg_strings(attributes),
        ]
        .concat();
        let cfgs = self.state.with_call_cfgs(own.clone());
        if !self.state.is_named_again(kind, &name.to_string(), &cfgs) {
            return false;
        }
        let Some(attribute) = unclear_attribute(attributes, &self.state.decided) else {
            return false;
        };
        if !matches!(kind, ItemKind::Struct | ItemKind::Enum | ItemKind::Union) {
            self.refuse_derive(attributes, block_cfgs);
        }
        let range = item.span().byte_range();
        let kind = CallKind::Attribute {
            path_start: attribute.bytes.start,
            index: attribute.index,
            on: None,
        };
        self.state
            .record_macro_call(attribute.names, own, range, kind);
        true
    }

    /// The derives are read with the later `syn`, for which there is one reader. It does not know what only edition
    /// 2015 has, such as a field with the name `async`.
    fn record_derives(
        &mut self,
        on: DeriveInputId,
        attributes: &[syn1::Attribute],
        item: &impl ToTokens,
    ) {
        let name = |it: &syn1::Attribute| it.path.segments.last().map(|it| it.ident.to_string());
        let is_derive = |it: &&syn1::Attribute| name(it).is_some_and(|it| it.starts_with("derive"));
        let Some(derive) = attributes.iter().find(is_derive) else {
            return;
        };
        let error = match syn::parse2(item.to_token_stream()) {
            Ok(syn::Item::Struct(item)) => {
                return self.state.record_derives(on, DeriveInput::Struct(&item));
            }
            Ok(syn::Item::Enum(item)) => {
                return self.state.record_derives(on, DeriveInput::Enum(&item));
            }
            Ok(syn::Item::Union(item)) => {
                return self.state.record_derives(on, DeriveInput::Union(&item));
            }
            Ok(_) => "it is read as another kind of item".to_string(),
            Err(error) => error.to_string(),
        };
        let cfgs = super::attribute_processing_syn1::extract_cfg_strings(attributes);
        let range = derive.span().byte_range();
        self.state.record_unread_derive(on, cfgs, range, error);
    }

    /// See [`super::state::VisitorState::record_attributes`].
    fn record_attributes(
        &mut self,
        on: impl Into<AttributeInputId>,
        attributes: &[syn1::Attribute],
        block: &[String],
    ) {
        let attributes = &super::attribute_processing_syn1::convert(attributes);
        self.state.record_attributes(on.into(), attributes, block);
    }

    /// Records a derive on what has no node, if rustc refuses it. `block` as in [`Self::record_macro_call`].
    fn refuse_derive(&mut self, attributes: &[syn1::Attribute], block: &[String]) {
        let attributes = &super::attribute_processing_syn1::convert(attributes);
        self.state.refuse_derive(None, attributes, block);
    }

    /// `block`: the conditions on the `extern` block around it.
    fn record_macro_call(
        &mut self,
        attrs: &[syn1::Attribute],
        call: &syn1::Macro,
        range: Range<usize>,
        block: Option<&[String]>,
    ) {
        if !super::attribute_processing_syn1::should_include_item(attrs, &self.state.active_cfg) {
            return;
        }
        // `::name::m!` has an empty name in front, as a `use` has.
        let start = call.path.leading_colon.map(|_| String::new()).into_iter();
        let path = call.path.segments.iter();
        let path = start.chain(path.map(|segment| segment.ident.to_string()));
        let path = path.collect();
        let cfgs = super::attribute_processing_syn1::extract_cfg_strings(attrs);
        let kind = CallKind::Rules {
            path_start: call.path.span().byte_range().start,
            argument: inside(&call.delimiter),
            in_extern_block: block.is_some(),
            has_impl: can_have_impl(call.tokens.clone()),
            statics: local_statics(call.tokens.clone()),
        };
        let cfgs = [block.unwrap_or_default(), &cfgs].concat();
        if refused_derive(attrs, &self.state.decided).is_some() {
            return self.refuse_derive(attrs, block.unwrap_or_default());
        }
        // An attribute macro gets the call, not what it makes.
        let (path, kind) = match unclear_attribute(attrs, &self.state.decided) {
            Some(attribute) => {
                let (path_start, index) = (attribute.bytes.start, attribute.index);
                let on = None;
                (
                    attribute.names,
                    CallKind::Attribute {
                        path_start,
                        on,
                        index,
                    },
                )
            }
            None => (path, kind),
        };
        self.state.record_macro_call(path, cfgs, range, kind);
    }

    /// Generates a new `NodeId::Synthetic` for the item being visited using the
    /// `VisitorState` helper and adds the new ID to the current module's item list.
    /// Returns the generated base `NodeId`. The caller is responsible for creating
    /// the appropriate `SyntacticRelation` variant.
    /// Requires the item's name, kind, and calculated CFG bytes for UUID generation.
    fn register_new_node_id(
        &mut self,
        item_name: &str,
        item_kind: ItemKind,
        cfg_bytes: Option<&[u8]>, // NEW: Accept CFG bytes
    ) -> Option<(AnyNodeId, ModuleNodeId)> {
        // TODO: Now that we have typed ids and can match on the kind of the id, we may be able to
        // locate all relation creation here. The tight coupling of id generation to relation
        // creation was set aside in favor of creating more node ids previously due to our desire
        // to keep the `Contains` relation only between the module and it's contained items. The
        // problem with generating the relations here was that we needed to use a `Contains`
        // relation for `ModuleNode`->any primary node (including other modules), and needed to
        // generate ids for, e.g. a struct FieldNode which does not have a `Contains` relation but
        // rather a `Struct`

        // Return base ID and parent ModuleNodeId
        // 1. Generate the Synthetic NodeId using the state helper, passing CFG bytes
        let node_id = self
            .state
            .generate_synthetic_node_id(item_name, item_kind, cfg_bytes); // Pass cfg_bytes
        self.register_in_module(item_name, item_kind, node_id)
    }

    /// Like `register_new_node_id`, for what Rust lets a module repeat: an impl with the same header, a `macro_rules!` and a `use`.
    fn register_repeatable(
        &mut self,
        item_name: &str,
        item_kind: ItemKind,
        cfg_bytes: Option<&[u8]>,
    ) -> Option<(AnyNodeId, ModuleNodeId)> {
        let node_id = self
            .state
            .repeatable_node_id(item_name, item_kind, cfg_bytes);
        self.register_in_module(item_name, item_kind, node_id)
    }

    fn register_in_module(
        &mut self,
        item_name: &str,
        item_kind: ItemKind,
        node_id: AnyNodeId,
    ) -> Option<(AnyNodeId, ModuleNodeId)> {
        // 2. Find the parent module based on the *current path* and add the item ID.
        let parent_module_opt = self
            .state
            .code_graph
            .modules
            .iter_mut() // Need mutable access to add to items list
            .find(|m| m.path == self.state.current_module_path); // Find module matching current path
        let parent_mod_id_opt = match parent_module_opt {
            Some(parent_mod) => {
                // Try to convert the generated AnyNodeId to PrimaryNodeId
                let primary_node_id_opt: Option<PrimaryNodeId> = node_id.try_into().ok();

                match &mut parent_mod.module_def {
                    ModuleKind::Inline { items, .. } => {
                        // Only add if it's a PrimaryNodeId
                        if let Some(primary_id) = primary_node_id_opt {
                            items.push(primary_id);
                        }
                        Some(parent_mod.id) // Always return the parent ID
                    }
                    ModuleKind::FileBased { items, .. } => {
                        // Only add if it's a PrimaryNodeId
                        if let Some(primary_id) = primary_node_id_opt {
                            items.push(primary_id);
                        }
                        Some(parent_mod.id) // Always return the parent ID
                    }
                    ModuleKind::Declaration { .. } => {
                        // Cannot add items to a declaration, log warning
                        tracing::warn!(
                            target: VISITOR_TARGET_TRACE,
                            "Attempted to add item '{}' ({:?}) to a module declaration node '{}' ({}). Item not added to list.",
                            item_name, item_kind, parent_mod.name, parent_mod.id
                        );
                        // Still return the parent ID, even though item wasn't added to list
                        Some(parent_mod.id)
                    }
                }
            }
            None => {
                tracing::warn!(
                target: VISITOR_TARGET_TRACE,
                "Could not find parent module for item '{}' ({:?}) using current_module_path {:?}. Item not added to module list.",
                item_name, item_kind, self.state.current_module_path
                );
                None
            }
        };
        let scope = self.state.current_primary_defn_scope.last();
        let block = scope.and_then(|scope| InitializerId::try_from(scope.item()?).ok());
        if let (Some(source), Ok(target)) = (block, PrimaryNodeId::try_from(node_id)) {
            let relation = SyntacticRelation::InitializerItem { source, target };
            self.state.code_graph.relations.push(relation);
        }
        parent_mod_id_opt.map(|parent_mod_id| (node_id, parent_mod_id))
    }

    /// Helper to push primary scope and log (using trace!)
    /// 'primary scope' here means a primary node, which may be defined directly within a module
    fn push_primary_scope(&mut self, name: &str, id: PrimaryNodeId, cfgs: &[String]) {
        self.state.current_primary_defn_scope.push(id.into());
        self.state
            .cfg_stack
            .push(self.state.current_scope_cfgs.clone()); // current_scope_cfgs shared among
        // primary, secondary, associated, etc.
        self.state.current_scope_cfgs = cfgs.to_vec();
        trace!(target: VISITOR_TARGET_TRACE, ">>> Entering Primary Scope: {} ({}) | CFGs: {:?}", name.cyan(), id.to_string().magenta(), self.state.current_scope_cfgs);
    }

    /// Helper to push secondary scope and log (using trace!)
    /// 'secondary scope' here means a secondary node, which cannot be defined directly within a
    /// module, but may be defined within a primary node, such as a struct field, emum variant, etc
    ///
    /// This is useful for including the hashed NodeId of, e.g. a VariantNode, in the hash
    /// generation of the variant's field's NodeIds.
    fn push_secondary_scope(&mut self, name: &str, id: SecondaryNodeId, cfgs: &[String]) {
        self.state.current_secondary_defn_scope.push(id);
        self.state
            .cfg_stack
            .push(self.state.current_scope_cfgs.clone()); // current_scope_cfgs shared among
        // primary, secondary, associated, etc.
        self.state.current_scope_cfgs = cfgs.to_vec();
        trace!(target: VISITOR_TARGET_TRACE, ">>> Entering Secondary Scope: {} ({}) | CFGs: {:?}", name.cyan(), id.to_string().magenta(), self.state.current_scope_cfgs);
    }

    /// Helper function to push associated scope and log (using trace!)
    /// 'associated scope' here means an item that may be defined directly within an impl block,
    /// such as a method, associated function, associated const, etc.
    ///
    /// This is useful for including the hashed NodeId of, e.g. an associated constant, in the hash
    /// generation of the associated constant's items (such as the generic parameters)
    fn push_assoc_scope(&mut self, name: &str, id: AssociatedItemNodeId, cfgs: &[String]) {
        self.state.current_assoc_defn_scope.push(id);
        self.state
            .cfg_stack
            .push(self.state.current_scope_cfgs.clone()); // current_scope_cfgs shared among
        // primary, secondary, associated, etc.
        self.state.current_scope_cfgs = cfgs.to_vec();
        trace!(target: VISITOR_TARGET_TRACE, ">>> Entering Scope: {} ({}) | CFGs: {:?}", name.cyan(), id.to_string().magenta(), self.state.current_scope_cfgs);
    }

    // Helper to pop scope and log (using trace!)
    fn pop_primary_scope(&mut self, name: &str) {
        let popped_id = self.state.current_primary_defn_scope.pop();
        let popped_cfgs = self.state.current_scope_cfgs.clone(); // Log before restoring
        self.state.current_scope_cfgs = self.state.cfg_stack.pop().unwrap_or_default(); // current_scope_cfgs shared among
        // primary, secondary, associated, etc.
        trace!(target: VISITOR_TARGET_TRACE, "<<< Exiting Primary Scope: {} ({}) | Popped CFGs: {:?} | Restored CFGs: {:?}",
            name.cyan(),
            popped_id.map(|id| id.as_any().to_string()).unwrap_or("?".to_string()).magenta(),
            popped_cfgs,
            self.state.current_scope_cfgs
        );
    }
    fn pop_secondary_scope(&mut self, name: &str) {
        let popped_id = self.state.current_secondary_defn_scope.pop();
        let popped_cfgs = self.state.current_scope_cfgs.clone(); // Log before restoring
        self.state.current_scope_cfgs = self.state.cfg_stack.pop().unwrap_or_default(); // current_scope_cfgs shared among
        // primary, secondary, associated, etc.
        trace!(target: VISITOR_TARGET_TRACE, "<<< Exiting Secondary Scope: {} ({}) | Popped CFGs: {:?} | Restored CFGs: {:?}",
            name.cyan(),
            popped_id.map(|id| id.to_string()).unwrap_or("?".to_string()).magenta(),
            popped_cfgs,
            self.state.current_scope_cfgs
        );
    }
    #[allow(
        dead_code,
        reason = "useful later for when we implement associated item parsing"
    )]
    fn pop_assoc_scope(&mut self, name: &str) {
        let popped_id = self.state.current_assoc_defn_scope.pop();
        let popped_cfgs = self.state.current_scope_cfgs.clone(); // Log before restoring
        self.state.current_scope_cfgs = self.state.cfg_stack.pop().unwrap_or_default(); // current_scope_cfgs shared among
        // primary, secondary, associated, etc.
        trace!(target: VISITOR_TARGET_TRACE, "<<< Exiting Assoc Scope: {} ({:?}) | Popped CFGs: {:?} | Restored CFGs: {:?}",
            name.cyan(),
            popped_id.map(|id| id.to_string()).unwrap_or("?".to_string()).magenta(),
            popped_cfgs,
            self.state.current_scope_cfgs
        );
    }
}

#[allow(clippy::needless_lifetimes)]
impl<'a, 'ast> Visit<'ast> for CodeVisitor<'a> {
    fn visit_item(&mut self, item: &'ast syn1::Item) {
        if self.state.only_names
            && let syn1::Item::Struct(syn1::ItemStruct {
                fields: syn1::Fields::Unit,
                ..
            }) = item
        {
            self.record_type(item);
            return;
        }
        let attributes = super::attribute_processing_syn1::item_attributes(item);
        if self.is_left_open(attributes, item) {
            return;
        }
        if self.waits_for_types(item, None) {
            return;
        }
        if let Some((kind, name, attributes)) = named_item(item)
            && unclear_attribute(attributes, &self.state.decided).is_some()
            && super::attribute_processing_syn1::should_include_item(
                attributes,
                &self.state.active_cfg,
            )
        {
            if self.is_renamed(kind, name, attributes, &[], item) {
                return;
            }
        }
        self.record_type(item);
        use syn1::Item::*;
        match item {
            Const(_) | Enum(_) | ExternCrate(_) | Fn(_) | ForeignMod(_) | Impl(_) | Macro(_)
            | Mod(_) | Static(_) | Struct(_) | Trait(_) | Type(_) | Union(_) | Use(_) => {
                visit::visit_item(self, item)
            }
            // Plain tokens, or `trait Name = Bounds;` and `macro name() {}`, which only nightly Rust has.
            _ => self.state.record_unread_item(item),
        }
    }

    /// Definitions in a block end with it, also if the block is the length of an array.
    fn visit_block(&mut self, block: &'ast syn1::Block) {
        self.state.enter_block();
        visit::visit_block(self, block);
        self.state.leave_block();
    }

    // Visit function definitions
    fn visit_item_fn(&mut self, func: &'ast ItemFn) {
        #[cfg(feature = "cfg_eval")]
        {
            use crate::parser::visitor::attribute_processing_syn1::should_include_item;
            let active_cfg = &self.state.active_cfg;

            if !should_include_item(&func.attrs, active_cfg) {
                return; // Skip this item due to cfg
            }
        }
        let is_proc_macro = func.attrs.iter().any(|attr| {
            attr.path.is_ident("proc_macro")
                || attr.path.is_ident("proc_macro_derive")
                || attr.path.is_ident("proc_macro_attribute")
        });

        if is_proc_macro {
            let macro_name = func.sig.ident.to_string();
            let scope_cfgs = self.state.current_scope_cfgs.clone();
            let item_cfgs = self.state.with_call_cfgs(extract_cfg_strings(&func.attrs));
            let provisional_effective_cfgs: Vec<String> = scope_cfgs
                .iter()
                .cloned()
                .chain(item_cfgs.iter().cloned())
                .collect();
            let cfg_bytes = calculate_cfg_hash_bytes(&provisional_effective_cfgs);
            let registration_result = self.register_new_node_id(
                &macro_name, ItemKind::Macro, cfg_bytes.as_deref()
            ).unwrap_or_else(|| todo!("Implement proper error handling. We can't return a result inside the visitor implementation but we can log the error."));
            let (macro_any_id, parent_mod_id) = registration_result;
            self.debug_new_id(&macro_name, macro_any_id);
            let span = self.state.item_span(func.span().byte_range());
            let proc_macro_kind = if func
                .attrs
                .iter()
                .any(|attr| attr.path.is_ident("proc_macro_derive"))
            {
                ProcMacroKind::Derive
            } else if func
                .attrs
                .iter()
                .any(|attr| attr.path.is_ident("proc_macro_attribute"))
            {
                ProcMacroKind::Attribute
            } else {
                ProcMacroKind::Function
            };
            let docstring = extract_docstring(&func.attrs);
            let attributes = extract_attributes(&func.attrs);
            let body = Some(self.state.source_text(&func.block));

            let macro_node = MacroNode {
                id: macro_any_id.try_into().unwrap(), // temporary unwrap for testing refactor
                name: macro_name.clone(),
                visibility: convert_visibility_syn1(&func.vis),
                kind: MacroKind::ProcedureMacro {
                    kind: proc_macro_kind,
                },
                attributes,
                docstring,
                body,
                span,
                tracking_hash: Some(self.state.generate_tracking_hash(&func.to_token_stream())),
                cfgs: item_cfgs,
            };
            let typed_macro_id = macro_node.macro_id();
            let inner = self
                .state
                .read_body_syn1(typed_macro_id, span, &func.sig, &func.block);
            self.visit_inner(inner, &provisional_effective_cfgs);
            self.state.code_graph.macros.push(macro_node);
            self.record_attributes(typed_macro_id, &func.attrs, &[]);
            let relation = SyntacticRelation::Contains {
                source: parent_mod_id,
                target: PrimaryNodeId::from(typed_macro_id), // Use category enum
            };
            self.state.code_graph.relations.push(relation);
            // Don't visit the body of the proc macro function itself with visit_item_fn
        } else {
            let span = self.state.item_span(func.span().byte_range());
            self.add_function(FunctionItem {
                attrs: &func.attrs,
                vis: &func.vis,
                sig: &func.sig,
                body: Some(self.state.source_text(&func.block)),
                code: Some(&func.block),
                span,
                tokens: func.to_token_stream(),
                block: None,
            });
        }
    }

    /// The functions and statics of an `extern` block are items of the module around it, as in rustc. They
    /// have no body and no value.
    fn visit_item_foreign_mod(&mut self, block: &'ast syn1::ItemForeignMod) {
        use syn1::ForeignItem;
        if !self.is_active(&block.attrs) {
            return;
        }
        let block_cfgs = extract_cfg_strings(&block.attrs);
        let abi = Abi::from(Some(&convert_abi_syn1_to_syn2(&block.abi)));
        if refused_derive(&block.attrs, &self.state.decided).is_some() {
            return self.refuse_derive(&block.attrs, &[]);
        }
        // An attribute macro replaces the block. `#[wasm_bindgen]` makes methods of functions in it.
        if let Some(attribute) = unclear_attribute(&block.attrs, &self.state.decided) {
            let range = block.span().byte_range();
            let kind = CallKind::Attribute {
                path_start: attribute.bytes.start,
                index: attribute.index,
                on: None,
            };
            return self
                .state
                .record_macro_call(attribute.names, block_cfgs, range, kind);
        }
        for item in &block.items {
            let tokens = item.to_token_stream();
            let (start, is_safe) = self.state.new_words.start_and_safety(&tokens);
            let range = start..item.span().byte_range().end;
            let Some(item) = super::supported_syntax::known_foreign_item_syn1(item) else {
                // `supported_syntax` has refused the file.
                continue;
            };
            let attributes = match &item {
                ForeignItem::Fn(item) => &item.attrs[..],
                ForeignItem::Static(item) => &item.attrs,
                ForeignItem::Type(item) => &item.attrs,
                ForeignItem::Macro(item) => &item.attrs,
                _ => &[],
            };
            if self.is_left_open(attributes, &item) {
                continue;
            }
            match &item {
                ForeignItem::Fn(item) if self.is_active(&item.attrs) => {
                    let (kind, name) = (ItemKind::Function, &item.sig.ident);
                    if self.is_renamed(kind, name, &item.attrs, &block_cfgs, item) {
                        continue;
                    }
                    let span = self.state.item_span(range);
                    self.add_function(FunctionItem {
                        attrs: &item.attrs,
                        vis: &item.vis,
                        sig: &item.sig,
                        body: None,
                        code: None,
                        span,
                        tokens,
                        block: Some(ExternBlock {
                            cfgs: &block_cfgs,
                            abi: &abi,
                            is_safe,
                        }),
                    });
                }
                ForeignItem::Static(item) if self.is_active(&item.attrs) => {
                    let (kind, name) = (ItemKind::Static, &item.ident);
                    if self.is_renamed(kind, name, &item.attrs, &block_cfgs, item) {
                        continue;
                    }
                    let span = self.state.item_span(range);
                    self.add_static(StaticItem {
                        attrs: &item.attrs,
                        vis: &item.vis,
                        name: &item.ident,
                        ty: &item.ty,
                        is_mutable: item.mutability.is_some(),
                        value: None,
                        span,
                        tokens,
                        block_cfgs: &block_cfgs,
                    });
                }
                ForeignItem::Type(item) if self.is_active(&item.attrs) => {
                    self.refuse_derive(&item.attrs, &block_cfgs);
                    let span = self.state.item_span(range);
                    let mut scopes = self.state.current_primary_defn_scope.iter().rev();
                    let owner = scopes.find_map(|scope| ModuleNodeId::try_from(scope.item()?).ok());
                    let own_cfgs = self.state.with_call_cfgs(extract_cfg_strings(&item.attrs));
                    let scope_cfgs = &self.state.current_scope_cfgs;
                    self.state.code_graph.foreign_types.push(ForeignType {
                        name: item.ident.to_string(),
                        owner: owner.expect("every item is in a module"),
                        span,
                        cfgs: [scope_cfgs, &block_cfgs, &own_cfgs[..]].concat(),
                    });
                }
                ForeignItem::Macro(item) => {
                    self.record_macro_call(&item.attrs, &item.mac, range, Some(&block_cfgs))
                }
                _ => {}
            }
        }
    }

    #[cfg(not(feature = "cfg_eval"))]
    fn visit_item_struct(&mut self, item_struct: &'ast ItemStruct) {
        let struct_name = item_struct.ident.to_string();

        // --- CFG Handling (Raw Strings) ---
        let scope_cfgs = self.state.current_scope_cfgs.clone();
        let item_cfgs = self
            .state
            .with_call_cfgs(extract_cfg_strings(&item_struct.attrs));
        let provisional_effective_cfgs: Vec<String> = scope_cfgs
            .iter()
            .cloned()
            .chain(item_cfgs.iter().cloned())
            .collect();
        let cfg_bytes = calculate_cfg_hash_bytes(&provisional_effective_cfgs);
        // --- End CFG Handling ---
        // Visit struct definitions

        // Register the new node ID and get parent module ID
        let registration_result =
            self.register_new_node_id(&struct_name, ItemKind::Struct, cfg_bytes.as_deref());
        if registration_result.is_none() {
            return;
        } // Skip if parent module not found
        let (struct_any_id, parent_mod_id) = registration_result.unwrap();

        self.debug_new_id(&struct_name, struct_any_id); // Now uses trace!

        let span = self.state.item_span(item_struct.span().byte_range());

        // Push the struct's base ID onto the scope stack BEFORE processing fields/generics
        // Use helper function for logging
        let struct_typed_id: StructNodeId = struct_any_id.try_into().unwrap();
        self.push_primary_scope(
            &struct_name,
            struct_typed_id.into(),
            &provisional_effective_cfgs,
        ); // Clone cfgs for push

        // Process fields
        let mut fields = Vec::new();
        for (i, field) in self
            .active(item_struct.fields.iter(), |field| &field.attrs)
            .enumerate()
        {
            let field_name = field.ident.as_ref().map(|ident| ident.to_string());
            let field_key = field_name
                .clone()
                .unwrap_or_else(|| format!("unnamed_field_{i}"));

            // --- CFG Handling for Field (Raw Strings) ---
            let field_scope_cfgs = self.state.current_scope_cfgs.clone(); // Inherited scope
            let field_item_cfgs =
                super::attribute_processing_syn1::extract_cfg_strings(&field.attrs);
            let field_provisional_effective_cfgs: Vec<String> = field_scope_cfgs
                .iter()
                .cloned()
                .chain(field_item_cfgs.iter().cloned())
                .collect();
            let field_cfg_bytes = calculate_cfg_hash_bytes(&field_provisional_effective_cfgs);
            // --- End CFG Handling ---

            // Generate base ID for the field
            // Note: Fields are contained within the struct, not directly in the module,
            // so we don't use register_new_node_id here.
            let field_any_id = self.state.generate_synthetic_node_id(
                &field_key,
                ItemKind::Field,
                field_cfg_bytes.as_deref(), // Pass field's CFG bytes
            );

            // Removed #[cfg] block
            self.debug_new_id(&field_key, field_any_id);
            let type_id = get_or_create_type(self.state, &field.ty);

            let field_node_id: FieldNodeId = field_any_id.try_into().unwrap();
            let field_node = FieldNode {
                id: field_node_id,
                name: field_name,
                type_id,
                visibility: convert_visibility_syn1(&field.vis),
                attributes: extract_attributes(&field.attrs),
                docstring: extract_docstring(&field.attrs),
                cfgs: field_item_cfgs,
            };
            fields.push(field_node);

            // Add relation between struct and field (defer until struct node is created)
            // We need the typed struct ID first.
        }

        // Process generic parameters (still within struct's scope)
        let generic_params = self.process_generics_syn1(&item_struct.generics);
        let where_predicates = self.process_where_predicates_syn1(&item_struct.generics);

        // Extract doc comments and other attributes
        let docstring = extract_docstring(&item_struct.attrs);
        let attributes = extract_attributes(&item_struct.attrs);

        let struct_node_id: StructNodeId = struct_any_id.try_into().unwrap();
        // Create the struct node
        let struct_node = StructNode {
            has_braces: matches!(item_struct.fields, syn1::Fields::Named(_)),
            id: struct_node_id, // Use base ID
            name: struct_name.clone(),
            span,
            visibility: convert_visibility_syn1(&item_struct.vis),
            fields,
            generic_params,
            where_predicates,
            attributes,
            docstring,
            tracking_hash: Some(
                self.state
                    .generate_tracking_hash(&item_struct.to_token_stream()),
            ),
            cfgs: item_cfgs.clone(), // Store struct's own cfgs
        };

        // Now add the StructField relations using the fields from the created struct_node
        for field_node in &struct_node.fields {
            let relation = SyntacticRelation::StructField {
                source: struct_node_id,
                target: field_node.field_id(),
            };
            self.state.code_graph.relations.push(relation);
        }

        // Add the struct node to the graph
        self.state
            .code_graph
            .defined_types
            .push(TypeDefNode::Struct(struct_node));

        // Add the Contains relation for the struct itself
        let contains_relation = SyntacticRelation::Contains {
            source: parent_mod_id,
            target: PrimaryNodeId::from(struct_node_id), // Use category enum
        };
        self.state.code_graph.relations.push(contains_relation);

        // Continue visiting children (fields are handled above, visit generics/where clauses if needed)
        visit::visit_item_struct(self, item_struct);

        // Pop the struct's scope using the helper
        self.pop_primary_scope(&struct_name);
        self.record_derives(struct_node_id.into(), &item_struct.attrs, item_struct);
        self.record_attributes(struct_node_id, &item_struct.attrs, &[]);
    }

    // Visit struct definitions
    #[cfg(feature = "cfg_eval")]
    fn visit_item_struct(&mut self, item_struct: &'ast ItemStruct) {
        let struct_name = item_struct.ident.to_string();

        // --- CFG Handling (Expression Evaluation) ---
        use crate::parser::visitor::attribute_processing_syn1::should_include_item;
        let active_cfg = &self.state.active_cfg;

        if !should_include_item(&item_struct.attrs, active_cfg) {
            return; // Skip this item due to cfg
        }

        let scope_cfgs = self.state.current_scope_cfgs.clone();
        let item_cfgs = self
            .state
            .with_call_cfgs(extract_cfg_strings(&item_struct.attrs));
        let provisional_effective_cfgs: Vec<String> = scope_cfgs
            .iter()
            .cloned()
            .chain(item_cfgs.iter().cloned())
            .collect();
        let cfg_bytes = calculate_cfg_hash_bytes(&provisional_effective_cfgs);
        // --- End CFG Handling ---

        // Register the new node ID and get parent module ID
        let registration_result =
            self.register_new_node_id(&struct_name, ItemKind::Struct, cfg_bytes.as_deref());
        if registration_result.is_none() {
            return;
        } // Skip if parent module not found
        let (struct_any_id, parent_mod_id) = registration_result.unwrap();

        self.debug_new_id(&struct_name, struct_any_id); // Now uses trace!

        let span = self.state.item_span(item_struct.span().byte_range());

        // Push the struct's base ID onto the scope stack BEFORE processing fields/generics
        // Use helper function for logging
        let struct_typed_id: StructNodeId = struct_any_id.try_into().unwrap();
        self.push_primary_scope(
            &struct_name,
            struct_typed_id.into(),
            &provisional_effective_cfgs,
        ); // Clone cfgs for push

        // Process fields
        let mut fields = Vec::new();
        for (i, field) in self
            .active(item_struct.fields.iter(), |field| &field.attrs)
            .enumerate()
        {
            let field_name = field.ident.as_ref().map(|ident| ident.to_string());
            let field_key = field_name
                .clone()
                .unwrap_or_else(|| format!("unnamed_field_{i}"));

            // --- CFG Handling for Field (Raw Strings) ---
            let field_scope_cfgs = self.state.current_scope_cfgs.clone(); // Inherited scope
            let field_item_cfgs =
                super::attribute_processing_syn1::extract_cfg_strings(&field.attrs);
            let field_provisional_effective_cfgs: Vec<String> = field_scope_cfgs
                .iter()
                .cloned()
                .chain(field_item_cfgs.iter().cloned())
                .collect();
            let field_cfg_bytes = calculate_cfg_hash_bytes(&field_provisional_effective_cfgs);
            // --- End CFG Handling ---

            // Generate base ID for the field
            // Note: Fields are contained within the struct, not directly in the module,
            // so we don't use register_new_node_id here.
            let field_any_id = self.state.generate_synthetic_node_id(
                &field_key,
                ItemKind::Field,
                field_cfg_bytes.as_deref(), // Pass field's CFG bytes
            );

            // Removed #[cfg] block
            self.debug_new_id(&field_key, field_any_id);
            let type_id = get_or_create_type(self.state, &field.ty);

            let field_node_id: FieldNodeId = field_any_id.try_into().unwrap();
            let field_node = FieldNode {
                id: field_node_id,
                name: field_name,
                type_id,
                visibility: convert_visibility_syn1(&field.vis),
                attributes: extract_attributes(&field.attrs),
                docstring: extract_docstring(&field.attrs),
                cfgs: field_item_cfgs,
            };
            fields.push(field_node);

            // Add relation between struct and field (defer until struct node is created)
            // We need the typed struct ID first.
        }

        // Process generic parameters (still within struct's scope)
        let generic_params = self.process_generics_syn1(&item_struct.generics);
        let where_predicates = self.process_where_predicates_syn1(&item_struct.generics);

        // Extract doc comments and other attributes
        let docstring = extract_docstring(&item_struct.attrs);
        let attributes = extract_attributes(&item_struct.attrs);

        let struct_node_id: StructNodeId = struct_any_id.try_into().unwrap();
        // Create the struct node
        let struct_node = StructNode {
            has_braces: matches!(item_struct.fields, syn1::Fields::Named(_)),
            id: struct_node_id, // Use base ID
            name: struct_name.clone(),
            span,
            visibility: convert_visibility_syn1(&item_struct.vis),
            fields,
            generic_params,
            where_predicates,
            attributes,
            docstring,
            tracking_hash: Some(
                self.state
                    .generate_tracking_hash(&item_struct.to_token_stream()),
            ),
            cfgs: item_cfgs.clone(), // Store struct's own cfgs
        };

        // Now add the StructField relations using the fields from the created struct_node
        for field_node in &struct_node.fields {
            let relation = SyntacticRelation::StructField {
                source: struct_node_id,
                target: field_node.field_id(),
            };
            self.state.code_graph.relations.push(relation);
        }

        // Add the struct node to the graph
        self.state
            .code_graph
            .defined_types
            .push(TypeDefNode::Struct(struct_node));

        // Add the Contains relation for the struct itself
        let contains_relation = SyntacticRelation::Contains {
            source: parent_mod_id,
            target: PrimaryNodeId::from(struct_node_id), // Use category enum
        };
        self.state.code_graph.relations.push(contains_relation);

        // Continue visiting children (fields are handled above, visit generics/where clauses if needed)
        visit::visit_item_struct(self, item_struct);

        // Pop the struct's scope using the helper
        self.pop_primary_scope(&struct_name);
        self.record_derives(struct_node_id.into(), &item_struct.attrs, item_struct);
        self.record_attributes(struct_node_id, &item_struct.attrs, &[]);
    }

    // Visit type alias definitions
    fn visit_item_type(&mut self, item_type: &'ast syn1::ItemType) {
        #[cfg(feature = "cfg_eval")]
        {
            use crate::parser::visitor::attribute_processing_syn1::should_include_item;
            let active_cfg = &self.state.active_cfg;

            if !should_include_item(&item_type.attrs, active_cfg) {
                return; // Skip this item due to cfg
            }
        }
        let type_alias_name = item_type.ident.to_string();

        // --- CFG Handling (Raw Strings) ---
        let scope_cfgs = self.state.current_scope_cfgs.clone();
        let item_cfgs =
            self.state
                .with_call_cfgs(super::attribute_processing_syn1::extract_cfg_strings(
                    &item_type.attrs,
                ));
        let provisional_effective_cfgs: Vec<String> = scope_cfgs
            .iter()
            .cloned()
            .chain(item_cfgs.iter().cloned())
            .collect();
        let cfg_bytes = calculate_cfg_hash_bytes(&provisional_effective_cfgs);
        // --- End CFG Handling ---

        // Register the new node ID and get parent module ID
        let registration_result =
            self.register_new_node_id(&type_alias_name, ItemKind::TypeAlias, cfg_bytes.as_deref());
        if registration_result.is_none() {
            return;
        } // Skip if parent module not found
        let (type_alias_any_id, parent_mod_id) = registration_result.unwrap();

        self.debug_new_id(&type_alias_name, type_alias_any_id); // Now uses trace!

        let span = self.state.item_span(item_type.span().byte_range());

        // Push the type alias's base ID onto the scope stack BEFORE processing type/generics
        // Type aliases don't introduce a new CFG scope, so pass current scope cfgs
        let type_alias_node_id: TypeAliasNodeId = type_alias_any_id.try_into().unwrap();
        self.push_primary_scope(
            &type_alias_name,
            type_alias_node_id.into(),
            &self.state.current_scope_cfgs.clone(),
        );

        // Process the aliased type
        let type_id = get_or_create_type(self.state, &item_type.ty);

        // Process generic parameters
        let generic_params = self.process_generics_syn1(&item_type.generics);
        let where_predicates = self.process_where_predicates_syn1(&item_type.generics);

        // Pop the type alias's ID from the scope stack AFTER processing type/generics
        // Use helper function for logging
        self.pop_primary_scope(&type_alias_name);

        // Extract doc comments and other attributes
        let docstring = extract_docstring(&item_type.attrs);
        let attributes = extract_attributes(&item_type.attrs);

        // Create info struct and then the node
        let type_alias_node = TypeAliasNode {
            id: type_alias_node_id,
            name: type_alias_name.clone(),
            span,
            visibility: convert_visibility_syn1(&item_type.vis),
            type_id,
            generic_params,
            where_predicates,
            attributes,
            docstring,
            tracking_hash: Some(
                self.state
                    .generate_tracking_hash(&item_type.to_token_stream()),
            ),
            cfgs: item_cfgs,
        };

        // Add the node to the graph
        self.state
            .code_graph
            .defined_types
            .push(TypeDefNode::TypeAlias(type_alias_node));
        self.record_attributes(type_alias_node_id, &item_type.attrs, &[]);

        // Add the Contains relation
        let contains_relation = SyntacticRelation::Contains {
            source: parent_mod_id,
            target: PrimaryNodeId::from(type_alias_node_id), // Use category enum
        };
        self.state.code_graph.relations.push(contains_relation);

        // Type aliases don't define a new CFG scope for children.
        // Continue visiting (type_alias_any_id is already off the definition stack)
        visit::visit_item_type(self, item_type);
    }

    // Visit union definitions
    fn visit_item_union(&mut self, item_union: &'ast syn1::ItemUnion) {
        #[cfg(feature = "cfg_eval")]
        {
            use crate::parser::visitor::attribute_processing_syn1::should_include_item;
            let active_cfg = &self.state.active_cfg;

            if !should_include_item(&item_union.attrs, active_cfg) {
                return; // Skip this item due to cfg
            }
        }
        let union_name = item_union.ident.to_string();

        // --- CFG Handling (Raw Strings) ---
        let scope_cfgs = self.state.current_scope_cfgs.clone();
        let item_cfgs =
            self.state
                .with_call_cfgs(super::attribute_processing_syn1::extract_cfg_strings(
                    &item_union.attrs,
                ));
        let provisional_effective_cfgs: Vec<String> = scope_cfgs
            .iter()
            .cloned()
            .chain(item_cfgs.iter().cloned())
            .collect();
        let cfg_bytes = calculate_cfg_hash_bytes(&provisional_effective_cfgs);
        // --- End CFG Handling ---

        // Register the new node ID and get parent module ID
        let registration_result =
            self.register_new_node_id(&union_name, ItemKind::Union, cfg_bytes.as_deref());
        if registration_result.is_none() {
            return;
        } // Skip if parent module not found
        let (union_any_id, parent_mod_id) = registration_result.unwrap();

        self.debug_new_id(&union_name, union_any_id); // Now uses trace!

        let span = self.state.item_span(item_union.span().byte_range());

        // Push the union's base ID onto the scope stack BEFORE processing fields/generics
        // Use helper function for logging
        let union_typed_id: UnionNodeId = union_any_id.try_into().unwrap();
        self.push_primary_scope(
            &union_name,
            union_typed_id.into(),
            &provisional_effective_cfgs,
        ); // Clone cfgs for push

        // Process fields
        let mut fields = Vec::new();
        for (i, field) in self
            .active(item_union.fields.named.iter(), |field| &field.attrs)
            .enumerate()
        {
            let field_name = field.ident.as_ref().map(|ident| ident.to_string());
            let field_key = field_name
                .clone()
                .unwrap_or_else(|| format!("unnamed_field_{i}"));

            // --- CFG Handling for Field (Raw Strings) ---
            let field_scope_cfgs = self.state.current_scope_cfgs.clone(); // Inherited scope
            let field_item_cfgs =
                super::attribute_processing_syn1::extract_cfg_strings(&field.attrs);
            let field_provisional_effective_cfgs: Vec<String> = field_scope_cfgs
                .iter()
                .cloned()
                .chain(field_item_cfgs.iter().cloned())
                .collect();
            let field_cfg_bytes = calculate_cfg_hash_bytes(&field_provisional_effective_cfgs);
            // --- End CFG Handling ---

            // Generate base ID for the field
            let field_any_id = self.state.generate_synthetic_node_id(
                &field_key,
                ItemKind::Field,
                field_cfg_bytes.as_deref(), // Pass field's CFG bytes
            );
            self.debug_new_id(&field_key, field_any_id);
            let type_id = get_or_create_type(self.state, &field.ty);
            let field_node_id: FieldNodeId = field_any_id.try_into().unwrap();

            let field_node = FieldNode {
                id: field_node_id,
                name: field_name,
                type_id,
                visibility: convert_visibility_syn1(&field.vis),
                attributes: extract_attributes(&field.attrs),
                docstring: extract_docstring(&field.attrs),
                cfgs: field_item_cfgs,
            };
            fields.push(field_node);
        }

        // Process generic parameters
        let generic_params = self.process_generics_syn1(&item_union.generics);
        let where_predicates = self.process_where_predicates_syn1(&item_union.generics);

        // Pop the union's ID from the scope stack AFTER processing fields/generics
        // Note: This pop happens *before* visiting children, which might be incorrect
        // if generics/where clauses need the union scope. Let's move the pop after visit.
        // self.state.current_primary_defn_scope.pop(); // Moved below

        // Extract doc comments and other attributes
        let docstring = extract_docstring(&item_union.attrs);
        let attributes = extract_attributes(&item_union.attrs);

        // Create info struct and then the node
        let union_node_id: UnionNodeId = union_any_id.try_into().unwrap();
        let union_node = UnionNode {
            id: union_node_id,
            name: union_name.clone(),
            span, // Add span here
            visibility: convert_visibility_syn1(&item_union.vis),
            fields, // Pass the collected FieldNode Vec
            generic_params,
            where_predicates,
            attributes,
            docstring,
            tracking_hash: Some(
                self.state
                    .generate_tracking_hash(&item_union.to_token_stream()),
            ),
            cfgs: item_cfgs,
        };
        // Now add the UnionField relations using fields from the created union_node
        for field_node in &union_node.fields {
            let relation = SyntacticRelation::UnionField {
                source: union_node_id,
                target: field_node.field_id(),
            };
            self.state.code_graph.relations.push(relation);
        }

        // Add the union node to the graph
        self.state
            .code_graph
            .defined_types
            .push(TypeDefNode::Union(union_node));

        // Add the Contains relation for the union itself
        let contains_relation = SyntacticRelation::Contains {
            source: parent_mod_id,
            target: PrimaryNodeId::from(union_node_id), // Use category enum
        };
        self.state.code_graph.relations.push(contains_relation);

        // Continue visiting children (fields handled above, visit generics/where clauses if needed)
        visit::visit_item_union(self, item_union);

        // Pop the union's scope using the helper *after* visiting children
        self.pop_primary_scope(&union_name);
        self.record_derives(union_node_id.into(), &item_union.attrs, item_union);
        self.record_attributes(union_node_id, &item_union.attrs, &[]);
    }

    // Visit enum definitions
    fn visit_item_enum(&mut self, item_enum: &'ast ItemEnum) {
        #[cfg(feature = "cfg_eval")]
        {
            use crate::parser::visitor::attribute_processing_syn1::should_include_item;
            let active_cfg = &self.state.active_cfg;

            if !should_include_item(&item_enum.attrs, active_cfg) {
                return; // Skip this item due to cfg
            }
        }
        let enum_name = item_enum.ident.to_string();

        // --- CFG Handling (Raw Strings) ---
        let scope_cfgs = self.state.current_scope_cfgs.clone();
        let item_cfgs =
            self.state
                .with_call_cfgs(super::attribute_processing_syn1::extract_cfg_strings(
                    &item_enum.attrs,
                ));
        let provisional_effective_cfgs: Vec<String> = scope_cfgs
            .iter()
            .cloned()
            .chain(item_cfgs.iter().cloned())
            .collect();
        let cfg_bytes = calculate_cfg_hash_bytes(&provisional_effective_cfgs);
        // --- End CFG Handling ---

        // Register the new node ID and get parent module ID
        let registration_result =
            self.register_new_node_id(&enum_name, ItemKind::Enum, cfg_bytes.as_deref());
        if registration_result.is_none() {
            return;
        } // Skip if parent module not found
        let (enum_any_id, parent_mod_id) = registration_result.unwrap();

        self.debug_new_id(&enum_name, enum_any_id); // Now uses trace!

        let span = self.state.item_span(item_enum.span().byte_range());

        let enum_node_id: EnumNodeId = enum_any_id.try_into().unwrap();
        // Push the enum's base ID onto the scope stack BEFORE processing its generics
        // Use helper function for logging
        self.push_primary_scope(&enum_name, enum_node_id.into(), &provisional_effective_cfgs); // Clone cfgs for push

        // Process variants
        let mut variants = Vec::new();

        for variant in self.active(item_enum.variants.iter(), |variant| &variant.attrs) {
            let variant_name = variant.ident.to_string();

            // --- CFG Handling for Variant (Raw Strings) ---
            let variant_scope_cfgs = self.state.current_scope_cfgs.clone(); // Inherited scope
            let variant_item_cfgs =
                super::attribute_processing_syn1::extract_cfg_strings(&variant.attrs);
            let variant_provisional_effective_cfgs: Vec<String> = variant_scope_cfgs
                .iter()
                .cloned()
                .chain(variant_item_cfgs.iter().cloned())
                .collect();
            let variant_cfg_bytes = calculate_cfg_hash_bytes(&variant_provisional_effective_cfgs);
            // --- End CFG Handling ---

            // Generate base ID for the variant
            let variant_any_id = self.state.generate_synthetic_node_id(
                &variant_name,
                ItemKind::Variant,
                variant_cfg_bytes.as_deref(), // Pass variant's CFG bytes
            );

            let variant_node_id: VariantNodeId = variant_any_id.try_into().unwrap();
            // Push the variant's base ID onto the scope stack BEFORE processing its fields
            // Variants don't introduce a new CFG scope, pass current (enum's) scope cfgs
            self.push_secondary_scope(
                &variant_name,
                // TODO: Implement SecondaryNodeId and update CodeVisitor to have another field
                // with the secondary node scope. Update create a `push_secondary_scope` and
                // `pop_secondary_scope` to manage this state. Any nodes created within the scope
                // of the variant should receive the node_id as part of their node id generation.
                SecondaryNodeId::from(variant_node_id),
                &self.state.current_scope_cfgs.clone(),
            );

            // Process fields of the variant
            let mut fields = Vec::new();
            match &variant.fields {
                syn1::Fields::Named(fields_named) => {
                    for (i, field) in self
                        .active(fields_named.named.iter(), |field| &field.attrs)
                        .enumerate()
                    {
                        let field_name = field.ident.as_ref().map(|ident| ident.to_string());

                        // --- CFG Handling for Variant Field (Raw Strings) ---
                        let field_scope_cfgs = self.state.current_scope_cfgs.clone();
                        let field_item_cfgs =
                            super::attribute_processing_syn1::extract_cfg_strings(&field.attrs);
                        let field_provisional_effective_cfgs: Vec<String> = field_scope_cfgs
                            .iter()
                            .cloned()
                            .chain(field_item_cfgs.iter().cloned())
                            .collect();
                        let field_cfg_bytes =
                            calculate_cfg_hash_bytes(&field_provisional_effective_cfgs);
                        // --- End CFG Handling ---

                        // Generate base ID for the field
                        let field_any_id = self.state.generate_synthetic_node_id(
                            &field_name.clone().unwrap_or_else(|| {
                                format!("unnamed_field{}_in_{}", i, variant_name)
                            }),
                            ItemKind::Field,
                            field_cfg_bytes.as_deref(), // Pass field's CFG bytes
                        );
                        self.debug_new_id(
                            &field_name.clone().unwrap_or_else(|| {
                                format!("unnamed_field{}_in_{}", i, variant_name)
                            }),
                            field_any_id,
                        );
                        let type_id = get_or_create_type(self.state, &field.ty);

                        let field_node_id: FieldNodeId = field_any_id.try_into().unwrap();
                        let field_node = FieldNode {
                            id: field_node_id,
                            name: field_name,
                            type_id,
                            visibility: convert_visibility_syn1(&field.vis),
                            attributes: extract_attributes(&field.attrs),
                            docstring: extract_docstring(&field.attrs),
                            cfgs: field_item_cfgs,
                        };
                        fields.push(field_node);
                    }
                }
                syn1::Fields::Unnamed(fields_unnamed) => {
                    for (index, field) in self
                        .active(fields_unnamed.unnamed.iter(), |field| &field.attrs)
                        .enumerate()
                    {
                        // Use index for unnamed fields
                        let field_name_placeholder =
                            format!("unnamed_field_{}_in_{}", index, variant_name);

                        // --- CFG Handling for Variant Field (Raw Strings) ---
                        let field_scope_cfgs = self.state.current_scope_cfgs.clone();
                        let field_item_cfgs =
                            super::attribute_processing_syn1::extract_cfg_strings(&field.attrs);
                        let field_provisional_effective_cfgs: Vec<String> = field_scope_cfgs
                            .iter()
                            .cloned()
                            .chain(field_item_cfgs.iter().cloned())
                            .collect();
                        let field_cfg_bytes =
                            calculate_cfg_hash_bytes(&field_provisional_effective_cfgs);
                        // --- End CFG Handling ---

                        // Generate base ID for the field
                        let field_any_id = self.state.generate_synthetic_node_id(
                            &field_name_placeholder, // Use placeholder for ID generation
                            ItemKind::Field,
                            field_cfg_bytes.as_deref(),
                        );
                        let type_id = get_or_create_type(self.state, &field.ty);
                        self.debug_new_id(&field_name_placeholder, field_any_id);

                        let field_node_id: FieldNodeId = field_any_id.try_into().unwrap();
                        let field_node = FieldNode {
                            id: field_node_id,
                            name: None,
                            type_id,
                            visibility: convert_visibility_syn1(&field.vis),
                            attributes: extract_attributes(&field.attrs),
                            docstring: extract_docstring(&field.attrs),
                            cfgs: field_item_cfgs,
                        };
                        fields.push(field_node);
                    }
                }
                syn1::Fields::Unit => {
                    // Unit variants don't have fields
                }
            }

            // Pop the variant's ID from the scope stack AFTER processing its fields
            // Use helper function for logging
            self.pop_secondary_scope(&variant_name);

            // Extract discriminant if any
            let discriminant = variant
                .discriminant
                .as_ref()
                .map(|(_, expr)| self.state.source_text(expr));

            let variant_node_id: VariantNodeId = variant_any_id.try_into().unwrap();
            // Create info struct and then the node
            let variant_node = VariantNode {
                id: variant_node_id,
                name: variant_name,
                fields: fields.clone(), // Clone the collected FieldNode Vec
                has_braces: matches!(variant.fields, syn1::Fields::Named(_)),
                discriminant,
                attributes: extract_attributes(&variant.attrs),
                docstring: extract_docstring(&variant.attrs),
                cfgs: variant_item_cfgs,
            };
            variants.push(variant_node);

            // Add EnumVariant relation (defer until enum node is created)

            // Add VariantField relations now that we have the typed variant ID
            for field_node in fields {
                // Iterate over original fields Vec
                let relation = SyntacticRelation::VariantField {
                    source: variant_node_id,
                    target: field_node.field_id(), // Use typed field ID
                };
                self.state.code_graph.relations.push(relation);
            }
        }

        // Process generic parameters
        let generic_params = self.process_generics_syn1(&item_enum.generics);
        let where_predicates = self.process_where_predicates_syn1(&item_enum.generics);

        // Pop the enum's ID from the scope stack AFTER processing its generics
        // Note: This pop happens *before* visiting children, which might be incorrect
        // if generics/where clauses need the enum scope. Let's move the pop after visit.
        // self.state.current_primary_defn_scope.pop(); // Moved below

        // Extract doc comments and other attributes
        let docstring = extract_docstring(&item_enum.attrs);
        let attributes = extract_attributes(&item_enum.attrs);

        // Create info struct and then the node
        let enum_node = EnumNode {
            id: enum_node_id,
            name: enum_name.clone(),
            span,
            visibility: convert_visibility_syn1(&item_enum.vis),
            variants,
            generic_params,
            where_predicates,
            attributes,
            docstring,
            tracking_hash: Some(
                self.state
                    .generate_tracking_hash(&item_enum.to_token_stream()),
            ),
            cfgs: item_cfgs.clone(),
        };

        // Now add the EnumVariant relations using variants from the created enum_node
        for variant_node in &enum_node.variants {
            let relation = SyntacticRelation::EnumVariant {
                source: enum_node_id,
                target: variant_node.variant_id(),
            };
            self.state.code_graph.relations.push(relation);
        }

        // Add the enum node to the graph
        self.state
            .code_graph
            .defined_types
            .push(TypeDefNode::Enum(enum_node));

        // Add the Contains relation for the enum itself
        let contains_relation = SyntacticRelation::Contains {
            source: parent_mod_id,
            target: PrimaryNodeId::from(enum_node_id), // Use category enum
        };
        self.state.code_graph.relations.push(contains_relation);

        // Continue visiting children (variants/fields handled above, visit generics/where)
        visit::visit_item_enum(self, item_enum);

        // Pop the enum's scope using the helper *after* visiting children
        self.pop_primary_scope(&enum_name);
        self.record_derives(enum_node_id.into(), &item_enum.attrs, item_enum);
        self.record_attributes(enum_node_id, &item_enum.attrs, &[]);
    }

    // Visit impl blocks
    fn visit_item_impl(&mut self, item_impl: &'ast ItemImpl) {
        let impl_span = self.state.item_span(item_impl.span().byte_range());
        let impl_name = name_impl(item_impl, self.state); // Use helper to generate a name for the impl block
        #[cfg(feature = "cfg_eval")]
        {
            use crate::parser::visitor::attribute_processing_syn1::should_include_item;
            let active_cfg = &self.state.active_cfg;

            if !should_include_item(&item_impl.attrs, active_cfg) {
                return; // Skip this item due to cfg
            }
        }

        // --- CFG Handling (Raw Strings) ---
        let scope_cfgs = self.state.current_scope_cfgs.clone();
        let item_cfgs =
            self.state
                .with_call_cfgs(super::attribute_processing_syn1::extract_cfg_strings(
                    &item_impl.attrs,
                ));
        let provisional_effective_cfgs: Vec<String> = scope_cfgs
            .iter()
            .cloned()
            .chain(item_cfgs.iter().cloned())
            .collect();
        let cfg_bytes = calculate_cfg_hash_bytes(&provisional_effective_cfgs);
        // --- End CFG Handling ---

        // Register the new node ID and get parent module ID
        let registration_result =
            self.register_repeatable(&impl_name, ItemKind::Impl, cfg_bytes.as_deref());
        if registration_result.is_none() {
            return;
        } // Skip if parent module not found
        let (impl_any_id, parent_mod_id) = registration_result.unwrap();

        self.debug_new_id(&impl_name, impl_any_id); // Log with the generated name, now uses trace!

        // Process self type,
        // // Case 1: Simple struct
        // impl MyStruct {}
        // // item_impl.self_ty = Type::Path for "MyStruct"
        //
        // // Case 2: Generic struct
        // impl<T> MyStruct<T> {}
        // // item_impl.self_ty = Type::Path for "MyStruct<T>"
        //
        // // Case 3: Trait impl
        // impl MyTrait for MyStruct {}
        // // item_impl.self_ty = Type::Path for "MyStruct"
        // // item_impl.trait_ = Some for "MyTrait"

        // Pushing parent node base id to stack BEFORE generating self type.
        // Use helper function for logging
        let impl_node_id: ImplNodeId = impl_any_id.try_into().unwrap();
        self.push_primary_scope(&impl_name, impl_node_id.into(), &provisional_effective_cfgs); // Clone cfgs for push
        let self_type_id = get_or_create_type(self.state, &item_impl.self_ty);

        // Process trait type if it's a trait impl
        // Without `..`, so that a new field of `syn` does not compile until it is stored.
        let ItemImpl {
            attrs: _,
            // `default impl`, which no version of Rust has yet in full. It is not stored.
            defaultness: _,
            unsafety,
            impl_token: _,
            generics: _,
            trait_: _,
            self_ty: _,
            brace_token: _,
            items: _,
        } = item_impl;

        let trait_type_id = item_impl
            .trait_
            .as_ref()
            .map(|(_, path, _)| get_or_create_trait_ref(self.state, path));

        let items = self.impl_items(&item_impl.items);

        // Process generic parameters for impl block
        let generic_params = self.process_generics_syn1(&item_impl.generics);
        let where_predicates = self.process_where_predicates_syn1(&item_impl.generics);

        // Create info struct and then the node
        let impl_node = ImplNode {
            id: impl_node_id,
            span: impl_span,
            self_type: self_type_id,
            trait_type: trait_type_id,
            is_negative: matches!(item_impl.trait_, Some((Some(_), _, _))),
            is_unsafe: unsafety.is_some(),
            derived_by: self.state.source.derived().map(|derived| derived.by),
            methods: Vec::new(),
            assoc_consts: Vec::new(),
            assoc_types: Vec::new(),
            generic_params,
            where_predicates,
            attributes: extract_attributes(&item_impl.attrs),
            docstring: extract_docstring(&item_impl.attrs),
            cfgs: item_cfgs,
        };
        let typed_impl_id = impl_node.impl_id();
        trace!(target:"duplicate_impl", "{:-^40}
            ---- impl_node_id: {} --
            current_file_path: {}
            current_module_path: {:?}
            current_mod: {:?}\nimpl_node: {:#?}\n{:-^40}", "", impl_node_id, self.state.current_file_path, self.state.current_module, self.state.current_module_path, impl_node, "");

        // Add the impl node to the graph
        self.state.code_graph.impls.push(impl_node);
        self.state.add_impl_items(typed_impl_id, items);

        // Add the Contains relation for the impl itself
        let contains_relation = SyntacticRelation::Contains {
            source: parent_mod_id,
            target: PrimaryNodeId::from(typed_impl_id), // Use category enum
        };
        self.state.code_graph.relations.push(contains_relation);

        // Pop the impl's scope using the helper *after* visiting children
        self.pop_primary_scope(&impl_name);
        self.record_attributes(typed_impl_id, &item_impl.attrs, &[]);
    }

    // Visit trait definitions
    fn visit_item_trait(&mut self, item_trait: &'ast ItemTrait) {
        #[cfg(feature = "cfg_eval")]
        {
            use crate::parser::visitor::attribute_processing_syn1::should_include_item;
            let active_cfg = &self.state.active_cfg;

            if !should_include_item(&item_trait.attrs, active_cfg) {
                return; // Skip this item due to cfg
            }
        }
        let trait_name = item_trait.ident.to_string();

        // --- CFG Handling (Raw Strings) ---
        let scope_cfgs = self.state.current_scope_cfgs.clone();
        let item_cfgs =
            self.state
                .with_call_cfgs(super::attribute_processing_syn1::extract_cfg_strings(
                    &item_trait.attrs,
                ));
        let provisional_effective_cfgs: Vec<String> = scope_cfgs
            .iter()
            .cloned()
            .chain(item_cfgs.iter().cloned())
            .collect();
        let cfg_bytes = calculate_cfg_hash_bytes(&provisional_effective_cfgs);
        // --- End CFG Handling ---

        // Register the new node ID and get parent module ID
        let registration_result =
            self.register_new_node_id(&trait_name, ItemKind::Trait, cfg_bytes.as_deref());
        if registration_result.is_none() {
            return;
        } // Skip if parent module not found
        let (trait_any_id, parent_mod_id) = registration_result.unwrap();

        self.debug_new_id(&trait_name, trait_any_id); // Now uses trace!

        let trait_typed_id: TraitNodeId = trait_any_id.try_into().unwrap();
        self.push_primary_scope(
            &trait_name,
            PrimaryNodeId::from(trait_typed_id),
            &provisional_effective_cfgs,
        );

        let visibility = convert_visibility_syn1(&item_trait.vis);
        let items = self.trait_items(&item_trait.items, &visibility, 0);

        // Process generic parameters
        let generic_params = self.process_generics_syn1(&item_trait.generics);
        let where_predicates = self.process_where_predicates_syn1(&item_trait.generics);

        // Process super traits
        let supers = split_bounds(self.state, &item_trait.supertraits);

        // Pop the trait's ID from the scope stack AFTER processing its generics/supertraits
        // Note: This pop happens *before* visiting children, which might be incorrect
        // if generics/where clauses need the trait scope. Let's move the pop after visit.
        // self.state.current_primary_defn_scope.pop(); // Moved below

        // Extract doc comments and other attributes
        let docstring = extract_docstring(&item_trait.attrs);
        let attributes = extract_attributes(&item_trait.attrs);

        // Without `..`, so that a new field of `syn` does not compile until it is stored.
        let ItemTrait {
            attrs: _,
            vis: _,
            unsafety,
            auto_token,
            trait_token: _,
            ident: _,
            generics: _,
            colon_token: _,
            supertraits: _,
            brace_token: _,
            items: _,
        } = item_trait;

        // Construct TraitNode directly
        let trait_node = TraitNode {
            id: trait_typed_id, // Use typed ID
            name: trait_name.clone(),
            span: self.state.item_span(item_trait.span().byte_range()),
            visibility: convert_visibility_syn1(&item_trait.vis),
            is_unsafe: unsafety.is_some(),
            is_auto: auto_token.is_some(),
            methods: Vec::new(),
            assoc_consts: Vec::new(),
            assoc_types: Vec::new(),
            generic_params,
            where_predicates,
            super_traits: supers.traits,
            super_lifetimes: supers.lifetimes,
            associated_type_bounds: Vec::new(),
            attributes,
            docstring,
            tracking_hash: Some(
                self.state
                    .generate_tracking_hash(&item_trait.to_token_stream()),
            ),
            cfgs: item_cfgs.clone(),
        };

        // Add the trait node to the graph
        self.state.code_graph.traits.push(trait_node);
        self.state.add_trait_items(trait_typed_id, items);

        // Add the Contains relation for the trait itself
        let contains_relation = SyntacticRelation::Contains {
            source: parent_mod_id,
            target: PrimaryNodeId::from(trait_typed_id), // Use typed trait ID
        };
        self.state.code_graph.relations.push(contains_relation);

        // Pop the trait's scope using the helper *after* visiting children
        self.pop_primary_scope(&trait_name);
        self.record_attributes(trait_typed_id, &item_trait.attrs, &[]);
    }

    fn visit_item_mod(&mut self, module: &'ast syn1::ItemMod) {
        #[cfg(feature = "cfg_eval")]
        {
            use crate::parser::visitor::attribute_processing_syn1::should_include_item;
            let active_cfg = &self.state.active_cfg;

            if !should_include_item(&module.attrs, active_cfg) {
                return; // Skip this item due to cfg
            }
        }
        let module_name = module.ident.to_string();

        // --- CFG Handling (Raw Strings) ---
        let scope_cfgs = self.state.current_scope_cfgs.clone();
        let item_cfgs =
            self.state
                .with_call_cfgs(super::attribute_processing_syn1::extract_cfg_strings(
                    &module.attrs,
                ));
        let provisional_effective_cfgs: Vec<String> = scope_cfgs
            .iter()
            .cloned()
            .chain(item_cfgs.iter().cloned())
            .collect();
        let cfg_bytes = calculate_cfg_hash_bytes(&provisional_effective_cfgs);
        // --- End CFG Handling ---

        // Register the new node ID and get parent module ID
        // Note: This assumes the parent module was already registered.
        let registration_result =
            self.register_new_node_id(&module_name, ItemKind::Module, cfg_bytes.as_deref());
        if registration_result.is_none() {
            return;
        } // Skip if parent module not found
        let (module_any_id, parent_mod_id) = registration_result.unwrap();

        self.debug_mod_stack(); // Now uses trace!

        let span = self.state.item_span(module.span().byte_range());

        self.debug_new_id(&module_name, module_any_id); // Now uses trace!

        // Save current path before entering module
        let parent_path = self.state.current_module_path.clone();

        // Update path for nested module visitation
        self.state.current_module_path.push(module_name.clone());

        // Process module contents

        // Create module node with proper path tracking
        // Create module node with proper hierarchy tracking
        let module_def = match &module.content {
            Some(_) => ModuleKind::Inline {
                items: Vec::new(),
                span,
                // Inline modules don't store their own CFG here; it's part of the scope.
            },
            None => ModuleKind::Declaration {
                declaration_span: span,
                resolved_definition: None, // Resolved during phase 3 resolution
                                           // cfgs removed from here, belongs on ModuleNode
            },
        };

        // Convert module ID
        let module_typed_id: ModuleNodeId = module_any_id.try_into().unwrap();

        // Construct ModuleNode directly
        let module_node = ModuleNode {
            id: module_typed_id, // Use typed ID
            name: module_name.clone(),
            path: self.state.current_module_path.clone(), // Path before restoring parent
            visibility: convert_visibility_syn1(&module.vis),
            attributes: extract_attributes(&module.attrs),
            docstring: extract_docstring(&module.attrs),
            imports: Vec::new(), // Imports added later in visit_item_use/extern_crate
            exports: Vec::new(), // Exports handled during resolution phase
            span,
            tracking_hash: Some(self.state.generate_tracking_hash(&module.to_token_stream())),
            module_def,
            cfgs: item_cfgs,
        };

        // Restore parent path *after* creating the node with its path
        self.state.current_module_path = parent_path;

        // Log stack changes
        self.state.current_module.push(module_node.name.clone());
        self.log_push("current module", &self.state.current_module);
        self.state
            .current_module_path
            .push(module_node.name.clone());
        self.log_push("current_module_path", &self.state.current_module_path); // Now uses trace!

        // Add the node to the graph
        let module_index = self.state.code_graph.modules.len();
        self.state.code_graph.modules.push(module_node);
        self.record_attributes(module_typed_id, &module.attrs, &[]);
        if unclear_attribute(&module.attrs, &self.state.decided).is_some() {
            self.state.unclear_modules.insert(module_typed_id.into());
        }

        // Add the Contains relation for the module itself
        let contains_relation = SyntacticRelation::Contains {
            source: parent_mod_id,
            target: PrimaryNodeId::from(module_typed_id), // Use typed module ID
        };
        self.state.code_graph.relations.push(contains_relation);

        // Push the module's scope using the helper *before* visiting children
        self.push_primary_scope(
            &module_name,
            PrimaryNodeId::from(module_typed_id), // Use PrimaryNodeId for scope
            &provisional_effective_cfgs,
        );

        let keeps_macros = module
            .attrs
            .iter()
            .any(|attr| attr.path.is_ident("macro_use"));
        self.state.entries.push(Entry::Step(match &module.content {
            Some(_) => Step::Enter(Entered::Module {
                module: module_index,
                builds: self.state.active_cfg.builds(&provisional_effective_cfgs),
                is_open: self
                    .state
                    .active_cfg
                    .is_by_script(&provisional_effective_cfgs),
            }),
            None => Step::File {
                module: module_index,
                keeps_macros,
                builds: self.state.active_cfg.builds(&provisional_effective_cfgs),
                is_open: self
                    .state
                    .active_cfg
                    .is_by_script(&provisional_effective_cfgs),
            },
        }));
        // Continue visiting children.
        visit::visit_item_mod(self, module);
        if module.content.is_some() {
            self.state
                .entries
                .push(Entry::Step(Step::Leave { keeps_macros }));
        }
        self.state
            .hide_if_macro_use(&convert(&module.attrs), Hides::Below(None));

        // Pop the module's scope using the helper *after* visiting children
        self.pop_primary_scope(&module_name);

        let popped_mod = self.state.current_module.pop();
        // Removed #[cfg] block
        self.log_pop("current_module", popped_mod, &self.state.current_module); // Now uses trace!

        let popped_path = self.state.current_module_path.pop();
        // Removed #[cfg] block
        self.log_pop(
            // Now uses trace!
            "current_module_path",
            popped_path,
            &self.state.current_module_path,
        );
    }

    /// Visits `use` statements during AST traversal.
    ///
    /// # Current Limitations
    /// - Does not handle macro-generated `use` statements (MVP exclusion)
    /// - `pub use` re-exports are treated as regular imports
    ///
    /// # Flow
    /// 1. Captures raw path segments and spans
    /// 2. Normalizes `self`/`super` prefixes
    /// 3. Stores statements in `VisitorState` for later resolution
    fn visit_item_use(&mut self, use_item: &'ast syn1::ItemUse) {
        let is_in_named_scope = self
            .state
            .current_primary_defn_scope
            .last()
            .is_some_and(|scope| {
                let is_module = |id: PrimaryNodeId| id.kind() == ItemKind::Module;
                scope.item().is_some_and(is_module) || scope.block().is_some()
            });
        tracing::trace!(target: "some_target",
            "
is_in_named_scope: {}
current_primary_defn_scope is module: {:?}", 
            is_in_named_scope,
            self.state.current_primary_defn_scope.last());
        if !is_in_named_scope {
            tracing::trace!(target: "some_target", "
use statement primary scope: {:?}
use statement ident: {:?}
", self.state.current_primary_defn_scope, use_item.tree.to_token_stream().to_string());
            tracing::trace!(target: "some_target", "use statement : {:?}", self.state.current_primary_defn_scope);
            return;
        }
        let item_clone = use_item.clone().to_token_stream().to_string();
        tracing::trace!("use statement: {}", item_clone);
        #[cfg(feature = "cfg_eval")]
        {
            use crate::parser::visitor::attribute_processing_syn1::should_include_item;
            let active_cfg = &self.state.active_cfg;

            if !should_include_item(&use_item.attrs, active_cfg) {
                return; // Skip this item due to cfg
            }
        }
        // --- CFG Handling (Raw Strings) ---
        let scope_cfgs = self.state.current_scope_cfgs.clone();
        let item_cfgs =
            self.state
                .with_call_cfgs(super::attribute_processing_syn1::extract_cfg_strings(
                    &use_item.attrs,
                ));
        let provisional_effective_cfgs: Vec<String> = scope_cfgs
            .iter()
            .cloned()
            .chain(item_cfgs.iter().cloned())
            .collect();
        let cfg_bytes = calculate_cfg_hash_bytes(&provisional_effective_cfgs);
        // --- End CFG Handling ---

        // Process the use tree first
        let colons = use_item.leading_colon;
        let colons = colons.map(|colons| colons.spans[0].byte_range().start);
        let base_path = self.state.front(colons).words();

        let vis_kind = convert_visibility_syn1(&use_item.vis);

        // Call the modified function and handle the Result
        let imports_result =
            self.process_use_tree(&use_item.tree, base_path, cfg_bytes.as_deref(), &vis_kind);

        tracing::trace!(target: VISITOR_TARGET_TRACE, "{:?}", imports_result);
        let first = self.state.code_graph.use_statements.len();
        // Get a mutable reference to the graph only once
        let graph = &mut self.state.code_graph;
        let current_module_path = &self.state.current_module_path;

        // Add all imports to the current module
        if let Some(module) = graph
            .modules
            .iter_mut()
            .find(|m| &m.path == current_module_path)
        {
            let parent_mod_id = module.module_id();

            // Process imports only if process_use_tree succeeded
            match imports_result {
                Ok(mut imports) => {
                    for import_node in &mut imports {
                        import_node.cfgs = item_cfgs.clone();
                        import_node.attributes = extract_attributes(&use_item.attrs);
                        import_node.docstring = extract_docstring(&use_item.attrs);
                    }
                    for import_node in imports {
                        trace!(target: "some_target", "\n\tmodule name: {}\t\nimport: {:?}",module.name, import_node);
                        let typed_import_id = import_node.import_id();

                        // Add Contains relation (Import is a PrimaryNode)
                        let contains_relation = SyntacticRelation::Contains {
                            source: parent_mod_id,
                            target: PrimaryNodeId::from(typed_import_id),
                        };
                        graph.relations.push(contains_relation);

                        // Add ModuleImports relation
                        let module_import_relation = SyntacticRelation::ModuleImports {
                            source: parent_mod_id,
                            target: typed_import_id,
                        };
                        graph.relations.push(module_import_relation);

                        // Add the node itself
                        graph.use_statements.push(import_node.clone());
                        // Add to module's imports list

                        module.imports.push(import_node);
                    }
                }
                Err(err) => {
                    // Log the error from process_use_tree, but don't stop parsing
                    error!(target: VISITOR_TARGET_TRACE, "Error processing use tree: {}", err);
                }
            }
        } else {
            tracing::warn!(target: VISITOR_TARGET_TRACE, "Could not find parent module for use statement at path {:?}. Imports not added.", current_module_path);
        }
        // Continue visiting
        visit::visit_item_use(self, use_item);
        let mut parts = Vec::new();
        parts_of_use(&use_item.tree, &mut parts);
        self.state.record_uses(
            first,
            &parts,
            &provisional_effective_cfgs,
            &convert(&use_item.attrs),
        );
        if let Some(node) = self.state.code_graph.use_statements.get(first) {
            self.record_attributes(node.id, &use_item.attrs, &[]);
        } else {
            // `use name::{};` has no node.
            self.refuse_derive(&use_item.attrs, &[]);
        }
    }

    /// Visit extern crate item, e.g. `extern crate serde;`
    /// Note that these may be renamed, e.g. `extern crate serde as MySerde;`
    /// This visit method will:
    ///     - Create an `ImportNode` for the extern crate and add it to current_module.imports
    ///     - Adds a new `Contains` relation with current module (through `add_contains_rel`)
    ///     - `NodeId::Synthetic` created through `add_contains_rel` using the *visible name*.
    fn visit_item_extern_crate(&mut self, extern_crate: &'ast syn1::ItemExternCrate) {
        #[cfg(feature = "cfg_eval")]
        {
            use crate::parser::visitor::attribute_processing_syn1::should_include_item;
            let active_cfg = &self.state.active_cfg;

            if !should_include_item(&extern_crate.attrs, active_cfg) {
                return; // Skip this item due to cfg
            }
        }
        // --- CFG Handling (Raw Strings) ---
        let scope_cfgs = self.state.current_scope_cfgs.clone();
        let item_cfgs =
            self.state
                .with_call_cfgs(super::attribute_processing_syn1::extract_cfg_strings(
                    &extern_crate.attrs,
                ));
        let provisional_effective_cfgs: Vec<String> = scope_cfgs
            .iter()
            .cloned()
            .chain(item_cfgs.iter().cloned())
            .collect();
        let cfg_bytes = calculate_cfg_hash_bytes(&provisional_effective_cfgs);
        // --- End CFG Handling ---

        // Determine the visible name (alias or original name)
        let visible_name = extern_crate
            .rename
            .as_ref()
            .map(|(_, id)| id.to_string()) // Use the rename identifier if present
            .unwrap_or_else(|| extern_crate.ident.to_string()); // Otherwise, use the original identifier

        // Register the new node ID and get parent module ID
        // Two crates may both be `as _`, and one crate may be named twice.
        let id_key = format!("{} as {visible_name}", extern_crate.ident);
        let registration_result = self.register_repeatable(
            &id_key,
            ItemKind::ExternCrate, // Use correct kind
            cfg_bytes.as_deref(),  // Pass CFG bytes
        );
        // If registration fails (e.g., no parent module found), skip this item
        if registration_result.is_none() {
            return;
        }
        let (import_any_id, parent_mod_id) = registration_result.unwrap();

        self.debug_new_id(&visible_name, import_any_id); // Log with visible name, now uses trace!

        let crate_name = extern_crate.ident.to_string();
        let span = self.state.item_span(extern_crate.span().byte_range());

        // Convert import ID
        let typed_import_id: ImportNodeId = import_any_id.try_into().unwrap();

        // Construct ImportNode directly
        let import_node = ImportNode {
            id: typed_import_id, // Use typed ID
            span,
            source_path: vec![crate_name.clone()],
            kind: ImportKind::ExternCrate(convert_visibility_syn1(&extern_crate.vis)),
            visible_name: extern_crate
                .rename
                .as_ref()
                .map(|(_, id)| id.to_string())
                .unwrap_or_else(|| crate_name.clone()),
            original_name: extern_crate.rename.as_ref().map(|_| crate_name.clone()),
            is_glob: false,
            is_self_import: false,
            attributes: extract_attributes(&extern_crate.attrs),
            docstring: extract_docstring(&extern_crate.attrs),
            cfgs: item_cfgs,
        };

        // Add the node to the graph and module list
        if let Some(module) = self
            .state
            .code_graph
            .modules
            .iter_mut()
            .find(|m| m.id == parent_mod_id)
        // Find by parent ID
        {
            module.imports.push(import_node.clone());
        }
        let first = self.state.code_graph.use_statements.len();
        self.state.code_graph.use_statements.push(import_node);
        self.state
            .hide_if_macro_use(&convert(&extern_crate.attrs), Hides::Prelude);
        // A macro cannot put `$crate` here.
        self.state.record_uses(
            first,
            &[(1, 0)],
            &provisional_effective_cfgs,
            &convert(&extern_crate.attrs),
        );
        self.record_attributes(typed_import_id, &extern_crate.attrs, &[]);

        // Add Contains relation (Import is a PrimaryNode)
        let contains_relation = SyntacticRelation::Contains {
            source: parent_mod_id,
            target: PrimaryNodeId::from(typed_import_id),
        };
        self.state.code_graph.relations.push(contains_relation);

        // Add ModuleImports relation
        let module_import_relation = SyntacticRelation::ModuleImports {
            source: parent_mod_id,
            target: typed_import_id,
        };
        self.state.code_graph.relations.push(module_import_relation);

        // Continue visiting
        visit::visit_item_extern_crate(self, extern_crate);
    }

    // Visit constant items
    fn visit_item_const(&mut self, item_const: &'ast syn1::ItemConst) {
        #[cfg(feature = "cfg_eval")]
        {
            use crate::parser::visitor::attribute_processing_syn1::should_include_item;
            let active_cfg = &self.state.active_cfg;

            if !should_include_item(&item_const.attrs, active_cfg) {
                return; // Skip this item due to cfg
            }
        }
        let const_name = item_const.ident.to_string();

        // --- CFG Handling (Raw Strings) ---
        let scope_cfgs = self.state.current_scope_cfgs.clone();
        let item_cfgs =
            self.state
                .with_call_cfgs(super::attribute_processing_syn1::extract_cfg_strings(
                    &item_const.attrs,
                ));
        let provisional_effective_cfgs: Vec<String> = scope_cfgs
            .iter()
            .cloned()
            .chain(item_cfgs.iter().cloned())
            .collect();
        let cfg_bytes = calculate_cfg_hash_bytes(&provisional_effective_cfgs);
        // --- End CFG Handling ---

        // Register the new node ID and get parent module ID
        // A module can have any number of `const _`.
        let registration_result = if const_name == "_" {
            self.register_repeatable(&const_name, ItemKind::Const, cfg_bytes.as_deref())
        } else {
            self.register_new_node_id(&const_name, ItemKind::Const, cfg_bytes.as_deref())
        };
        if registration_result.is_none() {
            return;
        } // Skip if parent module not found
        let (const_any_id, parent_mod_id) = registration_result.unwrap();

        self.debug_new_id(&const_name, const_any_id); // Now uses trace!

        let span = self.state.item_span(item_const.span().byte_range());

        // Process the type
        self.state.types.of_value = const_any_id.try_into().ok();
        let type_id = get_or_create_type(self.state, &item_const.ty);
        self.state.types.of_value = None;

        // Extract the value expression as a string
        let value = Some(self.state.source_text(&item_const.expr));

        // Extract doc comments and other attributes
        let docstring = extract_docstring(&item_const.attrs);
        let attributes = extract_attributes(&item_const.attrs);

        // Convert const ID
        let typed_const_id: crate::parser::nodes::ConstNodeId = const_any_id.try_into().unwrap();
        let inner = self
            .state
            .read_value_syn1(typed_const_id, span, &item_const.expr);

        // Construct ConstNode directly
        let const_node = ConstNode {
            id: typed_const_id, // Use typed ID
            name: const_name.clone(),
            span,
            visibility: convert_visibility_syn1(&item_const.vis),
            type_id,
            value,
            attributes,
            docstring,
            tracking_hash: Some(
                self.state
                    .generate_tracking_hash(&item_const.to_token_stream()),
            ),
            cfgs: item_cfgs,
        };

        // Add the constant node to the graph
        self.state.code_graph.consts.push(const_node);
        self.record_attributes(typed_const_id, &item_const.attrs, &[]);

        // Add the Contains relation
        let contains_relation = SyntacticRelation::Contains {
            source: parent_mod_id,
            target: PrimaryNodeId::from(typed_const_id), // Use typed const ID
        };
        self.state.code_graph.relations.push(contains_relation);

        // Nested items inside const blocks must hash against the const scope rather than the
        // surrounding module, otherwise identical local items in sibling consts collide.
        self.push_primary_scope(
            &const_name,
            typed_const_id.into(),
            &provisional_effective_cfgs,
        );
        self.visit_items_of_value(&item_const.expr, inner, &provisional_effective_cfgs);
        self.pop_primary_scope(&const_name);
    }

    // Visit static items
    fn visit_item_static(&mut self, item_static: &'ast syn1::ItemStatic) {
        #[cfg(feature = "cfg_eval")]
        {
            use crate::parser::visitor::attribute_processing_syn1::should_include_item;
            let active_cfg = &self.state.active_cfg;

            if !should_include_item(&item_static.attrs, active_cfg) {
                return; // Skip this item due to cfg
            }
        }
        let static_name = item_static.ident.to_string();
        let span = self.state.item_span(item_static.span().byte_range());
        let added = self.add_static(StaticItem {
            attrs: &item_static.attrs,
            vis: &item_static.vis,
            name: &item_static.ident,
            ty: &item_static.ty,
            is_mutable: item_static.mutability.is_some(),
            value: Some(self.state.source_text(&item_static.expr)),
            span,
            tokens: item_static.to_token_stream(),
            block_cfgs: &[],
        });
        let Some((static_id, cfgs)) = added else {
            return;
        };
        let inner = self
            .state
            .read_value_syn1(static_id, span, &item_static.expr);

        // Nested items inside static initializers must hash against the static scope for the same
        // reason as consts.
        self.push_primary_scope(&static_name, static_id.into(), &cfgs);
        self.visit_items_of_value(&item_static.expr, inner, &cfgs);
        self.pop_primary_scope(&static_name);
    }

    // Visit macro definitions (macro_rules!)
    fn visit_item_macro(&mut self, item_macro: &'ast syn1::ItemMacro) {
        if item_macro.ident.is_none() {
            self.record_macro_call(
                &item_macro.attrs,
                &item_macro.mac,
                item_macro.span().byte_range(),
                None,
            );
            return;
        }
        #[cfg(feature = "cfg_eval")]
        {
            use crate::parser::visitor::attribute_processing_syn1::should_include_item;
            let active_cfg = &self.state.active_cfg;

            if !should_include_item(&item_macro.attrs, active_cfg) {
                return; // Skip this item due to cfg
            }
        }
        let calls_own = extract_attributes(&item_macro.attrs)
            .iter()
            .filter(|attribute| attribute.name == "macro_export")
            .any(|attribute| attribute.args == ["local_inner_macros"]);
        let is_exported = item_macro
            .attrs
            .iter()
            .any(|attr| attr.path.is_ident("macro_export"));

        // Determine visibility based on #[macro_export]
        let visibility = if is_exported {
            VisibilityKind::Public
        } else {
            // Macros defined without #[macro_export] follow module scoping rules.
            // Represent this as Inherited, meaning visibility depends on the containing module.
            VisibilityKind::Inherited
        };

        // Original suggestion had a check here to potentially skip non-exported macros.
        // Let's remove that skip for now and process all encountered macro_rules! definitions,
        // assigning appropriate visibility. We can filter later if needed.
        // if !is_exported && visibility == VisibilityKind::Inherited {
        //     return; // Reconsider this later if we only want exported/explicitly pub macros
        // }

        let macro_name = item_macro
            .ident
            .as_ref()
            .map(|ident| ident.to_string())
            .unwrap_or_else(|| "unnamed_macro".to_string());

        // --- CFG Handling (Raw Strings) ---
        let scope_cfgs = self.state.current_scope_cfgs.clone();
        let item_cfgs =
            self.state
                .with_call_cfgs(super::attribute_processing_syn1::extract_cfg_strings(
                    &item_macro.attrs,
                ));
        let provisional_effective_cfgs: Vec<String> = scope_cfgs
            .iter()
            .cloned()
            .chain(item_cfgs.iter().cloned())
            .collect();
        let cfg_bytes = calculate_cfg_hash_bytes(&provisional_effective_cfgs);
        // --- End CFG Handling ---

        // Register the new node ID and get parent module ID
        let registration_result =
            self.register_repeatable(&macro_name, ItemKind::Macro, cfg_bytes.as_deref());
        if registration_result.is_none() {
            return;
        } // Skip if parent module not found
        let (macro_any_id, parent_mod_id) = registration_result.unwrap();

        self.debug_new_id(&macro_name, macro_any_id); // Now uses trace!

        let span = self.state.item_span(item_macro.span().byte_range());

        let body = Some(item_macro.mac.tokens.to_string());
        let docstring = extract_docstring(&item_macro.attrs);
        let attributes = extract_attributes(&item_macro.attrs);

        // Convert macro ID
        let typed_macro_id: crate::parser::nodes::MacroNodeId = macro_any_id.try_into().unwrap();

        let hash = self
            .state
            .generate_tracking_hash(&item_macro.to_token_stream());

        // Construct MacroNode directly
        let macro_node = MacroNode {
            id: typed_macro_id, // Use typed ID
            name: macro_name,
            span,
            visibility,
            kind: MacroKind::DeclarativeMacro,
            attributes,
            docstring,
            body,
            tracking_hash: Some(hash),
            cfgs: item_cfgs,
        };

        // Add the macro node to the graph
        self.state.code_graph.macros.push(macro_node);
        self.record_attributes(typed_macro_id, &item_macro.attrs, &[]);

        // Add the Contains relation
        let contains_relation = SyntacticRelation::Contains {
            source: parent_mod_id,
            target: PrimaryNodeId::from(typed_macro_id), // Use typed macro ID
        };
        self.state.code_graph.relations.push(contains_relation);

        let rules = inside(&item_macro.mac.delimiter);
        self.state.define_macro(
            typed_macro_id,
            &item_macro.ident.as_ref().unwrap().to_string(),
            hash,
            rules,
            &provisional_effective_cfgs,
            Marks {
                is_sure: self.state.is_as_written(&convert(&item_macro.attrs)),
                is_exported,
                calls_own,
                std: None,
            },
        );

        // Do NOT recurse into the macro body with visit::visit_item_macro
    }
}

/// Helper function to name item_impol in visit_item_impl
fn name_impl(item_impl: &ItemImpl, state: &VisitorState) -> String {
    // Naming:
    // `impl MyStruct { ... }`
    // `self_type_str`: `"MyStruct"`
    // `trait_str`: `None`
    //   `impl_name`:** `"impl MyStruct"`
    //
    // `impl<T: Display> MyStruct<T> { ... }`
    // `self_type_str`: `"MyStruct < T >"` (Note: `to_token_stream` includes spaces around `< >`)
    // `trait_str`: `None`
    //   `impl_name`:** `"impl MyStruct < T >"`
    //
    // `impl MyTrait for MyStruct { ... }`
    // `self_type_str`: `"MyStruct"`
    // `trait_str`: `Some("MyTrait")`
    // `impl_name`: `"impl MyTrait for MyStruct"`
    //     let self_type_str = item_impl.self_ty.to_token_stream().to_string();
    //     let trait_str = item_impl
    //         .trait_
    //         .as_ref()
    //         .map(|(_, path, _)| path.to_token_stream().to_string());
    //     let impl_generics_str = item_impl.generics.to_token_stream().to_string();
    //
    //     match trait_str {
    //         Some(t) => format!("impl {} for {}", t, self_type_str),
    //         None => format!("impl {}", self_type_str),
    //     }
    // }
    let self_type_str = type_to_string(state.with_types(&item_impl.self_ty));

    // Get the impl's own generics (e.g., <T: Debug> in impl<T: Debug> MyType<T>)
    let impl_generics_str = format_generics_for_name(&item_impl.generics, state);

    let mut name_parts = vec!["impl".to_string()];

    if !impl_generics_str.is_empty() {
        name_parts.push(impl_generics_str);
    }

    if let Some((_, trait_path, _)) = &item_impl.trait_ {
        let trait_str = state.with_types(trait_path).to_string();
        let normalized_trait_str = trait_str
            .split_whitespace()
            .collect::<Vec<&str>>()
            .join(" ");
        name_parts.push(normalized_trait_str);
        name_parts.push("for".to_string());
    }

    name_parts.push(self_type_str);

    name_parts.join(" ")
}
// Helper to format generics (params and where clause) into a canonical string
fn format_generics_for_name(generics: &syn1::Generics, state: &VisitorState) -> String {
    let mut parts = Vec::new();

    if !generics.params.is_empty() {
        let params_str = generics
            .params
            .iter()
            .map(|p| {
                let s = state.with_types(p).to_string();
                s.split_whitespace().collect::<Vec<&str>>().join(" ")
            })
            .collect::<Vec<_>>()
            .join(", ");
        parts.push(format!("<{}>", params_str));
    }

    if let Some(where_clause) = &generics.where_clause {
        let s = state.with_types(where_clause).to_string();
        let where_str = s.split_whitespace().collect::<Vec<&str>>().join(" ");
        parts.push(where_str);
    }
    parts.join(" ")
}
// Helper to get a simplified string for a type, trying to resolve "Self" if possible
// This is a conceptual helper; actual resolution of "Self" is complex and
// might not be fully possible at this stage without more context.
// For now, we'll rely on what syn gives us for self_ty.
fn type_to_string(ty: proc_macro2::TokenStream) -> String {
    // Normalize whitespace and remove extra spaces from token stream
    let s = ty.to_string();
    s.split_whitespace().collect::<Vec<&str>>().join(" ")
}

/// An item whose name is that of a type or trait. A module has steps of its own, and an `extern crate` is an import.
#[rustfmt::skip]
pub(in crate::parser) fn type_item(item: &syn1::Item) -> Option<(&syn1::Ident, &syn1::Visibility, &[syn1::Attribute])> {
    use syn1::Item::*;
    Some(match item {
        Enum(item) => (&item.ident, &item.vis, &item.attrs),
        Struct(item) => (&item.ident, &item.vis, &item.attrs),
        Trait(item) => (&item.ident, &item.vis, &item.attrs),
        TraitAlias(item) => (&item.ident, &item.vis, &item.attrs),
        Type(item) => (&item.ident, &item.vis, &item.attrs),
        Union(item) => (&item.ident, &item.vis, &item.attrs),
        Const(_) | ExternCrate(_) | Fn(_) | ForeignMod(_) | Impl(_) | Macro(_) | Mod(_)
        | Static(_) | Use(_) | Verbatim(_) => return None,
        _ => return None,
    })
}

/// An item whose name stands for one item only.
fn named_item(item: &syn1::Item) -> Option<(ItemKind, &syn1::Ident, &[syn1::Attribute])> {
    Some(match item {
        syn1::Item::Const(item) if item.ident != "_" => (ItemKind::Const, &item.ident, &item.attrs),
        syn1::Item::Enum(item) => (ItemKind::Enum, &item.ident, &item.attrs),
        syn1::Item::Fn(item) => (ItemKind::Function, &item.sig.ident, &item.attrs),
        syn1::Item::Mod(item) => (ItemKind::Module, &item.ident, &item.attrs),
        syn1::Item::Static(item) => (ItemKind::Static, &item.ident, &item.attrs),
        syn1::Item::Struct(item) => (ItemKind::Struct, &item.ident, &item.attrs),
        syn1::Item::Trait(item) => (ItemKind::Trait, &item.ident, &item.attrs),
        syn1::Item::Type(item) => (ItemKind::TypeAlias, &item.ident, &item.attrs),
        syn1::Item::Union(item) => (ItemKind::Union, &item.ident, &item.attrs),
        _ => return None,
    })
}

fn named_impl_item(item: &syn1::ImplItem) -> Option<(ItemKind, &syn1::Ident)> {
    Some(match item {
        syn1::ImplItem::Const(item) => (ItemKind::AssocConst, &item.ident),
        syn1::ImplItem::Method(item) => (ItemKind::Method, &item.sig.ident),
        syn1::ImplItem::Type(item) => (ItemKind::AssocType, &item.ident),
        _ => return None,
    })
}

fn named_trait_item(item: &syn1::TraitItem) -> Option<(ItemKind, &syn1::Ident)> {
    Some(match item {
        syn1::TraitItem::Const(item) => (ItemKind::AssocConst, &item.ident),
        syn1::TraitItem::Method(item) => (ItemKind::Method, &item.sig.ident),
        syn1::TraitItem::Type(item) => (ItemKind::AssocType, &item.ident),
        _ => return None,
    })
}

/// The bytes between the brackets of a macro call or definition.
pub(super) fn inside(brackets: &syn1::MacroDelimiter) -> Range<usize> {
    let whole = match brackets {
        syn1::MacroDelimiter::Paren(brackets) => brackets.span,
        syn1::MacroDelimiter::Brace(brackets) => brackets.span,
        syn1::MacroDelimiter::Bracket(brackets) => brackets.span,
    };
    let whole = whole.byte_range();
    whole.start + 1..whole.end - 1
}

/// The parts of a `use {a::b, c}` that have a path of their own: how many names each brings, and where it starts.
fn parts_of_use(tree: &syn1::UseTree, parts: &mut Vec<(usize, usize)>) {
    match tree {
        syn1::UseTree::Path(path) => {
            let mut names = Vec::new();
            parts_of_use(&path.tree, &mut names);
            let count = names.iter().map(|(count, _)| count).sum();
            parts.push((count, path.ident.span().byte_range().start));
        }
        syn1::UseTree::Group(group) => {
            for tree in &group.items {
                parts_of_use(tree, parts);
            }
        }
        tree => parts.push((1, tree.span().byte_range().start)),
    }
}
