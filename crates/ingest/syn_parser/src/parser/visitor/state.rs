// TODO: Go through the #needslinking tags in comments to make real links to other doc comments.

use crate::parser::graph::CodeGraph;
use crate::parser::nodes::{
    AnyNodeId, AnyNodeIdConversionError, GeneratesAnyNodeId, GenericParamNodeId, SecondaryNodeId,
}; // Import AnyNodeIdConversionError, GenericParamNodeId
use crate::parser::nodes::{
    AssociatedItemNodeId, MacroCall, MacroCallOwner, PrimaryNodeId, TypeScopeId, UnreadItem,
};
use crate::parser::type_nodes::TypeConflict;
use crate::parser::types::{
    GenericParamKind, GenericParamNode, LifetimeWherePredicate, TypeWherePredicate, VisibilityKind,
    WherePredicate,
};
use crate::parser::visitor::cfg_evaluator::ActiveCfg;
use crate::utils::logging::LogErrorConversion; // Import the new logging trait
use log::error;
use ploke_core::{ItemKind, PackagePath};
use proc_macro2::TokenStream;
use quote::ToTokens;
use syn::parse::{ParseStream, Parser};
use syn::spanned::Spanned;
use syn::{Attribute, FnArg, Generics, Pat, PatIdent, Visibility};

use super::attribute_processing::{extract_cfg_strings, should_include_item};
use super::calculate_cfg_hash_bytes;
use super::new_words::NewWords;
use super::type_processing::{
    TypeNodes, binder_names, const_text, get_or_create_type, lifetime_name, type_bounds,
};

use {
    crate::parser::nodes::ParamData, ploke_core::TrackingHash, std::collections::HashMap,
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
    pub(crate) current_primary_defn_scope: Vec<PrimaryNodeId>,
    /// Stack tracking the NodeId of the current secondary node definition scope (e.g., enum
    /// variant). See the `push_secondary_scope` method for more. #needslinking
    pub(crate) current_secondary_defn_scope: Vec<SecondaryNodeId>,
    /// Stack tracking the NodeId of the current primary node definition scope (e.g., struct, fn, impl, trait)
    pub(crate) current_assoc_defn_scope: Vec<AssociatedItemNodeId>,
    /// The items around the present place whose names a type can see, the innermost last.
    pub(super) type_scopes: Vec<TypeScopeId>,
    pub(super) type_nodes: TypeNodes,
    /// The combined raw CFG strings inherited from the current scope (file, module, struct, field, etc.)
    pub(crate) current_scope_cfgs: Vec<String>,
    /// Stack to save/restore `current_scope_cfgs` when entering/leaving scopes.
    pub(crate) cfg_stack: Vec<Vec<String>>,
    /// Active configuration for cfg evaluation
    #[cfg(feature = "cfg_eval")]
    pub active_cfg: ActiveCfg,

    /// How often each ID of something repeatable was asked for. See [`Self::repeatable_node_id`].
    pub(crate) repeats: HashMap<AnyNodeId, usize>,
    /// What the parsed text of the file is missing. Only `code_visitor_syn1.rs` has such words.
    pub(super) new_words: NewWords,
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
        let count = self.repeats.entry(first).or_insert(0);
        *count += 1;
        match *count - 1 {
            0 => first,
            number => self.generate_synthetic_node_id(&format!("{name}#{number}"), kind, cfg_bytes),
        }
    }

    pub(crate) fn new(
        crate_namespace: Uuid,
        current_file_path: PackagePath,
        active_cfg: ActiveCfg,
    ) -> Self {
        Self {
            code_graph: CodeGraph {
                functions: Vec::new(),
                defined_types: Vec::new(),
                type_graph: Vec::new(), // Filled by `finish`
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
            type_scopes: Vec::new(),
            type_nodes: TypeNodes::default(),
            #[cfg(feature = "cfg_eval")]
            active_cfg,
            repeats: HashMap::new(),
            new_words: NewWords::default(),
        }
    }

    /// Enters an item that can have others inside it, or whose names its types see.
    pub(super) fn enter_primary<I>(&mut self, id: I)
    where
        I: Copy + Into<PrimaryNodeId> + Into<TypeScopeId>,
    {
        self.current_primary_defn_scope.push(id.into());
        self.type_scopes.push(id.into());
    }

    pub(super) fn leave_primary(&mut self) -> Option<PrimaryNodeId> {
        self.type_scopes.pop();
        self.current_primary_defn_scope.pop()
    }

    /// Enters an associated item whose names its types see.
    pub(super) fn enter_assoc<I>(&mut self, id: I)
    where
        I: Copy + Into<AssociatedItemNodeId> + Into<TypeScopeId>,
    {
        self.current_assoc_defn_scope.push(id.into());
        self.type_scopes.push(id.into());
    }

    pub(super) fn leave_assoc(&mut self) -> Option<AssociatedItemNodeId> {
        self.type_scopes.pop();
        self.current_assoc_defn_scope.pop()
    }

    /// The graph of the file, with its type nodes.
    pub(super) fn finish(mut self) -> Result<CodeGraph, Box<TypeConflict>> {
        self.code_graph.type_graph = self.type_nodes.finish()?;
        Ok(self.code_graph)
    }

    /// Records a macro call in the place of an item. In a function body it is a statement, which is not
    /// part of the graph.
    pub(crate) fn record_macro_call(
        &mut self,
        path: Vec<String>,
        own_cfgs: Vec<String>,
        span: (usize, usize),
    ) {
        let scope = self.current_primary_defn_scope.last().copied();
        let Some(owner) = scope.and_then(MacroCallOwner::in_scope) else {
            return;
        };
        let mut cfgs = self.current_scope_cfgs.clone();
        cfgs.extend(own_cfgs);
        self.code_graph.macro_calls.push(MacroCall {
            path,
            owner,
            span,
            cfgs,
        });
    }

    /// Records what the parser gives back as plain tokens in the place of an item.
    pub(super) fn record_unread_item(&mut self, item: impl ToTokens) {
        let item = self.new_words.restore(item.to_token_stream());
        let split = |input: ParseStream| {
            let attributes = input.call(Attribute::parse_outer)?;
            Ok((attributes, input.parse::<TokenStream>()?))
        };
        let place = item.span().byte_range();
        // If they cannot be read either, no condition is known, and the item is reported.
        let (attributes, code) = split.parse2(item.clone()).unwrap_or((Vec::new(), item));
        if !should_include_item(&attributes, &self.active_cfg) {
            return;
        }
        let scope = self.current_primary_defn_scope.last().copied();
        let Some(owner) = scope.and_then(MacroCallOwner::in_scope) else {
            return;
        };
        let is_doc = |attribute: &&Attribute| attribute.path().is_ident("doc");
        let shown = attributes.iter().filter(|attribute| !is_doc(attribute));
        let shown = shown.map(ToTokens::to_token_stream).chain([code]);
        self.code_graph.unread_items.push(UnreadItem {
            text: shown.collect::<TokenStream>().to_string(),
            file: self.current_file_path.as_path().to_path_buf(),
            owner,
            span: (place.start, place.end),
            cfgs: [
                &self.current_scope_cfgs[..],
                &extract_cfg_strings(&attributes),
            ]
            .concat(),
        });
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
            FnArg::Typed(syn::PatType {
                attrs: _,
                pat,
                colon_token: _,
                ty,
            }) => {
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
            // `&'a mut self` has the type `&'a mut Self`.
            FnArg::Receiver(syn::Receiver {
                attrs: _,
                reference: _,
                mutability,
                self_token: _,
                colon_token: _,
                ty,
            }) => {
                // The receiver's type (`Self`, `Box<Self>`, etc.)
                let type_id = get_or_create_type(self, ty);

                Some(ParamData {
                    name: Some("self".to_string()),
                    type_id,
                    is_mutable: mutability.is_some(),
                    is_self: true,
                })
            }
        }
    }
    // Process generic parameters
    pub(crate) fn process_generics(&mut self, generics: &Generics) -> Vec<GenericParamNode> {
        let mut params = Vec::new();

        let Generics {
            lt_token: _,
            params: written,
            gt_token: _,
            // See `process_where_predicates`.
            where_clause: _,
        } = generics;

        for (i, param) in written.iter().enumerate() {
            let attributes = super::attribute_processing::generic_param_attributes(param);
            #[cfg(feature = "cfg_eval")]
            if !super::attribute_processing::should_include_item(attributes, &self.active_cfg) {
                continue;
            }
            match param {
                syn::GenericParam::Type(syn::TypeParam {
                    attrs: _,
                    ident,
                    colon_token: _,
                    bounds,
                    eq_token: _,
                    default,
                }) => {
                    let bounds = type_bounds(self, bounds);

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
                            bounds,
                            default: default_type,
                        },
                    });
                }
                syn::GenericParam::Lifetime(syn::LifetimeParam {
                    attrs: _,
                    lifetime,
                    colon_token: _,
                    bounds,
                }) => {
                    let bounds = bounds.iter().map(|bound| bound.ident.to_string());
                    let bounds: Vec<String> = bounds.collect();

                    // Calculate CFG hash based on the *current scope*
                    let generic_cfg_bytes = calculate_cfg_hash_bytes(&self.current_scope_cfgs);

                    // Generate ID for the generic parameter node, pass ItemKind::GenericParam and cfg_bytes
                    let generated_any_id = self.generate_synthetic_node_id(
                        &format!("generic_lifetime_{}", lifetime.ident), // Use a distinct name format
                        ItemKind::GenericParam,
                        generic_cfg_bytes.as_deref(), // Pass calculated bytes
                    );
                    let param_node_id: GenericParamNodeId = generated_any_id
                        .try_into()
                        .inspect_err(|e: &AnyNodeIdConversionError| {
                            self.log_generic_param_id_conversion_error(
                                &lifetime.ident.to_string(),
                                ItemKind::GenericParam,
                                *e,
                            );
                        })
                        .unwrap();

                    params.push(GenericParamNode {
                        id: param_node_id, // Now correctly typed
                        kind: GenericParamKind::Lifetime {
                            name: lifetime.ident.to_string(),
                            bounds,
                        },
                    });
                }
                syn::GenericParam::Const(syn::ConstParam {
                    attrs: _,
                    const_token: _,
                    ident,
                    colon_token: _,
                    ty,
                    eq_token: _,
                    default,
                }) => {
                    let type_id = super::type_processing::get_or_create_type(self, ty);

                    // Calculate CFG hash based on the *current scope*
                    let generic_cfg_bytes = calculate_cfg_hash_bytes(&self.current_scope_cfgs);

                    // Generate ID for the generic parameter node, pass ItemKind::GenericParam and cfg_bytes
                    let generated_any_id = self.generate_synthetic_node_id(
                        &format!("generic_const_{}", ident), // Use a distinct name format
                        ItemKind::GenericParam,
                        generic_cfg_bytes.as_deref(), // Pass calculated bytes
                    );
                    let param_node_id: GenericParamNodeId = generated_any_id
                        .try_into()
                        .inspect_err(|e: &AnyNodeIdConversionError| {
                            self.log_generic_param_id_conversion_error(
                                &ident.to_string(),
                                ItemKind::GenericParam,
                                *e,
                            );
                        })
                        .unwrap(); // Keep the unwrap as requested

                    params.push(GenericParamNode {
                        id: param_node_id, // Now correctly typed
                        kind: GenericParamKind::Const {
                            name: ident.to_string(),
                            type_id,
                            default: default.as_ref().map(const_text),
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
        let predicates = where_clause.predicates.iter();
        let predicates = predicates.map(|predicate| match predicate {
            syn::WherePredicate::Type(syn::PredicateType {
                lifetimes,
                bounded_ty,
                colon_token: _,
                bounds,
            }) => {
                let bounds = type_bounds(self, bounds);
                WherePredicate::Type(TypeWherePredicate {
                    binder: binder_names(lifetimes),
                    subject: get_or_create_type(self, bounded_ty),
                    bounds,
                })
            }
            syn::WherePredicate::Lifetime(syn::PredicateLifetime {
                lifetime,
                colon_token: _,
                bounds,
            }) => WherePredicate::Lifetime(LifetimeWherePredicate {
                lifetime: lifetime_name(lifetime),
                bounds: bounds.iter().map(lifetime_name).collect(),
            }),
            _ => unreachable!("`supported_syntax` rejects other predicates"),
        });
        predicates.collect()
    }
    // Move extract_docstring and extract_attributes to attribute_processing.rs
}
