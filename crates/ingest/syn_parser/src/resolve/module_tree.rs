use cargo_toml::Edition;

use crate::parser::bodies::{BlockKey, CodeBlock};
use crate::parser::code::Front;
use crate::parser::graph::PrimaryNodes;
use crate::parser::nodes::{Attribute, ModuleNodeId, PrimaryNodeId, PrimaryNodeIdTrait};

use crate::parser::types::VisibilityKind;
use crate::parser::visitor::ActiveCfg;

use super::type_resolution_v2::TypeRelationResolver;
use super::unresolved::{Cause, GraphIndex, Importable, Namespace, Perhaps, UnresolvedImport};
use super::*;

#[cfg(feature = "validate")]
use crate::parser::nodes::ImplNodeId;

impl LogDataStructure for ModuleTree {}
impl RelationIndexer for ModuleTree {
    fn relations_by_source(&self) -> &FxHashMap<AnyNodeId, Vec<usize>> {
        &self.relations_by_source
    }

    fn relations_by_source_mut(&mut self) -> &mut FxHashMap<AnyNodeId, Vec<usize>> {
        &mut self.relations_by_source
    }

    fn relations_by_target(&self) -> &FxHashMap<AnyNodeId, Vec<usize>> {
        &self.relations_by_target
    }

    fn relations_by_target_mut(&mut self) -> &mut FxHashMap<AnyNodeId, Vec<usize>> {
        &mut self.relations_by_target
    }

    fn tree_relations(&self) -> &Vec<TreeRelation> {
        &self.tree_relations
    }

    fn tree_relations_mut(&mut self) -> &mut Vec<TreeRelation> {
        &mut self.tree_relations
    }
}
impl LogTree for ModuleTree {
    fn modules(&self) -> &FxHashMap<ModuleNodeId, ModuleNode> {
        &self.modules
    }

    #[cfg(feature = "validate")]
    fn pending_imports(&self) -> &Vec<PendingImport> {
        &self.pending_imports
    }

    #[cfg(feature = "validate")]
    fn pending_exports(&self) -> Option<&Vec<PendingExport>> {
        self.pending_exports.as_ref()
    }
}

#[derive(Debug, Clone)]
pub struct ModuleTree {
    // ModuleNodeId of the root file-level module, e.g. `main.rs`, `lib.rs`, used to initialize the
    // ModuleTree.
    pub(super) root: ModuleNodeId,
    /// Index of all modules in the merged `CodeGraph`, in a HashMap for efficient lookup
    modules: FxHashMap<ModuleNodeId, ModuleNode>,
    /// Temporary storage for unresolved imports (e.g. `use` statements)
    pending_imports: Vec<PendingImport>,
    /// Temporary storage for unresolved exports (e.g. `pub use` statements).
    /// Wrapped in Option to allow taking ownership without cloning in `process_export_rels`.
    pending_exports: Option<Vec<PendingExport>>,
    /// Reverse path indexing to find NodeId on a given path
    /// HashMap appropriate for many -> few possible mapping
    /// Contains all `NodeId` items except module declarations due to
    /// path collision with defining module.
    pub(super) path_index: FxHashMap<NodePath, AnyNodeId>,
    /// Separate HashMap for module declarations.
    /// Reverse lookup, but can't be in the same HashMap as the modules that define them, since
    /// they both have the same `path`. This should be the only case in which two items have the
    /// same path.
    pub(super) decl_index: FxHashMap<NodePath, ModuleNodeId>,
    tree_relations: Vec<TreeRelation>,
    /// re-export index for faster lookup during visibility resolution.
    reexport_index: FxHashMap<NodePath, ReexportNodeId>,
    /// Index mapping a source `NodeId` to a list of indices
    /// into the `tree_relations` vector where that ID appears as the source.
    /// Used for efficient lookup of outgoing relations.
    relations_by_source: FxHashMap<AnyNodeId, Vec<usize>>,
    /// Index mapping a target `NodeId` to a list of indices
    /// into the `tree_relations` vector where that ID appears as the target.
    /// Used for efficient lookup of incoming relations.
    relations_by_target: FxHashMap<AnyNodeId, Vec<usize>>,
    /// The module that each glob import reads.
    glob_modules: FxHashMap<ImportNodeId, ModuleNodeId>,
    /// What each import can bring in beside its links.
    perhaps_imported: FxHashMap<(ImportNodeId, Namespace), Perhaps>,
    /// Whether each import has all its links.
    are_imports_settled: bool,
    /// The imports that `link_imports` could not link.
    unresolved_imports: Vec<UnresolvedImport>,
    /// Edition 2015: `use` paths, and paths with `::` in front, start at the root of the crate.
    paths_from_root: bool,
    /// Editions 2015 and 2018: a trait stands for its trait object, without `dyn`.
    has_bare_traits: bool,
    edition: Edition,
    /// The blocks in the code of this target that have items.
    code_blocks: FxHashMap<BlockKey, CodeBlock>,
    /// The block of each of these items.
    homes_in_code: FxHashMap<PrimaryNodeId, BlockKey>,
}

impl ModuleTree {
    /// Adds a `ModuleNode` to the `ModuleTree`, updating internal state and indices.
    ///
    /// This function performs several key actions during the initial phase of building the module tree:
    ///
    /// 1. **Stores the Module:** Inserts the provided `ModuleNode` into the `modules` HashMap,
    ///    keyed by its `ModuleNodeId`.
    /// 2. **Indexes Paths:**
    ///    * Adds the module's definition path (`NodePath`) to the appropriate index
    ///      (`path_index` for definitions, `decl_index` for declarations).
    ///    * Checks for duplicate paths and returns `ModuleTreeError::DuplicatePath` if a
    ///      conflict is found.
    ///    * Note: The path->Id indexes for definitions and declarations must be kept separate
    ///      because a module's declaration, e.g. `mod module_a;` and the file-based module this
    ///      declaration points to, e.g. `project/src/module_a.rs` or directory, e.g.
    ///      `project/src/module_a/mod.rs`, have the same canonical path `crate::module_a`.
    /// 3. **Separates Imports/Exports:**
    ///    * Filters the module's `imports` (`use` statements).
    ///    * Adds private imports (`use some::item;` or `extern crate ...;`) identified by
    ///      `is_inherited_use()` to `pending_imports`.
    ///    * Adds all re-exports (`pub use`, `pub(crate) use`, `pub(in path) use`) identified by
    ///      `is_any_reexport()` to `pending_exports`.
    /// 4. **Checks for Duplicate IDs:** Returns `ModuleTreeError::DuplicateModuleId` if a module
    ///    with the same ID already exists in the `modules` map.
    ///
    /// # Arguments
    /// * `module`: The `ModuleNode` to add to the tree. The function takes ownership.
    ///
    /// # Returns
    /// * `Ok(())` on successful addition and indexing.
    /// * `Err(ModuleTreeError)` if:
    ///     * The module's path conflicts with an existing entry (`DuplicatePath`).
    ///     * A module with the same ID already exists (`DuplicateModuleId`).
    ///     * The module's path is invalid (`NodePathValidation`).
    ///     * An internal state error occurs (e.g., `InvalidStatePendingExportsMissing`).
    pub fn add_module(&mut self, module: ModuleNode) -> Result<(), ModuleTreeError> {
        let imports = module.imports.clone();
        // Add all private imports
        self.pending_imports.extend(
            // NOTE: We already have `Relation::ModuleImports` created at parsing time.
            imports
                .iter()
                .filter(|imp| imp.is_inherited_use())
                .map(|imp| PendingImport::from_import(imp.clone(), module.id)),
        );

        // Add all re-exports to the Vec inside the Option
        if let Some(exports) = self.pending_exports.as_mut() {
            exports.extend(
                imports
                    .iter()
                    .filter(|imp| imp.is_any_reexport()) // Updated method name
                    .map(|imp| PendingExport::from_export(imp.clone(), module.id)),
            );
        } else {
            // This state is invalid. pending_exports should only be None after process_export_rels
            // has been called and taken ownership. If we are adding a module, it means
            // process_export_rels hasn't run yet (or ran unexpectedly early).
            return Err(ModuleTreeError::InvalidStatePendingExportsMissing {
                module_id: module.id,
            });
        }

        // Use map_err for explicit conversion from SynParserError to ModuleTreeError
        let node_path = NodePath::try_from(module.path().clone())
            .map_err(|e| ModuleTreeError::NodePathValidation(Box::new(e)))?;
        let conflicting_id = module.id; // ID of the module we are trying to add

        // Separate declaration and definition path->Id indexes.
        // Indexes for declaration vs definition (inline or filebased) must be kept separate to
        // avoid collision, as module definitions and declarations have the same canonical path.
        if module.is_decl() {
            match self.decl_index.entry(node_path.clone()) {
                // Clone node_path for the error case
                std::collections::hash_map::Entry::Occupied(entry) => {
                    // Path already exists
                    let existing_id = *entry.get();
                    log::error!(target: "debug_dup", "Duplicate path detected for module:\n{:#?}", module);
                    return Err(ModuleTreeError::DuplicatePath {
                        path: node_path,                         // Use the cloned path
                        existing_id: existing_id.as_any(),       // This is ModuleNodeId, convert
                        conflicting_id: conflicting_id.as_any(), // This is ModuleNodeId, convert
                    });
                }
                std::collections::hash_map::Entry::Vacant(entry) => {
                    // Path is free, insert it
                    entry.insert(conflicting_id);
                }
            }
        } else {
            match self.path_index.entry(node_path.clone()) {
                std::collections::hash_map::Entry::Occupied(entry) => {
                    return Err(ModuleTreeError::DuplicatePath {
                        path: node_path,
                        existing_id: *entry.get(),
                        conflicting_id: conflicting_id.as_any(),
                    });
                }
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(conflicting_id.as_any());
                }
            }
        }

        // Assign new Id wrapper for modules for better type-safety
        self.log_module_insert(&module);

        // Finally, if no error have been encountered, we insert all modules of any kind to a
        // shared index of ModuleId->ModuleNode for lookup later.
        let dup_node = self.modules.insert(module.id, module);
        if let Some(dup) = dup_node {
            self.log_duplicate(&dup);
            return Err(ModuleTreeError::DuplicateModuleId(Box::new(dup)));
        }

        Ok(())
    }

    pub fn add_relations_batch(
        &mut self,
        relations: &[SyntacticRelation],
    ) -> Result<(), ModuleTreeError> {
        for rel in relations.iter() {
            self.add_rel(TreeRelation::from(*rel)); // Explicitly convert using From
        }
        Ok(())
    }

    pub(super) fn paths_from_root(&self) -> bool {
        self.paths_from_root
    }

    pub(super) fn edition(&self) -> Edition {
        self.edition
    }

    pub(super) fn has_bare_traits(&self) -> bool {
        self.has_bare_traits
    }

    pub fn unresolved_imports(&self) -> &[UnresolvedImport] {
        &self.unresolved_imports
    }

    pub fn root(&self) -> ModuleNodeId {
        self.root
    }

    pub fn modules(&self) -> &FxHashMap<ModuleNodeId, ModuleNode> {
        &self.modules
    }

    /// Returns a reference to the internal path index mapping canonical paths to NodeIds.
    pub fn path_index(&self) -> &FxHashMap<NodePath, AnyNodeId> {
        // Changed: Return map with AnyNodeId value
        &self.path_index
    }

    /// Returns a slice of the relations relevant to the module tree structure.
    pub fn tree_relations(&self) -> &[TreeRelation] {
        &self.tree_relations
    }

    /// Returns a slice of the pending private imports collected during tree construction.
    pub fn pending_imports(&self) -> &[PendingImport] {
        &self.pending_imports
    }

    /// Returns a slice of the pending public re-exports collected during tree construction.
    /// Returns an empty slice if the internal Option is None.
    pub fn pending_exports(&self) -> &[PendingExport] {
        self.pending_exports
            .as_deref() // Converts Option<Vec<T>> to Option<&[T]>
            .unwrap_or(&[]) // Returns &[] if None
    }

    pub fn new_from_root(root: &ModuleNode, edition: Edition) -> Result<Self, ModuleTreeError> {
        let root_id = root.id;
        if !root.is_file_based() {
            return Err(ModuleTreeError::RootModuleNotFileBased(root_id));
        }
        Ok(Self {
            root: root_id,
            modules: FxHashMap::default(),
            pending_imports: vec![],
            pending_exports: Some(vec![]), // Initialize with Some(empty_vec)
            path_index: FxHashMap::default(),
            decl_index: FxHashMap::default(),
            tree_relations: vec![],
            reexport_index: FxHashMap::default(),
            relations_by_source: FxHashMap::default(),
            relations_by_target: FxHashMap::default(),
            glob_modules: FxHashMap::default(),
            perhaps_imported: FxHashMap::default(),
            are_imports_settled: false,
            unresolved_imports: Vec::new(),
            paths_from_root: edition == Edition::E2015,
            has_bare_traits: matches!(edition, Edition::E2015 | Edition::E2018),
            edition,
            code_blocks: FxHashMap::default(),
            homes_in_code: FxHashMap::default(),
        })
        // Should never happen, but might want to handle this sometime
        // // Initialize path attributes from root if present
        // if let Some(path_val) = extract_attribute_value(&root.attributes, "path") {
        //     if let Some(root_file) = root.file_path() {
        //         tree.path_attributes.insert(
        //             root_id,
        //             root_file.parent().unwrap().join(path_val).normalize(),
        //         );
        //     }
        // }
    }

    /// Adds a relation *between two modules* to the tree, first checking if both the source
    /// and target module nodes exist in the `modules` map.
    ///
    /// This is intended for relations like `ResolvesToDefinition` or `CustomPath` where both
    /// ends are expected to be modules already registered in the tree.
    ///
    /// Returns `ModuleTreeError::ModuleNotFound` if either module is not found.
    /// Returns `ModuleTreeError::InternalState` if the source or target of the relation
    /// cannot be converted to a `ModuleNodeId`.
    pub fn add_new_mod_rel_checked(&mut self, tr: TreeRelation) -> Result<(), ModuleTreeError> {
        let relation = tr.rel();
        let source_any_id = relation.source(); // Returns AnyNodeId
        let target_any_id = relation.target(); // Returns AnyNodeId

        // Attempt to convert source and target to ModuleNodeId
        let source_mod_id = ModuleNodeId::try_from(source_any_id).map_err(|_| {
            ModuleTreeError::InternalState(format!(
                "Source ID {} of relation {:?} is not a ModuleNodeId, cannot use add_new_mod_rel_checked",
                source_any_id, relation
            ))
        })?;
        let target_mod_id = ModuleNodeId::try_from(target_any_id).map_err(|_| {
            ModuleTreeError::InternalState(format!(
                "Target ID {} of relation {:?} is not a ModuleNodeId, cannot use add_new_mod_rel_checked",
                target_any_id, relation
            ))
        })?;

        // Check if both modules exist in the map
        if !self.modules.contains_key(&source_mod_id) {
            return Err(ModuleTreeError::ModuleNotFound(source_mod_id));
        }
        if !self.modules.contains_key(&target_mod_id) {
            return Err(ModuleTreeError::ModuleNotFound(target_mod_id));
        }

        // Checks passed, add the relation using the logic from add_rel
        let new_index = self.tree_relations.len();
        self.tree_relations.push(tr); // Push the original TreeRelation

        // Update indices using the AnyNodeIds obtained earlier
        self.relations_by_source
            .entry(source_any_id)
            .or_default()
            .push(new_index);
        self.relations_by_target
            .entry(target_any_id)
            .or_default()
            .push(new_index);

        Ok(())
    }
    /// Extends the module tree with multiple relations efficiently.
    ///
    /// This method takes an iterator yielding `Relation` items and adds them to the
    /// tree's internal storage. It updates the `tree_relations` vector and both
    /// index HashMaps (`relations_by_source` and `relations_by_target`).
    ///
    /// This is generally more efficient than calling `add_relation` repeatedly in a loop,
    /// especially for large numbers of relations, as it reserves capacity for the
    /// `tree_relations` vector upfront if the iterator provides a size hint.
    ///
    /// Note: This method performs *unchecked* insertion, meaning it does not verify
    /// if the source or target nodes of the relations exist within the `modules` map.
    /// Use `add_rel_checked` if such checks are required for individual relations.
    ///
    /// # Arguments
    /// * `relations_iter`: An iterator that yields `Relation` items to be added.
    pub(crate) fn extend_relations<I>(&mut self, relations_iter: I)
    where
        I: IntoIterator<Item = TreeRelation>,
    {
        let relations_iter = relations_iter.into_iter(); // Ensure we have an iterator

        // Get the starting index for the new relations
        let mut current_index = self.tree_relations.len();

        // Reserve capacity in the main vector if the iterator provides a hint
        let (lower_bound, upper_bound) = relations_iter.size_hint();
        let reserve_amount = upper_bound.unwrap_or(lower_bound);
        if reserve_amount > 0 {
            self.tree_relations.reserve(reserve_amount);
            // Note: Reserving capacity for HashMaps is more complex as it depends on
            // the number of *new* keys, not just the total number of relations.
            // We'll let the HashMaps resize as needed for simplicity here.
        }

        // Iterate through the provided relations
        for tr in relations_iter {
            // Convert to TreeRelation (cheap wrapper)
            let source_id = tr.rel().source(); // Get AnyNodeId
            let target_id = tr.rel().target(); // Get AnyNodeId

            // Update the source index HashMap using AnyNodeId key
            // entry().or_default() gets the Vec<usize> for the source_id,
            // creating it if it doesn't exist, then pushes the current_index.
            self.relations_by_source
                .entry(source_id) // Use AnyNodeId directly
                .or_default()
                .push(current_index);

            // Update the target index HashMap similarly using AnyNodeId key
            self.relations_by_target
                .entry(target_id) // Use AnyNodeId directly
                .or_default()
                .push(current_index);

            // Add the relation to the main vector
            self.tree_relations.push(tr);

            // Increment the index for the next relation
            current_index += 1;
        }
    }

    fn add_reexport_checked(
        &mut self,
        public_reexport_path: NodePath,
        target_node_id: ReexportNodeId,
    ) -> Result<(), ModuleTreeError> {
        match self.reexport_index.entry(public_reexport_path.clone()) {
            // Clone path for error case
            std::collections::hash_map::Entry::Occupied(entry) => {
                let existing_target_id = *entry.get();
                if existing_target_id != target_node_id {
                    // Found a *different* item already re-exported at this exact public path.
                    return Err(ModuleTreeError::ConflictingReExportPath {
                        path: public_reexport_path, // Use the cloned path
                        existing_id: existing_target_id,
                        conflicting_id: target_node_id, // The item we just resolved
                    });
                }
                // If it's the same target ID, do nothing (idempotent)
            }
            std::collections::hash_map::Entry::Vacant(entry) => {
                // Path is free, insert the mapping: public_path -> actual_target_id
                entry.insert(target_node_id);
            }
        };
        Ok(())
    }

    pub fn get_root_module(&self) -> Result<&ModuleNode, ModuleTreeError> {
        self.modules
            .get(&self.root)
            .ok_or(ModuleTreeError::RootModuleNotFound(self.root))
    }

    /// Finds the absolute file path of the file-based module containing the given primary node ID.
    ///
    /// This traverses upwards from the node's immediate parent module. If the parent
    /// is inline, it continues searching upwards using the `get_parent_module_id` helper
    /// until a file-based module is found.
    // TODO: Handle Assoc/Secondary items in another function.
    // Write another function or method to handle the case of Assoc or Secondary items.
    // This approach will not directly work for Associated or Secondary items, whether or not we
    // include the PrimaryNodeIdTrait here. We may wish to implement a new method that will find
    // the direct parent for any given node (e.g. Assoc nodes like MethodNode) or Secondary Nodes
    // like struct fields, to handle these cases.
    pub fn find_defining_file_path_ref_seq<T: PrimaryNodeIdTrait>(
        &self,
        typed_pid: T,
    ) -> Result<&Path, ModuleTreeError> {
        // 1. Find the immediate parent module ID using the relation index.
        //    We still need this initial lookup as the input is AnyNodeId.
        let initial_parent_mod_id = self
            .get_iter_relations_to(&typed_pid.as_any()) // Use iterator version
            .find_map(|tr| tr.rel().source_contains(typed_pid))
            .ok_or(ModuleTreeError::ContainingModuleNotFound(
                typed_pid.as_any(),
            ))?; // Error if no Contains relation found

        // removed from above iterator after changing `get_iter_relations_to` to panic on finding
        // no relations, as this represents an invalid state (other than for root, which needs to
        // be checked and specially handled)
        // .ok_or(ModuleTreeError::NoRelationsFoundForId(typed_pid.as_any()))? // Use specific error
        let mut current_mod_id = initial_parent_mod_id;
        let mut recursion_limit = 100; // Safety break

        // 2. Loop upwards using get_parent_module_id
        loop {
            recursion_limit -= 1;
            if recursion_limit <= 0 {
                return Err(ModuleTreeError::RecursionLimitExceeded {
                    start_node_id: typed_pid.as_any(), // Use the original input ID
                    limit: 100,
                });
            }

            // Get the current module node using the typed ID
            let module_node = self.get_module_checked(&current_mod_id)?; // Use checked version with ?

            // 3. Check if the current module is file-based
            if let Some(file_path) = module_node.file_path() {
                // Found the defining file
                return Ok(file_path);
            }

            // 4. Check if we've reached the root (and it wasn't file-based, handled above)
            if current_mod_id == self.root {
                // If root is reached and wasn't file-based, it's an error state.
                return Err(ModuleTreeError::RootModuleNotFileBased(self.root));
            }

            // 5. If inline or declaration, find its parent module ID using the helper
            current_mod_id = self.get_parent_module_id(current_mod_id).ok_or_else(|| {
                // If get_parent_module_id returns None (and not at root), the tree is inconsistent
                self.log_find_decl_dir_missing_parent(current_mod_id); // Log helper
                ModuleTreeError::InternalState(format!(
                    "Module tree inconsistent: Parent not found for non-root module {}",
                    current_mod_id
                ))
            })?;
        }
    }

    pub fn get_module_checked(
        &self,
        module_id: &ModuleNodeId,
    ) -> Result<&ModuleNode, ModuleTreeError> {
        self.modules
            .get(module_id)
            .ok_or(ModuleTreeError::ModuleNotFound(*module_id))
    }

    // Helper needed for visibility check upwards (simplified version of ModuleTree::is_accessible)
    // Checks if `target_id` (decl or inline mod) is accessible *from* `potential_parent_id`
    #[allow(unused_variables, dead_code)]
    pub(super) fn is_accessible_from(
        &self,
        potential_parent_id: ModuleNodeId,
        target_id: ModuleNodeId,
    ) -> bool {
        is_accessible_from(self, potential_parent_id, target_id)
    }

    /// Checks if an item (`target_item_id`) is reachable via a chain of `ReExports` relations
    /// starting from a specific `ImportNode` (`start_import_id`).
    /// Used to detect potential re-export cycles or verify paths.
    #[allow(
        dead_code,
        reason = "May be useful later for cycle detection or validation"
    )]
    fn is_part_of_reexport_chain(
        &self,
        start_import_id: ImportNodeId,
        target_item_id: AnyNodeId, // Target can be any node type
    ) -> Result<bool, ModuleTreeError> {
        is_part_of_reexport_chain(self, start_import_id, target_item_id)
    }

    // TODO: Make a parallellized version with rayon
    // fn process_export_rels(&self, graph: &ParsedCodeGraph) -> Result<Vec<TreeRelation>, ModuleTreeError> {
    //     todo!()
    // }
    //
    // or

    #[cfg(not(feature = "reexport"))]
    pub fn process_export_rels(&mut self, graph: &ParsedCodeGraph) -> Result<(), ModuleTreeError> {
        // Take ownership of the pending exports Vec, leaving None in its place.
        let pending = match self.pending_exports.take() {
            Some(p) => p,
            None => {
                log::warn!(target: LOG_TARGET_MOD_TREE_BUILD, "process_export_rels called when pending_exports was already None.");
                return Ok(()); // Nothing to process
            }
        };

        let mut new_relations: Vec<TreeRelation> = Vec::new();
        for export in pending {
            // Iterate over the owned Vec
            // get the target node:
            let source_mod_id = export.containing_mod_id(); // Use owned export
            let export_node = export.export_node();

            // Create relation
            // let relation = Relation { // Relation creation moved to resolve_single_export
            //     // WARNING:
            //     // Bug, currently forms relation with it's containing module, NOT the target that
            //     // the `ImportNode` is actually re-exporting.
            //     source: *source_mod_id.as_inner(), // Use NodeId directly
            //     target: export_node.id, // Use NodeId directly
            //     kind: RelationKind::ReExports,
            // };
            // self.log_rel(relation, None);

            new_relations.push(relation.into());

            // NOTE: `relation` is not defined here, this block seems broken.
            // Add to reexport_index
            // FIXME: This block is likely broken due to `as_inner` and `get_item_module_path` issues.
            //        Commenting out until `get_item_module_path` is refactored or this cfg block removed.
            /*
            if let Some(reexport_name) = export_node.source_path.last() {
                // ERROR: Uses as_inner() and potentially broken get_item_module_path
                let mut reexport_path = graph.get_item_module_path(*source_mod_id.as_inner());
                // Check for renamed export path, e.g. `a::b::Struct as RenamedStruct`
                if export_node.is_renamed() {
                    // if renamed, use visible_name for path extension
                    // TODO: Keep a list of renamed modules specifically to track possible
                    // collisions.
                    reexport_path.push(export_node.visible_name.clone());
                } else {
                    // otherwise, use standard name
                    reexport_path.push(reexport_name.clone());
                }

                let node_path = NodePath::try_from(reexport_path)
                    .map_err(|e| ModuleTreeError::NodePathValidation(Box::new(e)))?;

                let debug_node_path = node_path.clone();

                // Check for duplicate re-exports at the same path
                match self.reexport_index.entry(node_path) {
                    std::collections::hash_map::Entry::Occupied(entry) => {
                        // NOTE: Could filter for cfg here, to make graph cfg aware in a
                        // relatively easy way.
                        let existing_id = *entry.get();
                        if existing_id != export_node.id {
                            // Found a different NodeId already registered for this exact path.
                            return Err(ModuleTreeError::ConflictingReExportPath {
                                path: debug_node_path, // Use the cloned path
                                existing_id,
                                conflicting_id: export_node.id,
                            });
                        }
                        // If it's the same ID, do nothing (idempotent)
                    }
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        // Path is free, insert the new re-export ID.
                        entry.insert(export_node.id); // ERROR: export_node.id is ImportNodeId, reexport_index expects ReexportNodeId
                    }
                }
            }
            */
        }
        for new_tr in new_relations {
            // NOTE: new_relations might be empty due to commented block
            self.add_rel(new_tr);
        }

        Ok(())
    }

    /// Iterates through pending re-exports (`pub use`), resolves their targets,
    /// updates the `reexport_index`, and adds the corresponding `ReExports`
    /// relations to the `tree_relations`.
    ///
    /// Relies on `path_index` and `decl_index` being populated correctly beforehand.
    /// Returns an error if a re-export target cannot be resolved or if conflicting
    /// re-exports are found at the same public path.
    #[cfg(feature = "reexport")]
    pub fn process_export_rels(
        &mut self,
        graph: &ParsedCodeGraph, // Keep graph for potential future use in logging or resolution
    ) -> Result<(), ModuleTreeError> {
        // Take ownership of the pending exports Vec, leaving None in its place.
        let pending = match self.pending_exports.take() {
            Some(p) => p,
            None => {
                log::warn!(target: LOG_TARGET_MOD_TREE_BUILD, "process_export_rels called when pending_exports was already None.");
                return Ok(()); // Nothing to process
            }
        };

        let nodes = PrimaryNodes::new(graph);
        for export in pending {
            // Iterate over the owned Vec
            // Call the helper function to resolve this single export
            match self.resolve_single_export(&export, graph, &nodes) {
                Ok((relation, public_reexport_path)) => {
                    // Log the correctly formed relation
                    // Note: The target_node_id is relation.target
                    // The target() method always returns AnyNodeId, so no match needed.
                    let target_node_id = relation.target();

                    self.log_relation(relation, Some("ReExport Target Resolved")); // Log before potential error

                    let reexport = target_node_id.try_into()?; // Convert AnyNodeId to ReexportNodeId

                    // Update the reexport_index: public_path -> target_node_id
                    self.add_reexport_checked(public_reexport_path, reexport)?;

                    // If index update succeeded, add relation using the unchecked method
                    // TODO: Revisit this, not sure this is sound.
                    self.add_rel(relation.into());
                }
                Err(e) => {
                    // Decide error handling: Propagate first error or collect all?
                    // Propagating first error for now.
                    log::error!(target: LOG_TARGET_MOD_TREE_BUILD, "Failed to resolve pending export {:#?}: {}", export, e);
                    return Err(e);
                }
            } // End match resolve_single_export
        } // End loop through pending_exports

        Ok(())
    }

    /// Processes pending re-exports (`pub use`) to:
    /// 1. Create `RelationKind::ReExports` between the `ImportNode` and the actual item being  re-exported.
    /// 2. Populate the `reexport_index` mapping the new public path to the ID of the re-exported item.
    ///
    /// Relies on `path_index` and `decl_index` being populated correctly beforehand.
    /// Returns an error if a re-export target cannot be resolved or if conflicting re-exports are found.
    #[cfg(feature = "reexport")]
    fn resolve_single_export(
        &self,
        export: &PendingExport,
        graph: &ParsedCodeGraph,
        nodes: &PrimaryNodes<'_>,
    ) -> Result<(SyntacticRelation, NodePath), ModuleTreeError> {
        // Changed return type
        let source_mod_id = export.containing_mod_id();
        let export_node = export.export_node();
        let export_node_id = export_node.id; // Get ImportNodeId

        // Always use the original source_path to find the target item
        let target_path_segments = export_node.source_path();

        if target_path_segments.is_empty() {
            return Err(ModuleTreeError::NodePathValidation(Box::new(
                SynParserError::NodeValidation("Empty export path".into()),
            )));
        }

        let first_segment = &target_path_segments[0];

        // --- Delegate ALL path resolution to resolve_path_relative_to ---
        let (base_module_id, segments_to_resolve) = if first_segment == "crate" {
            (self.root(), &target_path_segments[1..]) // Start from root, skip "crate"
        } else {
            (source_mod_id, target_path_segments) // Start from containing mod, use full path
        };

        // Check for external crate re-exports *before* attempting local resolution
        if base_module_id == self.root()
            && !segments_to_resolve.is_empty()
            && graph.is_dependency(&segments_to_resolve[0])
        {
            self.log_resolve_single_export_external(segments_to_resolve);
            // Return specific error for external re-exports that SPP might handle later
            return Err(ModuleTreeError::ExternalItemNotResolved(
                export_node_id.as_any(),
            )); // Use AnyNodeId
        }

        // Resolve the path, expecting AnyNodeId
        let target_any_id: AnyNodeId =
            self // Changed: Expect AnyNodeId
                .resolve_path_relative_to(base_module_id, segments_to_resolve, nodes)
                .map_err(|e| {
                    self.wrap_resolution_error(e, export_node_id.as_any(), target_path_segments)
                })?;

        // --- If target_any_id was found ---

        // Try to convert the resolved AnyNodeId to PrimaryNodeId, as required by ReExports relation
        let target_primary_id = PrimaryNodeId::try_from(target_any_id).map_err(|_| {
            // If conversion fails, it means the resolved item is not a primary node type
            // (e.g., it resolved to a Field or Variant, which cannot be directly re-exported this way).
            log::error!(target: LOG_TARGET_MOD_TREE_BUILD, "Re-export target {} resolved to a non-primary node type ({:?}), which is invalid for ReExports relation.", target_any_id, target_any_id);
            // Explicitly handle NodePath conversion error within the closure
            match NodePath::try_from(target_path_segments.to_vec()) {
                Ok(path_for_error) => ModuleTreeError::UnresolvedReExportTarget {
                    path: path_for_error, // Provide path context
                    import_node_id: Some(export_node_id.as_any()), // Provide import node context
                },
                Err(e) => {
                    // If NodePath conversion fails, return that specific error
                    ModuleTreeError::NodePathValidation(Box::new(e))
                }
            }
        })?;

        // Create the SyntacticRelation::ReExports
        let relation = SyntacticRelation::ReExports {
            source: export_node_id,    // Source is ImportNodeId
            target: target_primary_id, // Target must be PrimaryNodeId
        };
        self.log_relation(relation, Some("resolve_single_export created relation")); // Use new log helper

        // Construct the public path using the visible_name
        let containing_module = self.get_module_checked(&source_mod_id)?;
        let mut public_path_vec = containing_module.path().clone();
        public_path_vec.push(export_node.visible_name.clone()); // Use the name it's exported AS
        let public_reexport_path = NodePath::try_from(public_path_vec)?;

        Ok((relation, public_reexport_path))
    }

    /// Helper to resolve a path relative to a starting module.
    /// This is a complex function mimicking Rust's name resolution.
    fn resolve_path_relative_to(
        &self,
        base_module_id: ModuleNodeId,
        path_segments: &[String],
        nodes: &PrimaryNodes<'_>,
    ) -> Result<AnyNodeId, ModuleTreeError> {
        resolve_path_relative_to(self, base_module_id, path_segments, nodes)
    }

    /// Links each import to what it brings in, with a relation from the item to the import. What comes from
    /// another crate has no item, and is listed with its cause in [`Self::unresolved_imports`].
    ///
    /// An import can lead through others, so one link can make the next possible, and this repeats until
    /// there is no new one. One that an attribute macro gets, itself or with a module around it, is not linked: what the
    /// macro makes of it can name something else. As in rustc, that an import has no name in a namespace, so that a glob import may
    /// give it, counts only when nothing else can be linked. Links are never taken back.
    pub(crate) fn link_imports(
        &mut self,
        index: &GraphIndex,
        library: Option<&TypeRelationResolver>,
    ) -> Result<(), SynParserError> {
        let imports = self.pending_imports.iter();
        let imports = imports.map(|import| (import.containing_mod_id(), import.import_node().id));
        let exports = self.pending_exports.iter().flatten();
        let exports = exports.map(|export| (export.containing_mod_id(), export.export_node().id));
        let imports: Vec<_> = imports.chain(exports).collect();
        let resolver = TypeRelationResolver::new(index, self, library);
        let (mut as_written, mut replaced) = (Vec::new(), Vec::new());
        for (module, id) in imports {
            let has_macro = |of: &[Attribute]| of.iter().any(|one| one.state.replaces_item());
            let mut around = self.with_parents(module).into_iter();
            let is_replaced = has_macro(&resolver.import(id)?.attributes)
                || around.any(|module| has_macro(&self.modules[&module].attributes));
            match is_replaced {
                true => replaced.push(UnresolvedImport {
                    import: id,
                    cause: Cause::MaybeFromMacro { module },
                    outside: Vec::new(),
                }),
                false => as_written.push((module, id)),
            }
        }
        let imports = as_written;

        let mut links = FxHashSet::default();
        loop {
            let resolver = TypeRelationResolver::new(index, self, library);
            let (mut found, mut globs) = (Vec::new(), Vec::new());
            let mut perhaps = FxHashMap::default();
            for (module, id) in &imports {
                let import = resolver.import(*id)?;
                if self.module_of_glob(*id).is_some() {
                    continue;
                }
                if import.is_glob
                    && let Some(read) = resolver.module_of_glob(*module, import)?
                {
                    globs.push((*id, read));
                    let items = resolver.glob_targets(*module, import, read)?;
                    links.extend(items.iter().map(|source| (Importable::Item(*source), *id)));
                    // Modules may read each other with glob imports, and lookups allow for that.
                    found.extend(items.into_iter().map(|source| (source.into(), *id, true)));
                    continue;
                }
                let targets = resolver.import_targets(*module, import)?;
                let all = targets.perhaps.into_iter();
                perhaps.extend(all.map(|(namespace, why)| ((*id, namespace), why)));
                for source in targets.known {
                    if !links.contains(&(source, *id)) {
                        found.push((source, *id, false));
                    }
                }
            }
            let mut is_done = globs.is_empty();
            self.glob_modules.extend(globs);
            self.perhaps_imported = perhaps;
            for (source, target, is_glob) in found {
                // Without the item, which may come from a macro, imports can seem to stand for each other.
                if is_glob || !self.leads_to(source, target) {
                    self.add_rel(source.brought_in_by(target).into());
                    links.insert((source, target));
                    is_done = false;
                }
            }
            if is_done && self.are_imports_settled {
                break;
            }
            self.are_imports_settled = is_done;
        }

        let linked: FxHashSet<_> = links.iter().map(|(_, import)| *import).collect();
        let resolver = TypeRelationResolver::new(index, self, library);
        let mut unresolved_imports = replaced;
        for (module, id) in imports {
            if linked.contains(&id) {
                continue;
            }
            let import = resolver.import(id)?;
            let cause = match self.module_of_glob(id) {
                Some(read) => resolver.why_empty(read),
                None => {
                    let base = self.import_base(module, import);
                    Some(resolver.explain_unlinked(base, import)?)
                }
            };
            let Some(cause) = cause else {
                continue;
            };
            unresolved_imports.push(UnresolvedImport {
                import: id,
                cause,
                outside: resolver.outside_of_import(module, import)?,
            });
        }
        self.unresolved_imports = unresolved_imports;
        Ok(())
    }

    pub(super) fn are_imports_settled(&self) -> bool {
        self.are_imports_settled
    }

    /// Why an import that leads to items can also bring in something in `namespace`, where none of them has a name.
    pub(super) fn perhaps_imported(
        &self,
        import: ImportNodeId,
        namespace: Namespace,
    ) -> Option<Perhaps> {
        self.perhaps_imported.get(&(import, namespace)).copied()
    }

    /// The module that a glob import reads, once it is linked.
    pub(super) fn module_of_glob(&self, import: ImportNodeId) -> Option<ModuleNodeId> {
        self.glob_modules.get(&import).copied()
    }

    /// The module where the path of an import starts, if no keyword says so.
    pub(super) fn import_base(&self, module: ModuleNodeId, import: &ImportNode) -> ModuleNodeId {
        let (front, names) = Front::of(import.source_path());
        match (front, names.first().map(String::as_str)) {
            // `$crate` says by itself where the path starts.
            (Front::Crate, _) => module,
            (_, Some("crate" | "self" | "super")) => module,
            (Front::Colons, _) => self.root(),
            // In edition 2015, `use` paths start at the crate root.
            (Front::Nothing, _) if self.paths_from_root => self.root(),
            (Front::Nothing, _) => module,
        }
    }

    /// Whether following the links of `source` arrives at the import `target`.
    fn leads_to(&self, source: Importable, target: ImportNodeId) -> bool {
        let mut next = vec![source];
        let mut seen = FxHashSet::default();
        while let Some(source) = next.pop() {
            let Importable::Item(PrimaryNodeId::Import(import)) = source else {
                continue;
            };
            if import == target {
                return true;
            }
            if seen.insert(import) {
                let id = import.as_any();
                let links = self.get_iter_relations_to(&id);
                next.extend(links.filter_map(|link| Importable::of_link(link.rel())));
            }
        }
        false
    }

    pub(crate) fn add_code_blocks(&mut self, blocks: &[CodeBlock]) {
        for block in blocks {
            if self.modules.contains_key(&block.module) {
                let items = block.items.iter().map(|item| (*item, block.key));
                self.homes_in_code.extend(items);
                self.code_blocks.insert(block.key, block.clone());
            }
        }
    }

    /// The block in code that has `item`. Outside of it its name does not count.
    pub(super) fn block_of(&self, item: PrimaryNodeId) -> Option<BlockKey> {
        let id = item.as_any();
        let mut relations = self.get_iter_relations_to(&id);
        relations.find_map(|relation| match relation.rel() {
            SyntacticRelation::InitializerItem { source, .. } => Some((*source).into()),
            SyntacticRelation::CodeItem { target, .. } => self.homes_in_code.get(target).copied(),
            _ => None,
        })
    }

    /// The item itself, or the impl or trait that it is in.
    pub(super) fn home_of(&self, item: AnyNodeId) -> Option<PrimaryNodeId> {
        PrimaryNodeId::try_from(item).ok().or_else(|| {
            let mut links = self.get_iter_relations_to(&item);
            links.find_map(|link| match link.rel() {
                SyntacticRelation::ImplAssociatedItem { source, .. } => Some((*source).into()),
                SyntacticRelation::TraitAssociatedItem { source, .. } => Some((*source).into()),
                _ => None,
            })
        })
    }

    /// The code around an item in code, from the outside in. Each method comes after its impl or trait.
    pub(super) fn code_around(&self, item: PrimaryNodeId) -> Vec<AnyNodeId> {
        let mut around = Vec::new();
        let mut next = self.block_of(item);
        while let Some(block) = next {
            let owner = AnyNodeId::from(block.owner);
            around.push(owner);
            let home = self.home_of(owner);
            around.extend(home.map(|id| id.as_any()).filter(|id| *id != owner));
            next = home.and_then(|id| self.block_of(id));
        }
        around.reverse();
        around
    }

    /// `None` for the value of a const or static.
    pub(super) fn code_block(&self, key: BlockKey) -> Option<&CodeBlock> {
        self.code_blocks.get(&key)
    }

    /// The same for an item in `home` with this visibility.
    pub(super) fn is_in_scope(
        &self,
        visibility: &VisibilityKind,
        home: ModuleNodeId,
        user: ModuleNodeId,
    ) -> Result<bool, ModuleTreeError> {
        let scope = match visibility {
            VisibilityKind::Public | VisibilityKind::Crate => return Ok(true),
            VisibilityKind::Inherited => home,
            VisibilityKind::Restricted(path) => self
                .restriction_scope(home, path)
                .ok_or(ModuleTreeError::ContainingModuleNotFound(home.as_any()))?,
        };
        Ok(self.with_parents(user).contains(&scope))
    }

    /// The module that `pub(in path)`, `pub(super)` or `pub(self)` names for an item in `home`.
    ///
    /// Rust allows only `home` and the modules around it, so the length of the path tells which one it is.
    /// Looking the names up instead can meet an import of the same name, or a module that is not visible.
    pub(super) fn restriction_scope(
        &self,
        home: ModuleNodeId,
        path: &[String],
    ) -> Option<ModuleNodeId> {
        let around = self.with_parents(home);
        let supers = path.iter().filter(|name| *name == "super").count();
        let names = path.iter();
        let names = names.filter(|name| !matches!(name.as_str(), "crate" | "self" | "super"));
        let start = match path.first()?.as_str() {
            "self" | "super" => (around.len() - 1).checked_sub(supers)?,
            // `pub(in crate::a)`, and `pub(in a)` in edition 2015.
            _ => 0,
        };
        let depth = start + names.count();
        around.iter().rev().nth(depth).copied()
    }

    /// The module and those around it, from the inside to the root.
    pub(super) fn with_parents(&self, module: ModuleNodeId) -> Vec<ModuleNodeId> {
        std::iter::successors(Some(module), |module| self.get_parent_module_id(*module)).collect()
    }

    #[allow(dead_code)]
    fn get_reexport_name(&self, module_id: ModuleNodeId, item_id: ImportNodeId) -> Option<String> {
        // Changed: item_id is ImportNodeId
        self.pending_exports
            .as_deref() // Get Option<&[PendingExport]>
            .and_then(|exports| {
                // Iterate over the slice if Some
                exports
                    .iter()
                    .find(|exp| {
                        exp.containing_mod_id() == module_id && exp.export_node().id == item_id
                    })
                    .and_then(|exp| exp.export_node().source_path.last().cloned())
            })
    }

    #[allow(dead_code)]
    fn get_contained_mod(&self, child_id: ModuleNodeId) -> Result<&ModuleNode, ModuleTreeError> {
        let child_module_node =
            self.modules
                .get(&child_id)
                .ok_or(ModuleTreeError::ContainingModuleNotFound(
                    child_id.as_any(), // Use AnyNodeId in error
                ))?;
        Ok(child_module_node)
    }

    /// Finds the NodeId of the definition module corresponding to a declaration module ID.
    #[allow(dead_code)]
    pub(super) fn find_definition_for_declaration(
        &self,
        decl_id: ModuleNodeId,
    ) -> Option<ModuleNodeId> {
        self.get_iter_relations_from(&decl_id.as_any())?
            .find_map(|tr| tr.rel().resolves_to_defn(decl_id))
    }

    /// The `mod name;` that leads to the file with this module.
    pub(super) fn declaration_of(&self, module: ModuleNodeId) -> Option<ModuleNodeId> {
        let id = module.as_any();
        let mut relations = self.get_iter_relations_to(&id);
        relations.find_map(|relation| match relation.rel() {
            SyntacticRelation::ResolvesToDefinition { source, .. }
            | SyntacticRelation::CustomPath { source, .. } => Some(*source),
            _ => None,
        })
    }

    /// Whether a build without tests does not have the module: it, or one around it, is under `#[cfg(test)]` or a
    /// condition that no such build meets.
    pub(super) fn is_in_test(&self, module: ModuleNodeId, cfg: &ActiveCfg) -> bool {
        let mut around = std::iter::successors(Some(module), |id| self.get_parent_module_id(*id));
        around.any(|id| {
            let mut both = [Some(id), self.declaration_of(id)].into_iter().flatten();
            both.any(|id| {
                let own = self.modules.get(&id);
                own.is_some_and(|own| !cfg.includes_without_tests(&own.cfgs))
            })
        })
    }

    /// Finds the parent `ModuleNodeId` of a given `ModuleNodeId`.
    ///
    /// Handles both inline modules (direct parent via `Contains`) and file-based modules
    /// (finds the declaration via `ResolvesToDefinition`/`CustomPath`, then finds the declaration's parent).
    pub(super) fn get_parent_module_id(&self, module_id: ModuleNodeId) -> Option<ModuleNodeId> {
        // First, try finding a direct 'Contains' relation targeting this module_id.
        // This covers inline modules and declarations contained directly.
        let direct_parent = self
            .get_iter_relations_to(&module_id.as_any()) // Use as_any()
            .find_map(|tr| match tr.rel() {
                SyntacticRelation::Contains { source, target }
                    if target.as_any() == module_id.as_any() =>
                // Use as_any()
                {
                    Some(*source) // Source is already ModuleNodeId
                }
                _ => None,
            });

        if direct_parent.is_some() {
            return direct_parent;
        }

        // If no direct parent found via Contains, check if `module_id` is a file-based definition.
        // If so, find its declaration and then the declaration's parent.
        self.get_iter_relations_to(&module_id.as_any()) // Use as_any()
            .find_map(|tr| match tr.rel() {
                // Find the relation linking a declaration *to* this definition
                SyntacticRelation::ResolvesToDefinition {
                    source: decl_id,
                    target,
                }
                | SyntacticRelation::CustomPath {
                    source: decl_id,
                    target,
                } if *target == module_id => {
                    // Found the declaration ID (`decl_id`). Now find *its* parent.
                    self.get_iter_relations_to(&decl_id.as_any()) // Use as_any()
                        .find_map(|decl_tr| match decl_tr.rel() {
                            SyntacticRelation::Contains {
                                source: parent_id,
                                target: contains_target,
                            } if contains_target.as_any() == decl_id.as_any() =>
                            // Compare AnyNodeId representations
                            {
                                Some(*parent_id) // Parent is already ModuleNodeId
                            }
                            _ => None,
                        })
                }
                _ => None,
            })
    }

    /// Determines the effective visibility of a module definition for access checks.
    ///
    /// For inline modules or the crate root, it's the visibility stored on the `ModuleNode` itself.
    /// For file-based modules (that are not the root), it's the visibility of the corresponding
    /// `mod name;` declaration statement found via `ResolvesToDefinition` or `CustomPath` relations.
    /// If the declaration cannot be found (e.g., unlinked module file), it defaults to the
    /// visibility stored on the definition node itself (which is typically `Inherited`).
    pub(super) fn get_effective_visibility(
        &self,
        module_def_id: ModuleNodeId,
    ) -> Option<&VisibilityKind> {
        get_effective_visibility(self, module_def_id)
    }

    /// Checks if the `target` module is accessible from the `source` module based on visibility rules.
    pub fn is_accessible(&self, source: ModuleNodeId, target: ModuleNodeId) -> bool {
        is_accessible(self, source, target)
    }

    /// Checks for duplicates among all relations
    #[cfg(feature = "validate")]
    pub(crate) fn validate_unique_rels(&self) -> bool {
        let rels = &self.tree_relations();
        let unique_rels = rels.iter().fold(Vec::new(), |mut acc, rel| {
            if !acc.contains(rel) {
                acc.push(*rel);
            } else {
                // Temporary noisy logging to locate duplicates in CI
                eprintln!(
                    "[validate_unique_rels] duplicate relation kind={} src={:?} tgt={:?}",
                    rel.rel().kind_str(),
                    rel.rel().source(),
                    rel.rel().target()
                );
                if let Ok(mod_id) = rel.rel().source().try_into() {
                    if let Some(module) = self.modules.get(&mod_id) {
                        eprintln!(
                            "  source module name={} path={:?}",
                            module.name, module.path
                        );
                    }
                }
                self.log_relation_verbose(*rel);
            }
            acc
        });
        unique_rels.len() == rels.len()
    }

    /// Checks for duplicates among all relations, but returns true in the case of duplicate
    /// Contains relations with `impl` targets.
    // WARN: Note that this is due to the known limitation documented here:
    // - See known limitation #8 in ploke/docs/plans/uuid_refactor/02c_phase2_known_limitations.md
    #[cfg(feature = "validate")]
    pub(crate) fn validate_nonunique_rels(&self) -> bool {
        let rels = &self.tree_relations();
        let mut dup_impls = Vec::new();
        let unique_rels = rels.iter().fold(Vec::new(), |mut acc, rel| {
            if !acc.contains(rel) {
                acc.push(*rel);
            } else if rel.rel().is_contains()
                && TryInto::<ImplNodeId>::try_into(rel.rel().target()).is_ok()
            {
                dup_impls.push(rel);
                self.log_relation_verbose_target(*rel, "debug_dup");
            }
            acc
        });
        let unique_with_dups = unique_rels.len() + dup_impls.len();
        unique_with_dups == rels.len()
    }
}
// Extension trait for Path normalization
pub trait PathNormalize {
    fn normalize(&self) -> PathBuf;
}

impl PathNormalize for std::path::Path {
    fn normalize(&self) -> PathBuf {
        let mut components = Vec::new();

        for component in self.components() {
            match component {
                std::path::Component::ParentDir => match components.last() {
                    Some(std::path::Component::Normal(_)) => {
                        components.pop();
                    }
                    Some(std::path::Component::RootDir) => {}
                    _ => components.push(component),
                },
                std::path::Component::CurDir => continue,
                _ => components.push(component),
            }
        }

        components.iter().collect()
    }
}
