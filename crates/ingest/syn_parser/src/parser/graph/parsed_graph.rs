use crate::{
    discovery::DependencyMap as _,
    parser::diagnostics::{TRACE_TARGET_MERGE, TRACE_TARGET_PRUNE, emit_json_diagnostic},
    resolve::{
        ModuleTreeError, PruningResult, TreeRelation, UnlinkedModuleInfo, module_tree::ModuleTree,
    },
};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
};
use tracing::{Level, info, info_span, instrument};

use crate::utils::logging::LOG_TARGET_MOD_TREE_BUILD;

use super::*;
use thiserror::Error; // Add thiserror

#[derive(Error, Debug, Clone, PartialEq)]
pub enum ParsedGraphError {
    #[error("Crate context is missing, cannot determine root path.")]
    MissingCrateContext,
    #[error("Internal error: Expected exactly one crate context, found multiple.")]
    MultipleCrateContexts, // Should not happen with Option, but good practice
    #[error("Root file not found at file path '{0}' in graph.")]
    RootFileNotFound(PathBuf),
    #[error("Duplicate root module file path '{0}' found in graph.")]
    DuplicateRootFile(PathBuf),
}

#[derive(Debug, Deserialize, serde::Serialize, Clone)]
pub struct ParsedCodeGraph {
    /// The absolute path of the file that was parsed.
    pub file_path: PathBuf,
    /// The UUID namespace of the crate this file belongs to.
    pub crate_namespace: Uuid,
    /// The resulting code graph from parsing the file.
    pub graph: CodeGraph,
    /// Crate Context for target crate, such as name, dependencies, etc.
    pub crate_context: Option<CrateContext>,
    /// `cfg` names on items that only the package's build script could decide. They count as unset.
    #[serde(default)]
    pub undecided_cfgs: BTreeSet<String>,
}

#[derive(Debug, Clone)]
pub struct RootGraphPartition {
    pub root_graphs: Vec<ParsedCodeGraph>,
    pub merged_non_root_graph: Option<ParsedCodeGraph>,
    pub selected_root_paths: Vec<PathBuf>,
}

impl RootGraphPartition {
    pub fn merge_for_root(&self, selected_root: &Path) -> Result<ParsedCodeGraph, SynParserError> {
        let root_graph = self
            .root_graphs
            .iter()
            .find(|graph| graph.file_path == selected_root)
            .cloned()
            .ok_or_else(|| {
                SynParserError::ParsedGraphError(ParsedGraphError::RootFileNotFound(
                    selected_root.to_path_buf(),
                ))
            })?;

        let mut to_merge = vec![root_graph];
        if let Some(non_root) = &self.merged_non_root_graph {
            to_merge.push(non_root.clone());
        }
        ParsedCodeGraph::merge_new(to_merge)
    }
}

fn root_selection_key(path: &Path) -> (u8, PathBuf) {
    let rank = match path.file_name().and_then(|name| name.to_str()) {
        Some("main.rs") => 0,
        Some("lib.rs") => 1,
        _ => 2,
    };
    (rank, path.to_path_buf())
}

impl ParsedCodeGraph {
    pub fn new(file_path: PathBuf, crate_namespace: Uuid, graph: CodeGraph) -> Self {
        Self {
            file_path,
            crate_namespace,
            graph,
            crate_context: None,
            undecided_cfgs: BTreeSet::new(),
        }
    }

    /// Returns a set of dependency names declared in the crate's Cargo.toml.
    ///
    /// Returns an empty set if the crate context (including dependency information)
    /// is not available.
    pub fn dependency_names(&self) -> HashSet<String> {
        self.crate_context
            .as_ref()
            .map(|ctx| {
                // Using the DependencyMap trait's names() method:
                ctx.dependencies()
                    .names()
                    .cloned()
                    .collect::<HashSet<String>>()
                // Alternatively, if accessing the inner map directly:
                // ctx.dependencies.0.keys().cloned().collect::<HashSet<String>>()
            })
            .unwrap_or_default() // Return empty HashSet if crate_context is None
    }

    // TODO: Turn this test back on once we complete the migration to using typed ids.
    /// Returns an iterator over the dependency names declared in the crate's Cargo.toml.
    ///
    /// Returns an empty iterator if the crate context (including dependency information)
    /// is not available. This avoids cloning the names or collecting into a new structure.
    ///
    /// # Example
    /// ```ignore
    /// # use syn_parser::parser::ParsedCodeGraph; // Adjust path
    /// # use std::collections::HashMap;
    /// # let graph: ParsedCodeGraph = /* ... initialize ... */;
    /// for dep_name in graph.iter_dependency_names() {
    ///     println!("Dependency: {}", dep_name);
    /// }
    /// ```
    pub fn iter_dependency_names(&self) -> impl Iterator<Item = &str> + '_ {
        self.crate_context
            .as_ref()
            .map(|ctx| ctx.dependencies().names().map(|s| s.as_str())) // Map &String -> &str
            .into_iter() // Convert Option<impl Iterator> -> impl Iterator<Item = impl Iterator>
            .flatten() // Flatten the outer iterator
    }

    #[instrument(target = TRACE_TARGET_MERGE, skip_all, fields(graph_count = graphs.len()))]
    pub fn partition_by_selected_roots(
        graphs: Vec<Self>,
    ) -> Result<RootGraphPartition, SynParserError> {
        if graphs.is_empty() {
            return Err(SynParserError::MergeRequiresInput);
        }

        let selected_root_paths: HashSet<PathBuf> = graphs
            .iter()
            .filter(|graph| graph.crate_context.is_some())
            .map(|graph| graph.file_path.clone())
            .collect();

        if selected_root_paths.is_empty() {
            return Err(SynParserError::ParsedGraphError(
                ParsedGraphError::MissingCrateContext,
            ));
        }

        let mut ordered_selected_roots = selected_root_paths.into_iter().collect_vec();
        ordered_selected_roots.sort();

        let mut root_graphs = Vec::new();
        let mut non_root_graphs = Vec::new();
        for graph in graphs {
            if ordered_selected_roots.contains(&graph.file_path) {
                root_graphs.push(graph);
            } else {
                non_root_graphs.push(graph);
            }
        }

        let merged_non_root_graph = if non_root_graphs.is_empty() {
            None
        } else {
            Some(ParsedCodeGraph::merge_new(non_root_graphs)?)
        };

        Ok(RootGraphPartition {
            root_graphs,
            merged_non_root_graph,
            selected_root_paths: ordered_selected_roots,
        })
    }

    /// Merges every parsed graph in `graphs` by concatenation, without dropping alternate crate
    /// roots. Use this when building a **per-crate union** graph for storage (one namespace, all
    /// target roots), then use per-compilation-unit masks to narrow views.
    ///
    /// Unlike [`Self::merge_new`], this does **not** discard other root graphs when multiple
    /// `CrateContext` roots exist.
    #[instrument(skip_all, fields(graph_count = graphs.len()))]
    pub fn merge_union_all_roots(graphs: Vec<Self>) -> Result<Self, SynParserError> {
        if graphs.is_empty() {
            return Err(SynParserError::MergeRequiresInput);
        }

        let mut graph_iter = graphs.into_iter();
        let mut merged = graph_iter.next().expect("non-empty");
        for g in graph_iter {
            merged.append_all(g)?;
        }

        Ok(merged)
    }

    /// Merge all root graphs plus the merged non-root graph from a [`RootGraphPartition`].
    pub fn merge_union_from_partition(
        partition: &RootGraphPartition,
    ) -> Result<Self, SynParserError> {
        let mut graphs: Vec<Self> = partition.root_graphs.iter().cloned().collect();
        if let Some(nr) = &partition.merged_non_root_graph {
            graphs.push(nr.clone());
        }
        Self::merge_union_all_roots(graphs)
    }

    /// Merges the files of one package and builds a [`ModuleTree`] for each Cargo target root.
    ///
    /// `crate::` means something different in a library and in each binary, so targets are linked
    /// separately. The graph is shared: it keeps every file that at least one target reaches, once.
    #[instrument(target = TRACE_TARGET_MERGE, skip_all, fields(graph_count = graphs.len()))]
    pub fn merge_targets(graphs: Vec<Self>) -> Result<(Self, Vec<ModuleTree>), SynParserError> {
        let partition = Self::partition_by_selected_roots(graphs)?;
        let mut trees = Vec::with_capacity(partition.selected_root_paths.len());
        for root in &partition.selected_root_paths {
            let (tree, _) = partition
                .merge_for_root(root)?
                .build_module_tree_for_root_path(root)
                .map_err(|err| {
                    SynParserError::InternalState(format!("Failed to build module tree: {err}"))
                })?;
            trees.push(tree);
        }

        let mut merged = Self::merge_union_from_partition(&partition)?;
        let unreached = merged.files_outside_trees(&trees);
        merged.prune(unreached);
        Ok((merged, trees))
    }

    /// Lists the file modules that no tree contains and, separately, what is defined in them.
    fn files_outside_trees(&self, trees: &[ModuleTree]) -> PruningResult {
        let pruned_module_ids: HashSet<ModuleNodeId> = self
            .modules()
            .iter()
            .filter(|module| module.is_file_based())
            .map(|module| module.id)
            .filter(|id| !trees.iter().any(|tree| tree.modules().contains_key(id)))
            .collect();

        let mut children: HashMap<AnyNodeId, Vec<AnyNodeId>> = HashMap::new();
        for relation in self.relations() {
            children
                .entry(relation.source())
                .or_default()
                .push(relation.target());
        }
        let mut pruned_item_ids: HashSet<AnyNodeId> =
            pruned_module_ids.iter().map(|id| id.as_any()).collect();
        let mut queue = pruned_item_ids.iter().copied().collect_vec();
        while let Some(id) = queue.pop() {
            for child in children.get(&id).into_iter().flatten() {
                if pruned_item_ids.insert(*child) {
                    queue.push(*child);
                }
            }
        }

        let pruned_relations = self
            .relations()
            .iter()
            .filter(|relation| {
                pruned_item_ids.contains(&relation.source())
                    || pruned_item_ids.contains(&relation.target())
            })
            .copied()
            .map(TreeRelation::new)
            .collect();
        pruned_item_ids.retain(
            |id| !matches!(id, AnyNodeId::Module(module) if pruned_module_ids.contains(module)),
        );

        PruningResult {
            pruned_module_ids,
            pruned_item_ids,
            pruned_relations,
            unresolved_nodes: Vec::new(),
        }
    }

    /// Merges the files of a single target. Use [`Self::merge_targets`] for a whole package.
    #[instrument(target = TRACE_TARGET_MERGE, skip_all, fields(graph_count = graphs.len()), level = Level::DEBUG)]
    pub fn merge_new(mut graphs: Vec<Self>) -> Result<Self, SynParserError> {
        let roots = graphs
            .iter()
            .filter(|graph| graph.crate_context.is_some())
            .map(|graph| graph.file_path.display())
            .unique_by(|path| path.to_string())
            .collect_vec();
        if roots.len() > 1 {
            return Err(SynParserError::InternalState(format!(
                "merge_new takes the files of one target, but found the roots {}",
                roots.iter().join(", ")
            )));
        }

        let mut new_graph = { graphs.pop().ok_or(SynParserError::MergeRequiresInput)? };

        // Preserve crate context from any graph
        let mut found_context = new_graph.crate_context.take();
        for mut graph in graphs {
            if found_context.is_none() {
                found_context = graph.crate_context.take();
                if let Some(ref ctx) = found_context {
                    tracing::trace!(
                        "name: {}, root_file: {:?}, files: {:#?}",
                        ctx.name,
                        ctx.root_file(),
                        ctx.files
                    );
                } else {
                    tracing::trace!("no crate_context found");
                }
            }
            new_graph.append_all(graph)?;
        }

        new_graph.crate_context = found_context;

        #[cfg(feature = "validate")]
        {
            ParsedCodeGraph::debug_relationships(&new_graph);
            if let Ok(root_file) = new_graph.root_file() {
                tracing::debug!(target: "validate",
                    "{} <- {}",
                    "Validating".log_step(),
                    root_file.display(),
                );
            } else {
                tracing::debug!(target: "validate", "{} <- <no root file>", "Validating".log_step());
            }
            if !new_graph.validate_unique_rels() {
                let _ = emit_json_diagnostic(
                    "merge_new_validate_unique_rels_failed",
                    &json!({
                        "function": "ParsedCodeGraph::merge_new",
                        "file_path": new_graph.file_path.display().to_string(),
                        "graph_node_count": new_graph.node_count(),
                        "relation_count": new_graph.relations().len(),
                    }),
                );
            }
            assert!(new_graph.validate_unique_rels());
        }

        Ok(new_graph)
    }

    // ANCHOR: parsed_graph_append_all
    #[instrument(target = TRACE_TARGET_MERGE, skip_all, fields(left_file = ?self.file_path.as_path(), right_file = ?other.file_path.as_path()))]
    pub fn append_all(&mut self, mut other: Self) -> Result<(), SynParserError> {
        self.graph.functions.append(&mut other.graph.functions);
        self.graph
            .defined_types
            .append(&mut other.graph.defined_types);
        self.graph.type_graph.append(&mut other.graph.type_graph);
        self.graph.impls.append(&mut other.graph.impls);
        self.graph.traits.append(&mut other.graph.traits);
        self.graph.relations.append(&mut other.graph.relations);
        self.graph.modules.append(&mut other.graph.modules);
        self.graph.consts.append(&mut other.graph.consts); // Use consts
        self.graph.statics.append(&mut other.graph.statics); // Use statics
        // Removed values append
        self.graph.macros.append(&mut other.graph.macros);
        self.graph
            .use_statements
            .append(&mut other.graph.use_statements);
        self.undecided_cfgs.append(&mut other.undecided_cfgs);

        #[cfg(feature = "validate")]
        {
            ParsedCodeGraph::debug_relationships(self);
            log::debug!(target: "validate",
                "{} <- {}",
                "Validating".log_step(),
                self.file_path.as_os_str().to_string_lossy()
            );
            if !self.validate_unique_rels() {
                let _ = emit_json_diagnostic(
                    "append_all_validate_unique_rels_failed",
                    &json!({
                        "function": "ParsedCodeGraph::append_all",
                        "file_path": self.file_path.display().to_string(),
                        "graph_node_count": self.node_count(),
                        "relation_count": self.relations().len(),
                    }),
                );
            }
            assert!(self.validate_unique_rels());
        }

        Ok(())
    }
    // ANCHOR_END: parsed_graph_append_all
    //  We already have the following `Relation`s from parsing that will be useful here:
    //
    // ModuleNode definition---Contains--------------> all primary nodes (NodeId)
    // ModuleNode -------------ModuleImports---------> ImportNode (NodeId)
    // NOTE: all `use` and `pub use` included in ModuleImports, not distinguished by relation
    //
    // The following are necessary to define during module tree construction:
    // (Must be constructed in this order)
    //
    // ModuleNode Delc---------ResolvesToDefinition--> ModuleNode definition
    // ModuleNode decl --------CustomPath------------> module defn for `#[path]` attribute
    // ImportNode--------------ReExport--------------> NodeId of reexported item
    //  Some Notes:
    //  ModuleImports - Note: Some duplication of concerns here, ModuleNode also has field for
    //  `imports` with all the nodes it imports - not just the ids, the full node. I think we were
    //  experimenting with trying to use nested data structures insted of parsing relations.
    //      - Note: Includes both `pub use` and `use` reexports/imports
    //
    //  - The NodeId of the ReExported item might be another re-export.
    // We need a new Relation to represent that connection, but it will be in a different set of
    // logical relations, whereas all of these relations are meant to be syntactically accurate.
    // Changed back to &self as graph is immutable again.
    #[instrument(target = TRACE_TARGET_PRUNE, skip_all, fields(self.file_path = ?self.file_path.as_path()))]
    pub fn build_module_tree(&self) -> Result<(ModuleTree, PruningResult), SynParserError> {
        #[cfg(feature = "validate")]
        {
            if !self.validate_unique_rels() {
                let _ = emit_json_diagnostic(
                    "build_module_tree_validate_unique_rels_failed",
                    &json!({
                        "function": "ParsedCodeGraph::build_module_tree",
                        "file_path": self.file_path.display().to_string(),
                        "graph_node_count": self.node_count(),
                        "relation_count": self.relations().len(),
                    }),
                );
            }
            assert!(self.validate_unique_rels());
        }
        let root_module = match self.get_root_module_checked() {
            Ok(root) => root,
            Err(SynParserError::ParsedGraphError(ParsedGraphError::RootFileNotFound(_))) => {
                self.select_default_root_module()?
            }
            Err(err) => return Err(err),
        };
        self.build_module_tree_from_root_module(root_module)
    }

    #[instrument(target = TRACE_TARGET_PRUNE, skip_all, fields(self.file_path = ?self.file_path.as_path(), root_file = ?root_file))]
    pub fn build_module_tree_for_root_path(
        &self,
        root_file: &Path,
    ) -> Result<(ModuleTree, PruningResult), SynParserError> {
        #[cfg(feature = "validate")]
        {
            if !self.validate_unique_rels() {
                let _ = emit_json_diagnostic(
                    "build_module_tree_for_root_path_validate_unique_rels_failed",
                    &json!({
                        "function": "ParsedCodeGraph::build_module_tree_for_root_path",
                        "file_path": self.file_path.display().to_string(),
                        "root_file": root_file.display().to_string(),
                        "graph_node_count": self.node_count(),
                        "relation_count": self.relations().len(),
                    }),
                );
            }
            assert!(self.validate_unique_rels());
        }
        let root_module = self.find_module_by_file_path_checked(root_file)?;
        self.build_module_tree_from_root_module(root_module)
    }

    fn build_module_tree_from_root_module(
        &self,
        root_module: &ModuleNode,
    ) -> Result<(ModuleTree, PruningResult), SynParserError> {
        info!(module_name = root_module.name);
        let mut tree = ModuleTree::new_from_root(root_module)?;
        // 1: Register all modules with their containment info
        for module in self.modules() {
            log_build_tree_processing_module(module);
            // Populates:
            //  - imports/reexports.
            //  - module declaration index
            //  - path_index for reverse lookup
            //  - checks for duplicate paths/ids, causes early return on error.
            tree.add_module(module.clone())?;
        }

        // ANCHOR: build_module_tree_relations_and_links
        // 2: Copies all relations, stores them as TreeRelation for type safety
        //      - Notably, includes `Contains` relations between parent definition module and all
        //      child elements, e.g. other module declarations. Includes file--contains-->items.
        //      - Does not include inter-file links, due to parallel parsing with no cross-channel
        //      communication.
        //      TODO: Add validation step for relations before adding them.
        tree.extend_relations(self.relations().iter().copied().map_into::<TreeRelation>());

        // 3: Build syntactic links
        //      - Creates `Relation::ResolvesToDefinition` link from
        //          module declaration --ResolvesToDefinition--> file-based module
        //      - Does not process `#[path = "..."]` attributes (see 4 below)
        if let Err(module_tree_error) = tree.link_mods_syntactic(self.modules()) {
            match module_tree_error {
                // Warn on this specific error, but it is safe to continue.
                // Indicates file-level module is not linked to the module tree through a parent.
                // The unlinked file-level module will either be processed by `#[path]` processing
                // below, or we return an error that the graph is inconsistend due to orphaned
                // module definitions.
                ModuleTreeError::FoundUnlinkedModules(unlinked_infos) => {
                    self.handle_unlinked_modules(unlinked_infos);
                }
                // All other erros fatal, meaning abort resolution but do not panic.
                _ => return Err(SynParserError::from(module_tree_error)),
            }
        }

        // 4: Process `#[path]` attributes, form `CustomPath` links
        //  - module declaration (with `#[path]`) --CustomPath--> file-based module
        //  - must run in this order:
        //      - resolve_pending_path_attrs
        //      - process_path_attributes
        //  - NOTE: consider moving these into a single method to remove the possibility of running
        //      them in the incorrect order.
        tree.resolve_pending_path_attrs()?;
        tree.process_path_attributes()?;

        // 5: Update tree.path_index using `CustomPath` relations to determine the canonical path
        //    of file-based modules with module declarations that have the `#[path]` attribute.
        //    NOTE: Decide on a best way to store and propogate the original mappings from
        //    file-system derived NodePath to canonical NodePath for use in processing incremental
        //    updates later. See method comments for more info.
        tree.update_path_index_for_custom_paths()?;
        #[cfg(feature = "validate")]
        tree.debug_validate_staging_after_custom_path_reindex();

        // WARNING: This logic has moved. We are now creating ReExports after the ModuleTree is
        // built and we have resolved Ids to Cannonical Ids. Delete this code once we have
        // implementation of reexport in a new place.
        //
        // Old Code for reference:
        // 6: Process re-export relationships beween `pub use` statements and the **modules** they
        //    are re-exporting (does not cover other items like structs, functions, etc)
        //    - should be reexport --ReExports--> item definition
        //    All errors here indicate we should abort, handle these in caller:
        //      ModuleTreeError::NodePathValidation(Box::new(e))
        //      ModuleTreeError::ConflictingReExportPath
        // tree.process_export_rels(self)?; // Re-exports processed after ID resolution

        // 6. Prune unlinked file modules from the ModuleTree state
        let pruned_items = tree.prune_unlinked_file_modules()?; // Call prune, graph is not modified
        #[cfg(feature = "validate")]
        tree.debug_validate_staging_empty_after_prune();
        if !pruned_items.pruned_module_ids.is_empty() {
            debug!(target: LOG_TARGET_MOD_TREE_BUILD, "Pruned {} unlinked modules, {} associated items, and {} relations from ModuleTree.",
                pruned_items.pruned_module_ids.len(),
                pruned_items.pruned_item_ids.len(),
                pruned_items.pruned_relations.len()
            );
            // TODO: Decide if/how to use pruned_items later (e.g., for diagnostics, incremental updates)
        }
        // 7. Link definitions to the import sites that bring them into scope (internal only).
        tree.link_definition_imports(self)?;
        // 8. Future post-merge type resolution should run after this point.
        //    By now the pass can rely on:
        //      - canonical module-tree structure
        //      - `#[path]` reconciliation
        //      - pruned file-module view
        //      - `ImportedBy` / `ReExports`-aware name visibility
        //    That is the earliest point where `TypeKind::Named` can be resolved without guessing.
        // ANCHOR_END: build_module_tree_relations_and_links
        // By the time we are finished, we should have all the necessary relations to form the path
        // of all defined items by ModuleTree's shortest_public_path method.
        //  - Contains: Module --> contained items
        //  - Imports:
        Ok((tree, pruned_items))
    }

    fn select_default_root_module(&self) -> Result<&ModuleNode, SynParserError> {
        self.modules()
            .iter()
            .filter(|module| module.path() == &vec!["crate".to_string()])
            .filter_map(|module| module.file_path().map(|path| (module, path)))
            .min_by(|(_, a), (_, b)| root_selection_key(a).cmp(&root_selection_key(b)))
            .map(|(module, _)| module)
            .ok_or(SynParserError::RootModuleNotFound)
    }

    /// Removes every node and relation that belongs to a module that was pruned
    /// from the `ModuleTree`.
    ///
    /// After `ModuleTree::prune_unlinked_file_modules` is executed it returns a
    /// `PruningResult` that lists the module IDs, item IDs and relation IDs that
    /// are no longer part of the tree.
    /// This method uses that list to delete the corresponding data from the
    /// concrete `ParsedCodeGraph` so that the graph and the tree stay in sync.
    ///
    /// **Note:** The current implementation is intentionally simple and may be
    /// optimized later.
    /// **Limitations:**
    /// - Type nodes that are only referenced by the pruned items
    ///   are *not* removed, so the graph may still contain “orphaned” types after
    ///   pruning.
    /// - Currently does not explictly verify that secondary node types Variant, Field, Param, and
    ///   GenericParam are removed, though implicitly these are removed since they are fields of
    ///   other primary nodes such as Struct.
    ///
    /// - reviewed by JL Jul 27, 2025
    /// - edited by JL Jul 28, 2025 (added limitation re: secondary nodes)
    #[instrument(target = TRACE_TARGET_PRUNE, skip_all, fields(self.file_path = ?self.file_path.as_path()), level = Level::DEBUG)]
    fn prune(&mut self, pruned_items: PruningResult) {
        // WARN: We are pruning all the unused items from the unlinked files, but that does not
        // include the unused types currently, meaning we could be ending up with unlinked types?
        // - Look into handling this problem within the way ModuleTree is handling types. It might
        // cause an issue later when we try to handle Canonical type ids, or earlier if there is
        // some behavior that relies on all items in the graph having a relation, and then there is
        // no relation found with type nodes (which I don't think we currently guarentee?).
        // NOTE: There are smarter ways of doing the below, this is just the easiest to write. We
        // could also be going through the children of the modules being removed, but I'd rather be
        // inefficient and hamfisted for now. Improve this later.
        //
        // -- handle pruning items
        let mut prune_counts = PruneCounts::default();
        tracing::debug!(unresolved_count = %self.unresolved_nodes().len(), unresolved_pruned = %pruned_items.unresolved_nodes.len());

        // WARN: We are not currently tracking the Field, Variant, GenericParam, or ExternCrate at
        // this granularity, removing them from the number of items being counted before and after
        // removal, since they are subfields of struct, enum, union, and TypeAlias(?)
        prune_counts.pruned_items_initial = pruned_items.pruned_item_ids.len();
        // Exclude secondary IDs and `Method`: methods live on `ImplNode` / `TraitNode` and are
        // removed when the parent is dropped; `retain` does not consult method IDs. Counting
        // `Method` in `len()` would inflate the expected removal count (see
        // `diagnose_prune_counts_serde_github_clone`).
        // ANCHOR: prune_methods_and_retain
        let pruned_item_ids: HashSet<AnyNodeId> = pruned_items
            .pruned_item_ids
            .iter()
            .copied()
            .filter(|id| {
                !matches!(id, AnyNodeId::Variant(_))
                    && !matches!(id, AnyNodeId::Field(_))
                    && !matches!(id, AnyNodeId::Param(_))
                    && !matches!(id, AnyNodeId::GenericParam(_))
                    && !matches!(id, AnyNodeId::Method(_))
            })
            .collect();
        prune_counts.removed_secondary_ids =
            prune_counts.pruned_items_initial - pruned_item_ids.len();

        // Methods live under `ImplNode` / `TraitNode`; module-tree BFS does not put their IDs in
        // `pruned_item_ids`, but removing an impl/trait removes all nested methods. Those removals
        // are counted in `prune_counts.methods` and must be added to the expected total.
        // See `diagnose_prune_counts_serde_github_clone` in tests/full/github_clones.rs.
        let orphan_method_count: usize = self
            .impls()
            .iter()
            .filter(|n| pruned_item_ids.contains(&n.id.as_any()))
            .flat_map(|imp| imp.methods.iter())
            .chain(
                self.traits()
                    .iter()
                    .filter(|n| pruned_item_ids.contains(&n.id.as_any()))
                    .flat_map(|tr| tr.methods.iter()),
            )
            .filter(|m| !pruned_item_ids.contains(&m.id.as_any()))
            .count();

        let func_count_pre = self.functions().len();
        self.functions_mut()
            .retain(|m| !pruned_item_ids.contains(&m.id.as_any()));
        prune_counts.functions = func_count_pre - self.functions().len();

        let defined_types_count_pre = self.defined_types().len();
        self.defined_types_mut()
            .retain(|defty| !pruned_item_ids.contains(&defty.any_id()));
        prune_counts.defined_types = defined_types_count_pre - self.defined_types().len();

        let consts_count_pre = self.consts().len();
        self.consts_mut()
            .retain(|m| !pruned_item_ids.contains(&m.id.as_any()));
        prune_counts.consts = consts_count_pre - self.consts().len();

        let statics_count_pre = self.statics().len();
        self.statics_mut()
            .retain(|m| !pruned_item_ids.contains(&m.id.as_any()));
        prune_counts.statics = statics_count_pre - self.statics().len();

        let macros_count_pre = self.macros().len();
        self.macros_mut()
            .retain(|m| !pruned_item_ids.contains(&m.id.as_any()));
        prune_counts.macros += macros_count_pre - self.macros().len();

        let use_statements_count_pre = self.use_statements().len();
        self.use_statements_mut()
            .retain(|m| !pruned_item_ids.contains(&m.id.as_any()));
        prune_counts.use_statements = use_statements_count_pre - self.use_statements().len();

        let methods_count_pre = self
            .impls()
            .iter()
            .flat_map(|imp| imp.methods.iter())
            .chain(self.traits().iter().flat_map(|tr| tr.methods.iter()))
            .count();
        let impls_count_pre = self.impls().len();
        self.impls_mut()
            .retain(|m| !pruned_item_ids.contains(&m.id.as_any()));
        prune_counts.impls = impls_count_pre - self.impls().len();

        let traits_count_pre = self.traits().len();
        self.traits_mut()
            .retain(|m| !pruned_item_ids.contains(&m.id.as_any()));
        prune_counts.traits = traits_count_pre - self.traits().len();

        let methods_count_post = self
            .impls()
            .iter()
            .flat_map(|imp| imp.methods.iter())
            .chain(self.traits().iter().flat_map(|tr| tr.methods.iter()))
            .count();
        prune_counts.methods = methods_count_pre - methods_count_post;
        // ANCHOR_END: prune_methods_and_retain

        // -- handle pruning module ids
        // file-based modules
        let modules_files_pre = self.modules().len();
        self.modules_mut()
            .retain(|m| !pruned_items.pruned_module_ids.contains(&m.id));
        prune_counts.file_modules = modules_files_pre - self.modules().len();

        // non-file-based modules (inline and declaration)
        let nonfile_modules_count_pre = self.modules().len();
        self.modules_mut()
            .retain(|m| !pruned_item_ids.contains(&m.id.as_any()));
        prune_counts.non_file_modules = nonfile_modules_count_pre - self.modules().len();
        if prune_counts.file_modules != pruned_items.pruned_module_ids.len() {
            let _ = emit_json_diagnostic(
                "prune_file_module_count_mismatch",
                &json!({
                    "function": "ParsedCodeGraph::prune",
                    "file_path": self.file_path.display().to_string(),
                    "expected_pruned_modules": pruned_items.pruned_module_ids.len(),
                    "actual_pruned_file_modules": prune_counts.file_modules,
                    "pruned_item_count": pruned_items.pruned_item_ids.len(),
                }),
            );
        }
        assert_eq!(
            prune_counts.file_modules,
            pruned_items.pruned_module_ids.len(),
            "Count of expected pruned modules vs. pruned modules does not match."
        );

        prune_counts.type_graph = self.type_graph().len();

        let expected_resolved_removals = pruned_item_ids.len() + orphan_method_count;
        let mut removed_items = Vec::new();
        if prune_counts.count_resolved() != expected_resolved_removals {
            for item in pruned_item_ids.iter() {
                if self.find_node_unique(*item).is_ok() {
                    tracing::error!("Node not removed: {}", item);
                }
            }
            for item in pruned_item_ids.iter() {
                if self.find_node_unique(*item).is_err() {
                    removed_items.push(item);
                    tracing::trace!(target: "debug_dup", "\nNode removed: {}", item);
                }
            }
            for item in pruned_item_ids
                .iter()
                .filter(|i| !removed_items.contains(i))
            {
                tracing::error!(
                    "\nNode contained by a removed node not found or removed: {}",
                    item
                );
            }
            tracing::trace!(target: "debug_dup", "Number of removed items: {}", removed_items.len());
        }
        let all_graph_ids = self
            .graph
            .functions
            .iter()
            .map(|n| n.any_id())
            .chain(self.graph.defined_types.iter().map(|tydef| tydef.any_id()))
            .chain(self.graph.impls.iter().map(|n| n.any_id()))
            .chain(self.graph.traits.iter().map(|n| n.any_id()))
            .chain(self.graph.modules.iter().map(|n| n.any_id()))
            .chain(self.graph.consts.iter().map(|n| n.any_id()))
            .chain(self.graph.statics.iter().map(|n| n.any_id()))
            .chain(self.graph.macros.iter().map(|n| n.any_id()))
            .chain(self.graph.use_statements.iter().map(|n| n.any_id()))
            .chain(self.graph.unresolved_nodes.iter().map(|n| n.any_id()));
        let mut any_found = false;
        for id in all_graph_ids {
            if pruned_item_ids.contains(&id) {
                tracing::debug!("Found overlap: {id}");
                any_found = true;
            }
        }
        if !any_found {
            tracing::debug!("No intersection between pruned_item_ids and all_graph_ids");
        }
        let _unresolved_pruned_result_count = pruned_items.unresolved_nodes.len();
        if prune_counts.count_resolved() != expected_resolved_removals {
            tracing::error!("{prune_counts:#?}");
            tracing::error!(
                diff_resolved = %prune_counts.diff_initial_resolved(),
                diff_all = %prune_counts.diff_initial_all(),
                unresolved_removed_count = %prune_counts.unresolved_nodes,
                unresolved_prune_result_count = %prune_counts.unresolved_nodes,
                pruned_count = %pruned_item_ids.len(),
                orphan_method_count = %orphan_method_count,
                expected_resolved_removals = %expected_resolved_removals,
                removed_count = %removed_items.len()
            );
        } else {
            tracing::debug!(diff_resolved = %prune_counts.diff_initial_resolved(),
                pruned_count = %pruned_item_ids.len(),
                orphan_method_count = %orphan_method_count,
                removed_count = %removed_items.len());
        }
        if prune_counts.count_resolved() != expected_resolved_removals {
            let _ = emit_json_diagnostic(
                "prune_resolved_count_mismatch",
                &json!({
                    "function": "ParsedCodeGraph::prune",
                    "file_path": self.file_path.display().to_string(),
                    "prune_counts": prune_counts,
                    "expected_resolved_removals": expected_resolved_removals,
                    "removed_count": removed_items.len(),
                    "pruned_item_count": pruned_item_ids.len(),
                    "orphan_method_count": orphan_method_count,
                }),
            );
        }
        assert_eq!(
            prune_counts.count_resolved(),
            expected_resolved_removals,
            "Count of resolved pruned items (incl. nested methods of removed impls/traits) should equal \
             pruned_item_ids.len() + orphan_method_count; see diagnose_prune_counts_serde_github_clone."
        );

        // -- handle pruning relations
        let relations_count_pre = self.relations().len();

        // Build a set of all graph relations for O(1) membership checks.
        // `pruned_relations` may contain tree-construction relations (e.g. `ResolvesToDefinition`,
        // `CustomPath`) that were added to `ModuleTree::tree_relations` during tree building but
        // were never inserted into `ParsedCodeGraph::graph.relations`.  We must only attempt to
        // remove relations that actually live in the graph; tree-only relations have nothing to
        // remove and must not be counted in the assertion.
        let graph_rel_set: HashSet<_> = self.relations().iter().copied().collect();

        // Verify the assumption underlying graph_pruned_count: if the graph contains duplicate
        // SyntacticRelations the HashSet will be smaller than the Vec, which would cause
        // graph_pruned_count to undercount and the final assert_eq to pass spuriously.
        #[cfg(feature = "validate")]
        {
            if graph_rel_set.len() != relations_count_pre {
                let _ = emit_json_diagnostic(
                    "prune_duplicate_graph_relations_detected",
                    &json!({
                        "function": "ParsedCodeGraph::prune",
                        "file_path": self.file_path.display().to_string(),
                        "graph_rel_set_len": graph_rel_set.len(),
                        "relations_count_pre": relations_count_pre,
                    }),
                );
            }
            assert_eq!(
                graph_rel_set.len(),
                relations_count_pre,
                "Duplicate SyntacticRelations detected in graph.relations before pruning: \
                 HashSet size ({}) != Vec size ({}). graph_pruned_count would undercount.",
                graph_rel_set.len(),
                relations_count_pre,
            );
        }
        let graph_pruned_count = pruned_items
            .pruned_relations
            .iter()
            .filter(|tr| graph_rel_set.contains(tr.rel()))
            .count();

        let pruned_rel_set: HashSet<_> = pruned_items
            .pruned_relations
            .iter()
            .map(|tr| *tr.rel())
            .collect();
        self.relations_mut().retain(|r| !pruned_rel_set.contains(r));

        if relations_count_pre - self.relations().len() != graph_pruned_count {
            let _ = emit_json_diagnostic(
                "prune_relation_count_mismatch",
                &json!({
                    "function": "ParsedCodeGraph::prune",
                    "file_path": self.file_path.display().to_string(),
                    "relations_count_pre": relations_count_pre,
                    "relations_count_post": self.relations().len(),
                    "expected_pruned_graph_relations": graph_pruned_count,
                    "pruned_tree_relations": pruned_items.pruned_relations.len(),
                }),
            );
        }
        assert_eq!(
            relations_count_pre - self.relations().len(),
            graph_pruned_count,
            "Count of expected pruned graph relations vs. actually pruned relations does not match."
        );
    }

    /// Builds the complete module-tree for this crate and prunes all items that
    /// belong to file-based modules that could not be linked to the tree.
    ///
    /// This is the primary public-facing API for turning the flat set of parsed
    /// files into a coherent crate-level structure:
    ///
    /// 1. Constructs a `ModuleTree` from the root module.
    /// 2. Registers every `ModuleNode` (definitions and declarations).
    /// 3. Copies all syntactic relations into the tree.
    /// 4. Establishes inter-module links (`ResolvesToDefinition`,
    ///    `CustomPath`, …).
    /// 5. Prunes file-based modules that remain unlinked after the above steps.
    /// 6. Removes every node, module and relation listed in the `PruningResult`
    ///    from the current `ParsedCodeGraph`, keeping the graph and the tree
    ///    consistent.
    ///
    /// After a successful call the `ParsedCodeGraph` contains only items that are
    /// reachable through the resulting `ModuleTree`.
    ///
    /// # Errors
    /// Returns any error encountered during tree construction, path resolution,
    /// or pruning (in creating the items to prune within build_module_tree).
    /// - JL Reviewed, Jul 28, 2025
    #[instrument(target = TRACE_TARGET_PRUNE, skip(self), fields(pruned_relations, pruned_modules, pruned_items))]
    pub fn build_tree_and_prune(&mut self) -> Result<ModuleTree, ploke_error::Error> {
        let (tree, pruned_items) = {
            let _span = info_span!("build_module_tree").entered();
            self.build_module_tree()?
        };
        {
            let _span = info_span!(
                "prune_graph_from_tree",
                pruned_modules = pruned_items.pruned_module_ids.len(),
                pruned_items = pruned_items.pruned_item_ids.len(),
                pruned_relations = pruned_items.pruned_relations.len()
            )
            .entered();
            self.prune(pruned_items);
        }
        Ok(tree)
    }

    #[instrument(target = TRACE_TARGET_PRUNE, skip(self), fields(pruned_relations, pruned_modules, pruned_items, root_file = ?root_file))]
    pub fn build_tree_and_prune_for_root_path(
        &mut self,
        root_file: &Path,
    ) -> Result<ModuleTree, ploke_error::Error> {
        let (tree, pruned_items) = {
            let _span = info_span!("build_module_tree_for_root").entered();
            self.build_module_tree_for_root_path(root_file)?
        };
        {
            let _span = info_span!(
                "prune_graph_from_tree",
                pruned_modules = pruned_items.pruned_module_ids.len(),
                pruned_items = pruned_items.pruned_item_ids.len(),
                pruned_relations = pruned_items.pruned_relations.len()
            )
            .entered();
            self.prune(pruned_items);
        }
        Ok(tree)
    }

    #[allow(clippy::boxed_local, clippy::box_collection)]
    fn handle_unlinked_modules(&self, unlinked_infos: Vec<UnlinkedModuleInfo>) {
        if !unlinked_infos.is_empty() {
            debug!(
                "Warning: Found {} unlinked module file(s) (no corresponding 'mod' declaration):",
                unlinked_infos.len()
            );
            for info in unlinked_infos.iter() {
                // Iterate over the Boxed Vec
                debug!("  - Path: {}, ID: {}", info.definition_path, info.module_id);
                // Optionally include the absolute file path
                if let Some(module_node) = self.get_module(info.module_id) {
                    if let Some(file_path) = module_node.file_path() {
                        debug!("    File: {}", file_path.display());
                    }
                }
            }
        }
    }

    pub fn crate_context(&self) -> Option<&CrateContext> {
        self.crate_context.as_ref()
    }

    pub fn node_count(&self) -> usize {
        self.graph.functions.len()
            + self.graph.defined_types.len()
            + self.graph.type_graph.len()
            + self.graph.impls.len()
            + self.graph.traits.len()
            + self.graph.modules.len()
            + self.graph.consts.len()
            + self.graph.statics.len()
            + self.graph.macros.len()
            + self.graph.use_statements.len()
            + self.graph.unresolved_nodes.len()
    }

    pub fn root_file(&self) -> Result<&Path, SynParserError> {
        let context = self
            .crate_context
            .as_ref() // Borrow the context
            .ok_or(ParsedGraphError::MissingCrateContext)?;
        let root_path = context
            .root_file()
            .ok_or_else(|| ParsedGraphError::RootFileNotFound(context.root_path.clone()))?;
        Ok(root_path)
    }

    pub fn get_root_module_checked(&self) -> Result<&ModuleNode, SynParserError> {
        // Ensure crate_context exists
        // eprintln!("crate_context: {:#?}", self.crate_context);
        // NOTE: Crate context not available for individual nodes.
        let context = self
            .crate_context
            .as_ref() // Borrow the context
            .ok_or(ParsedGraphError::MissingCrateContext)?;

        // Get the root path from the context
        let root_path = context
            .root_file()
            .ok_or_else(|| ParsedGraphError::RootFileNotFound(context.root_path.clone()))?;

        // Find the module by its file path.
        // find_module_by_file_path_checked already returns Result<&ModuleNode, SynParserError>
        self.find_module_by_file_path_checked(root_path)
            .map_err(|err| match err {
                SynParserError::InternalState(_) => SynParserError::ParsedGraphError(
                    ParsedGraphError::RootFileNotFound(root_path.to_path_buf()),
                ),
                _ => err,
            })
    }

    // TODO: This is kind of a hack job, be more thorough.
    pub fn retain_all(&mut self, set: HashSet<AnyNodeId>) {
        self.graph
            .use_statements
            .retain(|n| set.contains(&n.any_id()));
        self.graph.impls.retain(|n| set.contains(&n.any_id()));
        self.graph.traits.retain(|n| set.contains(&n.any_id()));
        self.graph
            .defined_types
            .retain(|n| set.contains(&n.any_id()));
        self.graph.functions.retain(|n| set.contains(&n.any_id()));
        self.graph.consts.retain(|n| set.contains(&n.any_id()));
        self.graph.modules.retain(|n| set.contains(&n.any_id()));
        self.graph.statics.retain(|n| set.contains(&n.any_id()));
    }
}

impl GraphAccess for ParsedCodeGraph {
    fn functions(&self) -> &[FunctionNode] {
        &self.graph.functions
    }

    fn defined_types(&self) -> &[TypeDefNode] {
        &self.graph.defined_types
    }

    fn type_graph(&self) -> &[TypeNode] {
        &self.graph.type_graph
    }

    fn impls(&self) -> &[ImplNode] {
        &self.graph.impls
    }

    fn traits(&self) -> &[TraitNode] {
        &self.graph.traits
    }

    fn relations(&self) -> &[SyntacticRelation] {
        // Updated type
        &self.graph.relations
    }

    fn modules(&self) -> &[ModuleNode] {
        &self.graph.modules
    }

    // Removed values()
    fn consts(&self) -> &[ConstNode] {
        // Added
        &self.graph.consts
    }

    fn statics(&self) -> &[StaticNode] {
        // Added
        &self.graph.statics
    }

    fn macros(&self) -> &[MacroNode] {
        &self.graph.macros
    }

    fn use_statements(&self) -> &[ImportNode] {
        &self.graph.use_statements
    }

    fn functions_mut(&mut self) -> &mut Vec<FunctionNode> {
        &mut self.graph.functions
    }

    fn defined_types_mut(&mut self) -> &mut Vec<TypeDefNode> {
        &mut self.graph.defined_types
    }

    fn type_graph_mut(&mut self) -> &mut Vec<TypeNode> {
        &mut self.graph.type_graph
    }

    fn impls_mut(&mut self) -> &mut Vec<ImplNode> {
        &mut self.graph.impls
    }

    fn traits_mut(&mut self) -> &mut Vec<TraitNode> {
        &mut self.graph.traits
    }

    fn relations_mut(&mut self) -> &mut Vec<SyntacticRelation> {
        // Updated type
        &mut self.graph.relations
    }

    fn modules_mut(&mut self) -> &mut Vec<ModuleNode> {
        &mut self.graph.modules
    }

    // Removed values_mut()
    fn consts_mut(&mut self) -> &mut Vec<ConstNode> {
        // Added
        &mut self.graph.consts
    }

    fn statics_mut(&mut self) -> &mut Vec<StaticNode> {
        // Added
        &mut self.graph.statics
    }

    fn macros_mut(&mut self) -> &mut Vec<MacroNode> {
        &mut self.graph.macros
    }

    fn use_statements_mut(&mut self) -> &mut Vec<ImportNode> {
        &mut self.graph.use_statements
    }

    fn unresolved_nodes(&self) -> &[UnresolvedNode] {
        &self.graph.unresolved_nodes
    }

    fn unresolved_nodes_mut(&mut self) -> &mut Vec<UnresolvedNode> {
        &mut self.graph.unresolved_nodes
    }

    // Removed prune_items method to keep ParsedCodeGraph immutable for now.
}

/// Logs the start of processing a module during module tree building.
fn log_build_tree_processing_module(module: &ModuleNode) {
    debug!(target: LOG_TARGET_MOD_TREE_BUILD, "{} {} ({}) | Visibility: {}",
        "Processing module for tree:".log_header(),
        module.name.log_name(),
        module.id.to_string().magenta(),
        format!("{:?}", module.visibility).cyan()
    );
}

#[cfg(test)]
mod tests {
    use anyhow::{Ok, Result};
    use tempfile::tempdir;

    use crate::utils::test_setup::run_phases_and_collect;
    use crate::{discovery::run_discovery_phase, parser::analyze_files_parallel};

    use super::*;

    #[test]
    fn test_build_mod_tree() -> Result<()> {
        let _ = env_logger::builder()
            .format_file(true)
            .format_line_number(true)
            .is_test(true)
            .format_timestamp(None) // Disable timestamps
            .try_init();
        let parsed_graphs = run_phases_and_collect("file_dir_detection");

        let merged = ParsedCodeGraph::merge_new(parsed_graphs)?;
        merged.build_module_tree()?;
        Ok(())
    }

    #[test]
    fn test_build_mod_tree_inners() -> Result<()> {
        let _ = env_logger::builder()
            .is_test(true)
            .format_timestamp(None) // Disable timestamps
            .try_init();
        let parsed_graphs = run_phases_and_collect("file_dir_detection");

        let merged = ParsedCodeGraph::merge_new(parsed_graphs)?;
        #[cfg(feature = "validate")]
        assert!(merged.validate_unique_rels());
        let root_module = merged.get_root_module_checked()?;
        let mut tree = ModuleTree::new_from_root(root_module)?;
        // 1: Register all modules with their containment info
        for module in merged.modules() {
            log_build_tree_processing_module(module);
            tree.add_module(module.clone())?;
        }
        assert_eq!(merged.modules().len(), tree.modules().len());
        for module in merged.modules() {
            // Sanity check: all modules make it into the tree's map
            assert!(tree.modules().get(&module.id).is_some());

            // Check all imports make it in as well:
            for import in &module.imports {
                let import_is_in_tree = tree
                    .pending_imports()
                    .iter()
                    .map(|pi| pi.import_node().import_id())
                    .find(|pending_import_id| *pending_import_id == import.id);

                let export_is_in_tree = tree
                    .pending_exports()
                    .iter()
                    .map(|pi| pi.export_node().import_id())
                    .find(|pending_export_id| *pending_export_id == import.id);
                // Note the use of the exclusive or `^` symbol
                assert!(
                    import_is_in_tree.is_some() ^ export_is_in_tree.is_some(),
                    "Expect imports to be sorted into either imports or exports in the tree, not both, not neither."
                );
            }
        }

        // 2: Copies all relations, stores them as TreeRelation for type safety
        tree.extend_relations(
            merged
                .relations()
                .iter()
                .copied()
                .map_into::<TreeRelation>(),
        );

        // 3: Build syntactic links
        if let Err(module_tree_error) = tree.link_mods_syntactic(merged.modules()) {
            match module_tree_error {
                // Warn on this specific error, but it is safe to continue.
                ModuleTreeError::FoundUnlinkedModules(unlinked_infos) => {
                    merged.handle_unlinked_modules(unlinked_infos);
                }
                // All other erros fatal, meaning abort resolution but do not panic.
                _ => return Err(SynParserError::from(module_tree_error).into()),
            }
        }

        // 4: Process `#[path]` attributes, form `CustomPath` links
        tree.resolve_pending_path_attrs()?;
        tree.process_path_attributes()?;

        // 5: Update tree.path_index using `CustomPath` relations to determine the canonical path
        //    of file-based modules with module declarations that have the `#[path]` attribute.
        tree.update_path_index_for_custom_paths()?;

        // 6. Prune unlinked file modules from the ModuleTree state
        let pruning_result = tree.prune_unlinked_file_modules()?; // Call prune, graph is not modified
        if !pruning_result.pruned_module_ids.is_empty() {
            debug!(target: LOG_TARGET_MOD_TREE_BUILD, "Pruned {} unlinked modules, {} associated items, and _fill me in_ relations from ModuleTree.",
                pruning_result.pruned_module_ids.len(),
                pruning_result.pruned_item_ids.len(),
                // pruning_result.pruned_relations.len()
            );
        }
        // Modules nested in a pruned file are listed with the other pruned items.
        let nested_in_pruned = pruning_result
            .pruned_item_ids
            .iter()
            .filter_map(|id| ModuleNodeId::try_from(*id).ok());
        let all_mod_ids_with_pruned: Vec<ModuleNodeId> = tree
            .modules()
            .keys()
            .chain(pruning_result.pruned_module_ids.iter())
            .copied()
            .chain(nested_in_pruned)
            .collect();
        assert_eq!(
            merged.modules().len(),
            all_mod_ids_with_pruned.len(),
            "Expect all modules to be accounted for post-pruning"
        );
        Ok(())
    }

    #[test]
    fn partition_by_selected_roots_keeps_root_and_non_root_graphs_separate() {
        let tmp = tempdir().unwrap();
        let crate_root = tmp.path().join("split_roots_pkg");
        std::fs::create_dir_all(crate_root.join("src")).unwrap();
        std::fs::write(
            crate_root.join("Cargo.toml"),
            r#"[package]
name = "split_roots_pkg"
version = "0.1.0"
edition = "2021"
"#,
        )
        .unwrap();
        std::fs::write(crate_root.join("src/lib.rs"), "pub mod shared;\n").unwrap();
        std::fs::write(
            crate_root.join("src/main.rs"),
            "mod shared;\nfn main() {}\n",
        )
        .unwrap();
        std::fs::write(crate_root.join("src/shared.rs"), "pub fn ping() {}\n").unwrap();

        let discovery = run_discovery_phase(None, std::slice::from_ref(&crate_root)).unwrap();
        let parsed = analyze_files_parallel(&discovery, 0)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();

        let partition = ParsedCodeGraph::partition_by_selected_roots(parsed).unwrap();

        assert_eq!(partition.root_graphs.len(), 2);
        assert_eq!(partition.selected_root_paths.len(), 2);
        assert!(
            partition
                .selected_root_paths
                .iter()
                .any(|p| p.ends_with("src/main.rs"))
        );
        assert!(
            partition
                .selected_root_paths
                .iter()
                .any(|p| p.ends_with("src/lib.rs"))
        );
        assert!(partition.merged_non_root_graph.is_some());
    }

    #[test]
    fn peeled_root_builds_tree_without_duplicate_crate_roots() {
        let tmp = tempdir().unwrap();
        let crate_root = tmp.path().join("peeled_root_pkg");
        std::fs::create_dir_all(crate_root.join("src")).unwrap();
        std::fs::write(
            crate_root.join("Cargo.toml"),
            r#"[package]
name = "peeled_root_pkg"
version = "0.1.0"
edition = "2021"
"#,
        )
        .unwrap();
        std::fs::write(crate_root.join("src/lib.rs"), "pub mod shared;\n").unwrap();
        std::fs::write(
            crate_root.join("src/main.rs"),
            "mod shared;\nfn main() {}\n",
        )
        .unwrap();
        std::fs::write(crate_root.join("src/shared.rs"), "pub fn ping() {}\n").unwrap();

        let discovery = run_discovery_phase(None, std::slice::from_ref(&crate_root)).unwrap();
        let parsed = analyze_files_parallel(&discovery, 0)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let partition = ParsedCodeGraph::partition_by_selected_roots(parsed).unwrap();
        let selected_root = crate_root.join("src/main.rs");

        let mut merged = partition.merge_for_root(&selected_root).unwrap();
        merged
            .build_tree_and_prune_for_root_path(&selected_root)
            .unwrap();

        let crate_root_modules = merged
            .modules()
            .iter()
            .filter(|module| module.path() == &vec!["crate".to_string()])
            .collect_vec();
        assert_eq!(crate_root_modules.len(), 1);
        assert_eq!(
            crate_root_modules[0]
                .file_path()
                .expect("crate root should be file-based"),
            &selected_root
        );
    }
}

#[derive(Debug, Default, serde::Serialize)]
struct PruneCounts {
    pruned_items_initial: usize,
    removed_secondary_ids: usize,
    functions: usize,
    defined_types: usize,
    type_graph: usize,
    impls: usize,
    traits: usize,
    #[allow(dead_code)]
    relations: usize,
    file_modules: usize,
    non_file_modules: usize,
    consts: usize,
    statics: usize,
    macros: usize,
    use_statements: usize,
    unresolved_nodes: usize,
    methods: usize,
}

impl PruneCounts {
    fn count_resolved(&self) -> usize {
        self.functions
            + self.defined_types
            + self.consts
            + self.statics
            + self.macros
            + self.use_statements
            + self.impls
            + self.traits
            + self.methods
            + self.non_file_modules
        // self.removed_secondary_ids
        // + self.file_modules
    }

    fn count_unresolved(&self) -> usize {
        self.unresolved_nodes
    }

    fn count_all_removed(&self) -> usize {
        self.count_resolved() + self.count_unresolved()
    }

    fn diff_initial_resolved(&self) -> isize {
        self.pruned_items_initial as isize - self.count_resolved() as isize
    }

    fn diff_initial_all(&self) -> isize {
        self.pruned_items_initial as isize - self.count_all_removed() as isize
    }
}
