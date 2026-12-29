// TODO: Go through the #needslinking tags in comments to make real links to other doc comments.

use crate::parser::graph::CodeGraph;
use crate::parser::nodes::{
    AnyNodeId, AnyNodeIdConversionError, GeneratesAnyNodeId, GenericParamNodeId, SecondaryNodeId,
}; // Import AnyNodeIdConversionError, GenericParamNodeId
use crate::parser::nodes::{
    AssociatedItemNodeId, MacroCall, MacroCallOwner, PrimaryNodeId, TypeScopeId,
};
use crate::parser::type_nodes::TypeConflict;
use crate::parser::type_slots::TraitTypeUseId;
use crate::parser::types::{
    GenericParamKind, GenericParamNode, TypeWherePredicate, VisibilityKind,
};
use crate::parser::visitor::cfg_evaluator::ActiveCfg;
use crate::utils::logging::LogErrorConversion; // Import the new logging trait
use log::error;
use ploke_core::{ItemKind, PackagePath};
use quote::ToTokens;
use syn::{FnArg, Generics, Pat, PatIdent, PatType, TypeParam, Visibility};

use super::calculate_cfg_hash_bytes;
use super::type_processing::{TypeNodes, get_or_create_trait_bound_type, get_or_create_type};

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

    pub(crate) fn generate_tracking_hash(
        &self,
        item_tokens: &proc_macro2::TokenStream,
    ) -> TrackingHash {
        // Directly call the core generation function using state context
        TrackingHash::generate(self.crate_namespace, &self.current_file_path, item_tokens)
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
                    let bounds: Vec<TraitTypeUseId> = bounds
                        .iter()
                        .filter_map(|bound| self.process_type_bound(bound))
                        .collect();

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
                syn::GenericParam::Lifetime(lifetime_def) => {
                    let bounds: Vec<String> = lifetime_def
                        .bounds
                        .iter()
                        .map(|bound| self.process_lifetime_bound(bound))
                        .collect();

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
                        },
                    });
                }
            }
        }

        params
    }

    pub(crate) fn process_where_predicates(
        &mut self,
        generics: &Generics,
    ) -> Vec<TypeWherePredicate> {
        let Some(where_clause) = &generics.where_clause else {
            return Vec::new();
        };

        where_clause
            .predicates
            .iter()
            .filter_map(|predicate| match predicate {
                syn::WherePredicate::Type(predicate) => {
                    let bounds: Vec<TraitTypeUseId> = predicate
                        .bounds
                        .iter()
                        .filter_map(|bound| self.process_type_bound(bound))
                        .collect();
                    if bounds.is_empty() {
                        return None;
                    }
                    Some(TypeWherePredicate {
                        subject: get_or_create_type(self, &predicate.bounded_ty),
                        bounds,
                    })
                }
                // Lifetime predicates do not currently participate in typed
                // type graph traversal.
                syn::WherePredicate::Lifetime(_) => None,
                _ => None,
            })
            .collect()
    }

    /// Process type bounds for generics
    // Only handles trait bounds for now
    fn process_type_bound(&mut self, bound: &syn::TypeParamBound) -> Option<TraitTypeUseId> {
        match bound {
            syn::TypeParamBound::Trait(trait_bound) => {
                Some(get_or_create_trait_bound_type(self, trait_bound))
            }
            // TODO: How should lifetime bounds be represented in the type graph?
            // For now, create a placeholder type ID. Revisit during Phase 3 resolution.
            // USER note: Not handling lifetimes for now, we don't need that granular of
            // information for first implementation of RAG, maybe later for static analysis
            //
            // syn::TypeParamBound::Lifetime(lt) => {
            //     // Create a synthetic type for the lifetime bound
            //     let type_id = self.generate_synthetic_node_id("lifetime_bound", lt); // Placeholder
            //
            //     self.code_graph.type_graph.push(TypeNode {
            //         id: type_id,
            //         kind: TypeKind::Named {
            //             // Or a new TypeKind::LifetimeBound?
            //             path: vec!["lifetime".to_string()],
            //             is_fully_qualified: false,
            //         },
            //         related_types: Vec::new(),
            //     });
            //     type_id
            // }

            // Handle `Verbatim` or future variants if necessary
            _ => {
                None
                // Possible option for handling this, but not a good one. We don't want to clutter
                // up our parser with unprocessed and unknown type bounds.
                // let type_id = self.generate_synthetic_type_id("unknown_type_bound"); // Placeholder
                // type_id
            }
        }
    }

    fn process_lifetime_bound(&mut self, bound: &syn::Lifetime) -> String {
        bound.ident.to_string()
    }
    // Move extract_docstring and extract_attributes to attribute_processing.rs
}
