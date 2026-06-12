#![allow(clippy::result_large_err)]

use std::{collections::BTreeMap, ops::Deref};

use cozo::{DataValue, MemStorage, NamedRows, Num, ScriptMutability, UuidWrapper};
use itertools::Itertools;
use ploke_core::{ContentKey, EmbeddingData};
use ploke_core::embeddings::{
    EmbRelName, EmbeddingModelId, EmbeddingProviderSlug, EmbeddingSet, EmbeddingSetId,
    EmbeddingShape, HnswRelName,
};
use ploke_error::Error as PlokeError;
use syn_parser::utils::LogStyle as _;
use tokio::fs;
use tracing::{debug, error, info, instrument};
use uuid::Uuid;

use crate::{
    Database, DbError, EmbedDataVerbose, NodeType, QueryResult, TypedEmbedData,
    create_index_for_set,
    database::HNSW_SUFFIX,
    multi_embedding::schema::{CozoEmbeddingSetExt, EmbeddingSetExt, EmbeddingVector},
    query::builder::EMBEDDABLE_NODES_NOW,
};

pub const ANCESTOR_RULES_NOW: &str = r#"
parent_of[child, parent] := *syntax_edge{source_id: parent, target_id: child, relation_kind: "Contains" @ 'NOW'}

ancestor[desc, asc] := parent_of[desc, asc]
ancestor[desc, asc] := parent_of[desc, intermediate], ancestor[intermediate, asc]
"#;

/// METHOD_NODE_ANCESTOR_RULE - extends `parent_of` / `ancestor` for associated items.
///
/// This rule connects associated item IDs to their parent impl/trait owners via syntax_edge
/// relations, allowing associated items to reach root modules (and thus `file_mod`).
///
/// Methods, associated consts, and associated type aliases use `ImplAssociatedItem` /
/// `TraitAssociatedItem` edges from the parser.
/// The rule composes with existing ANCESTOR_RULES_NOW by extending `parent_of`.
///
/// Connection path: associated item -> impl/trait -> module -> file_mod
pub const METHOD_NODE_ANCESTOR_RULE: &str = r#"
# Associated item parent relations: connect associated items to their impl/trait owners
# Note: In syntax_edge, source is parent (impl/trait), target is child (associated item)
parent_of[item_id, impl_id] := *syntax_edge{source_id: impl_id, target_id: item_id, relation_kind: "ImplAssociatedItem" @ 'NOW'}
parent_of[item_id, trait_id] := *syntax_edge{source_id: trait_id, target_id: item_id, relation_kind: "TraitAssociatedItem" @ 'NOW'}
"#;

/// Trait used to extend the database with embeddings-aware methods
pub trait EmbeddingExt {
    // TODO: Add substitute functions for:
    //  - [ ] ploke-db database.rs
    //      - [ ] get_path_info
    //      - [ ] retract_embedded_files
    //  - [ ] change type handling on:
    //      - [ ] get_unembed_rel_data
    //      - [ ] get_embedded_node_data

    /// Counts the code primary node code items that have not yet been embedded.
    ///
    /// Queries the underlying database to determine which nodes have been embedded or not by the
    /// presence/absence of an associated vector for the given embedding set (identified by the
    /// embedding_set_id).
    ///
    /// In the case of nodes being processed into vector embeddings, this function can be used to
    /// determine which nodes have not yet been embedded, while some may already have been
    /// embedded.
    ///
    /// Useful in `ploke-embed` when processing vector embeddings.
    fn count_pending_embeddings(&self, embedding_set_id: &EmbeddingSet) -> Result<usize, DbError>;

    /// Counts pending embeddings including method nodes (extended embeddable set).
    ///
    /// This is similar to `count_pending_embeddings`, but includes method nodes that can reach
    /// root modules via the METHOD_NODE_ANCESTOR_RULE. The extended embeddable set includes:
    /// - All primary nodes (functions, structs, enums, traits, modules, consts, statics, macros, type_aliases, unions)
    /// - Method nodes connected to impl/trait owners that can reach root modules
    ///
    /// This count is useful when determining how many total nodes (including methods) still need
    /// embeddings generated, as opposed to `count_pending_embeddings` which only counts primary nodes.
    fn count_pending_embeddings_including_methods(
        &self,
        embedding_set: &EmbeddingSet,
    ) -> Result<usize, DbError>;

    /// Helper function to specifically count unembedded non-files.
    ///
    /// Similar to `count_pending_embeddings`, it is useful when processing vector embeddings in
    /// `ploke-embed`.
    fn count_unembedded_nonfiles(&self, embedding_set_id: &EmbeddingSet) -> Result<usize, DbError>;

    /// Helper function to specifically count unembedded files.
    ///
    // Similar to `count_pending_embeddings`, it is useful when processing vector embeddings in
    // `ploke-embed`
    fn count_unembedded_files(&self, embedding_set_id: &EmbeddingSet) -> Result<usize, DbError>;

    /// Checks for the presence of the embedding info for a given embedding set.
    fn is_embedding_set_row_present(
        &self,
        embedding_set_id: &EmbeddingSet,
    ) -> Result<bool, DbError>;

    fn is_embedding_id_present(&self, embedding_set_id: EmbeddingSetId) -> Result<bool, DbError>;

    fn get_embedding_rel_name(
        &self,
        embedding_set_id: EmbeddingSetId,
    ) -> Result<EmbRelName, DbError>;

    /// Checks whether or not a given vector relation name is already registered in the database.
    ///
    /// Useful when checking that the database has registered the relation for and embedding model.
    ///
    /// e.g. If the relation is present in the database, then the database is ready to register
    /// the embedding vectors for code snippets.
    fn is_relation_registered(&self, relation_name: &EmbRelName) -> Result<bool, DbError>;

    /// Checks whether the 'embedding_set' relation has been created in the database.
    ///
    /// Note that this is separate from using a `put` to add a new row for that relation - this is
    /// just to check that the spec for the row itself has been registered in the database, and
    /// this should have been done during setup for the database.
    ///
    /// Useful when we want to ensure that `embedding_set` exists to prevent the failure of other
    /// database methods.
    fn is_embedding_set_registered(&self) -> Result<bool, DbError>;

    fn script_pending_nodes_rhs(&self, embedding_set: &EmbeddingSet) -> String;

    /// These nodes are also filtered in the function `embeddable_nodes_now` (cfg-gated) behind the
    /// lazy static for the rhs script, `EMBEDDABLE_NODES_NOW`, and form the set of nodes that we
    /// use for embeddings.
    fn script_embeddable_nodes_now_rhs() -> &'static str;

    /// Returns a CozoScript RHS that defines the extended embeddable set including methods.
    ///
    /// The extended set includes:
    /// - All primary nodes (from `embeddable_nodes_now()`)
    /// - Method nodes that can reach root modules via METHOD_NODE_ANCESTOR_RULE
    ///
    /// This is used for counting and retrieving nodes that should have embeddings,
    /// including methods that are associated with impl/trait blocks.
    fn script_embeddable_nodes_extended_rhs(&self, embedding_set: &EmbeddingSet) -> String;

    /// The script used to get the common nodes in `get_common_nodes`
    fn script_get_common_nodes(&self) -> Result<String, DbError>;

    /// Get the rows for nodes that we often use for embeddings or other similar functions, which
    /// are grouped in this function by the common fields they share, namely:
    ///
    /// id, name, tracking_hash, span
    ///
    /// These nodes are also filtered in the function `embeddable_nodes_now` (cfg-gated) behind the
    /// lazy static for the rhs script, `EMBEDDABLE_NODES_NOW`, and form the set of nodes that we
    /// use for embeddings.
    ///
    /// See also `script_embeddable_nodes_now_rhs` above
    fn get_common_nodes(&self) -> Result<QueryResult, PlokeError>;

    /// Retrieves ordered embedding data for the given ids constrained to a specific embedding set.
    // ANCHOR: get_nodes_ordered_for_set_primary_nodes
    fn get_nodes_ordered_for_set(
        &self,
        nodes: Vec<Uuid>,
        embedding_set: &EmbeddingSet,
    ) -> Result<Vec<EmbeddingData>, PlokeError>;

    // ANCHOR: get_rel_with_cursor_primary_nodes
    fn get_rel_with_cursor(
        &self,
        node_type: NodeType,
        limit: usize,
        cursor: Uuid,
        embedding_set: &EmbeddingSet,
    ) -> Result<TypedEmbedData, PlokeError>;

    fn update_embeddings_batch(
        &self,
        updates: Vec<(Uuid, Vec<f64>)>,
        embedding_set: &EmbeddingSet,
    ) -> Result<(), DbError>;

    fn get_unembed_rel(
        &self,
        node_type: NodeType,
        limit: usize,
        cursor: usize,
        embedding_set: EmbeddingSet,
    ) -> Result<TypedEmbedData, PlokeError>;

    fn ensure_default_relation_set(&self) -> Result<(), PlokeError>;

    fn replace_embedding_set_relation(&self, embedding_set: EmbeddingSet)
    -> Result<(), PlokeError>;

    fn create_embedding_set_relation(&self) -> Result<(), PlokeError>;

    fn put_embedding_set(&self, embedding_set: &EmbeddingSet) -> Result<(), PlokeError>;

    fn is_hnsw_relation_registered(&self, relation_name: &HnswRelName) -> Result<bool, DbError>;

    fn create_vector_embedding_relation(&self, embedding_set: &EmbeddingSet)
    -> Result<(), DbError>;

    fn ensure_vector_embedding_relation(&self, embedding_set: &EmbeddingSet)
    -> Result<(), DbError>;

    fn is_vector_embedding_registered(&self, embedding_set: &EmbeddingSet)
    -> Result<bool, DbError>;

    fn setup_multi_embedding(&self) -> Result<(), ploke_error::Error>;

    fn get_rel_name_by_id(&self, embedding_set_id: EmbeddingSetId) -> Result<NamedRows, DbError>;

    fn ensure_embedding_set_relation(&self) -> Result<(), PlokeError>;

    // fn get_path_info(&self) -> Result<QueryResult, PlokeError>;
    fn count_complete_embeddings(&self, embedding_set: &EmbeddingSet) -> Result<usize, DbError>;
    fn script_complete_nodes_rhs(&self, embedding_set: &EmbeddingSet) -> String;

    fn count_embeddings_for_set(&self, embedding_set: &EmbeddingSet) -> Result<usize, DbError>;

    fn set_embeddings_rule(&self, embedding_set: &EmbeddingSet) -> String;

    fn count_common_nodes(&self) -> Result<usize, PlokeError>;

    // fn get_node_info<T: From<NamedRows>>(&self, rel_name: &str) -> Result<T, DbError>;
}

impl EmbeddingExt for cozo::Db<cozo::MemStorage> {
    fn count_pending_embeddings(&self, embedding_set: &EmbeddingSet) -> Result<usize, DbError> {
        let emb_vec_rel = embedding_set.rel_name();
        let pending_nodes_rhs = self.script_pending_nodes_rhs(embedding_set);

        // `script_pending_nodes_rhs` negates the derived `has_live_embedding` rule, so it must be
        // defined here. `vector @ 'NOW'` excludes retracted rows -> retracted nodes are pending.
        let query = format!(
            "has_live_embedding[id] := *{emb_vec_rel}{{ node_id: id, vector @ 'NOW' }}\n?[count(id)] := {pending_nodes_rhs}"
        );
        debug!(target: "cozo-script", ?query);

        let result = self
            .run_script(
                &query,
                Default::default(),
                cozo::ScriptMutability::Immutable,
            )
            .map_err(|e| DbError::Cozo(e.to_string()))?;

        let count = Database::into_usize(result);
        debug!(?count);
        count
    }

    fn count_unembedded_nonfiles(&self, embedding_set: &EmbeddingSet) -> Result<usize, DbError> {
        let nodes = self.count_pending_embeddings(embedding_set)?;
        let files = self.count_unembedded_files(embedding_set)?;
        let count = nodes.checked_sub(files).ok_or_else(|| {
            DbError::QueryExecution(
                "Invariant violated: more unembedded files than unembedded nodes".into(),
            )
        })?;
        Ok(count)
    }

    fn count_unembedded_files(&self, embedding_set: &EmbeddingSet) -> Result<usize, DbError> {
        // Anti-join to find file modules that do NOT have a *live* embedding.
        // Cozo forbids `@ 'NOW'` on a value field inside a negated stored-relation atom, so we
        // first derive `has_live_embedding` (which excludes retracted rows via `vector @ 'NOW'`)
        // and negate that, mirroring `get_rel_with_cursor`. This keeps retracted nodes pending.
        let query = format!(
            r#"
has_live_embedding[id] := *{embed_rel}{{ node_id: id, vector @ 'NOW' }}
unembedded_file_mod[id] := *module{{id @ 'NOW'}}, *file_mod{{owner_id: id @ 'NOW'}},
not has_live_embedding[id]

?[count(id)] := unembedded_file_mod[id]
"#,
            embed_rel = embedding_set.rel_name.to_string().replace('-', "_")
        );
        debug!(target: "cozo-script", ?query);

        let result = self
            .run_script(
                &query,
                Default::default(),
                cozo::ScriptMutability::Immutable,
            )
            .map_err(|e| DbError::Cozo(e.to_string()))?;

        let count = Database::into_usize(result);
        debug!(?count);
        count
    }

    fn is_embedding_set_row_present(&self, embedding_set: &EmbeddingSet) -> Result<bool, DbError> {
        let mut params = BTreeMap::new();
        params.insert(
            "embedding_set_id".into(),
            cozo::DataValue::from(embedding_set.hash_id.into_inner() as i64),
        );

        let get_rel_name_script =
            "?[rel_name] := *embedding_set{id: $embedding_set_id, rel_name @ 'NOW'}";
        let result = self
            .run_script(
                get_rel_name_script,
                params,
                cozo::ScriptMutability::Immutable,
            )
            .map_err(|e| DbError::Cozo(e.to_string()))?;

        let is_present = result
            .rows
            .first()
            .and_then(|row| row.first())
            .map(|v| v.get_str().is_some())
            .unwrap_or(false);
        Ok(is_present)
    }

    fn is_embedding_id_present(&self, embedding_set_id: EmbeddingSetId) -> Result<bool, DbError> {
        let result = self.get_rel_name_by_id(embedding_set_id)?;

        let is_present = result
            .rows
            .first()
            .and_then(|row| row.first())
            .map(|v| v.get_str().is_some())
            .unwrap_or(false);
        Ok(is_present)
    }

    fn get_embedding_rel_name(
        &self,
        embedding_set_id: EmbeddingSetId,
    ) -> Result<EmbRelName, DbError> {
        let result = self.get_rel_name_by_id(embedding_set_id)?;

        result
            .rows
            .first()
            .and_then(|row| row.first())
            .and_then(|v| v.get_str())
            .map(EmbRelName::new_from_str)
            .ok_or(DbError::NotFound)
    }

    fn is_relation_registered(&self, relation_name: &EmbRelName) -> Result<bool, DbError> {
        let rows = self
            .run_script("::relations", BTreeMap::new(), ScriptMutability::Immutable)
            .map_err(|err| DbError::EmbeddingScriptFailure {
                action: "relations_lookup",
                relation: relation_name.clone(),
                details: err.to_string(),
            })?;
        let is_found = rows.rows.iter().any(|row| {
            row.iter().any(|value| {
                value
                    .get_str()
                    .map(|name| name == relation_name.as_ref())
                    .unwrap_or(false)
            })
        });
        Ok(is_found)
    }

    /// Checks if the relation for `embedding_set`, which contains the embedding set metadata for
    /// each embedding that may have been used in the database, is registered.
    ///
    /// To be clear, this is not to check if any given embedding set has been registered, but
    /// rather to check if the relation for the metadata relation itself, called `embedding_set`,
    /// has been registered.
    // TODO: Change this function to match on error, and then if the error is exactly the error  we
    // get when we query a relation that does not exist, return false, or if it returns Ok from the
    // database, then return true, otherwise propogate the error.
    //  - matching on strings is bad
    fn is_embedding_set_registered(&self) -> Result<bool, DbError> {
        let rows = self
            .run_script("::relations", BTreeMap::new(), ScriptMutability::Immutable)
            .map_err(|err| DbError::EmbeddingSetScriptFailure {
                action: "relations_lookup",
                details: err.to_string(),
            })?;
        let is_found = rows.rows.iter().any(|row| {
            row.iter().any(|value| {
                value
                    .get_str()
                    .map(|name| name == "embedding_set")
                    .unwrap_or(false)
            })
        });
        Ok(is_found)
    }

    fn script_pending_nodes_rhs(&self, embedding_set: &EmbeddingSet) -> String {
        let emb_now_rhs = Self::script_embeddable_nodes_now_rhs();
        // Anti-join to find nodes that do NOT have a *live* embedding. The negated
        // `has_live_embedding` rule (defined by the caller, e.g. `count_pending_embeddings`)
        // filters retracted rows via `vector @ 'NOW'`, so retracted nodes become pending again.
        // This indirection is required because cozo rejects `@ 'NOW'` on a value field inside a
        // negated stored-relation atom.
        let script = format!(r#"( {emb_now_rhs} ), not has_live_embedding[id]"#);
        debug!(script_pending_nodes_rhs = ?script);
        script
    }

    fn script_embeddable_nodes_now_rhs() -> &'static str {
        EMBEDDABLE_NODES_NOW.as_str()
    }

    fn script_embeddable_nodes_extended_rhs(&self, embedding_set: &EmbeddingSet) -> String {
        let primary_nodes_rhs = Self::script_embeddable_nodes_now_rhs();
        let emb_vec_rel = embedding_set.rel_name();

        // Build the extended RHS that includes methods via METHOD_NODE_ANCESTOR_RULE
        //
        // The structure:
        // 1. Define inline rules (parent_of, ancestor, is_root_module, embeddable_method)
        // 2. The final expression combines primary_nodes OR embeddable_method, then anti-joins
        //
        // Note: Cozo doesn't support using defined rules in the query RHS directly,
        // so we need to inline the logic. We use the ancestor path inline for methods.
        let script = format!(
            r#"
# Method ancestor rules (defines parent_of for methods)
{method_ancestor_rule}

# Transitive ancestor (combines Contains edges with method parent edges)
ancestor[desc, asc] := parent_of[desc, asc]
ancestor[desc, asc] := parent_of[desc, intermediate], ancestor[intermediate, asc]

# Root module check inline
is_root_module[id] := *module{{id}}, *file_mod{{owner_id: id}}

# Live embeddings only (`vector @ 'NOW'` excludes retracted rows). Negated below.
has_live_embedding[id] := *{emb_vec_rel}{{ node_id: id, vector @ 'NOW' }}

# Extended pending nodes: (primary nodes OR methods reaching root) without a live embedding
(
    ({primary_nodes_rhs})
    or
    (
        *method{{id}},
        ancestor[id, root_id],
        is_root_module[root_id]
    )
),
not has_live_embedding[id]
"#,
            method_ancestor_rule = METHOD_NODE_ANCESTOR_RULE
        );
        debug!(script_embeddable_nodes_extended_rhs = ?script);
        script
    }

    fn count_pending_embeddings_including_methods(
        &self,
        embedding_set: &EmbeddingSet,
    ) -> Result<usize, DbError> {
        // Build a complete script that defines rules and then queries the result
        let primary_nodes_rhs = Self::script_embeddable_nodes_now_rhs();
        let emb_vec_rel = embedding_set.rel_name();

        // This script defines all necessary rules first, then queries the count
        let script = format!(
            r#"
# Method ancestor rules (extends parent_of for methods)
{method_ancestor_rule}

# Standard ancestor rules for Contains edges
parent_of[child, parent] := *syntax_edge{{source_id: parent, target_id: child, relation_kind: "Contains" @ 'NOW'}}

# Transitive ancestor
ancestor[desc, asc] := parent_of[desc, asc]
ancestor[desc, asc] := parent_of[desc, intermediate], ancestor[intermediate, asc]

# Root module check
is_root_module[id] := *module{{id}}, *file_mod{{owner_id: id}}

# Method nodes that can reach root
embeddable_method[id] := *method{{id}}, ancestor[id, root_id], is_root_module[root_id]

# Extended embeddable set: primary nodes OR embeddable methods
embeddable_extended[id] := {primary_nodes_rhs}
embeddable_extended[id] := embeddable_method[id]

# Live embeddings only (`vector @ 'NOW'` excludes retracted rows). Negated below.
has_live_embedding[id] := *{emb_vec_rel}{{ node_id: id, vector @ 'NOW' }}

# Pending extended: embeddable nodes without a live embedding (retracted -> pending again)
pending_extended[id] := embeddable_extended[id], not has_live_embedding[id]

# Query: count pending extended nodes
?[count(id)] := pending_extended[id]
"#,
            method_ancestor_rule = METHOD_NODE_ANCESTOR_RULE
        );

        debug!(target: "cozo-script", script = %script);

        let result = self
            .run_script(
                &script,
                Default::default(),
                cozo::ScriptMutability::Immutable,
            )
            .map_err(|e| DbError::Cozo(e.to_string()))?;

        let count = Database::into_usize(result);
        debug!(count_pending_including_methods = ?count);
        count
    }

    fn script_get_common_nodes(&self) -> Result<String, DbError> {
        let embeddable_nodes_rule = format!(
            "embeddable[id, name, tracking_hash, span] := {}",
            Self::script_embeddable_nodes_now_rhs()
        );
        let script = format!(
            r#"
        {embeddable_nodes_rule}

        ?[id, name, tracking_hash, span] := embeddable[id, name, tracking_hash, span]
        "#
        );
        Ok(script)
    }

    fn get_common_nodes(&self) -> Result<QueryResult, PlokeError> {
        use tracing::debug;

        let script = self.script_get_common_nodes()?;

        debug!(target: "common_nodes", ?script);
        self.run_script(&script, BTreeMap::new(), ScriptMutability::Immutable)
            .map(QueryResult::from)
            .map_err(DbError::from)
            .map_err(PlokeError::from)
    }

    fn count_common_nodes(&self) -> Result<usize, PlokeError> {
        let common_nodes_result = self.get_common_nodes()?;
        info!(target: "cozo-script",
            "{} {}\n{}",
            "Testing Script:".log_step(),
            "get_common_nodes".log_name(),
            format_args!("Running script:\n{}", self.script_get_common_nodes()?)
        );
        let script_get_common_nodes = self.script_get_common_nodes()?;
        let db_result = self
            .run_script(
                &script_get_common_nodes,
                BTreeMap::new(),
                ScriptMutability::Immutable,
            )
            .map_err(DbError::from)?;
        // eprintln!("db_result.rows: {:#?}", db_result.rows);
        Ok(common_nodes_result.rows.len())
    }

    fn get_nodes_ordered_for_set(
        &self,
        nodes: Vec<Uuid>,
        embedding_set: &EmbeddingSet,
    ) -> Result<Vec<EmbeddingData>, PlokeError> {
        if nodes.is_empty() {
            return Ok(Vec::new());
        }

        let embed_rel = embedding_set.rel_name.as_ref().replace('-', "_");
        let has_embedding_rule = NodeType::primary_and_assoc_nodes()
            .iter()
            .map(|ty| {
                format!(
                    r#"
has_embedding[id, name, hash, span] :=
    *{rel}{{id, name, tracking_hash: hash, span @ 'NOW'}},
    *{embed_rel}{{ node_id: id, embedding_set_id: set_id, vector @ 'NOW' }},
    set_id = $embedding_set_id
"#,
                    rel = ty.relation_str(),
                    embed_rel = embed_rel
                )
            })
            .join("\n");

        let script = format!(
            r#"
target_ids[id, ordering] <- $data

# Standard ancestor rules for Contains edges
parent_of[child, parent] := *syntax_edge{{source_id: parent, target_id: child, relation_kind: "Contains" @ 'NOW'}}

# Method ancestor rules: connect methods to their impl/trait owners
{method_ancestor_rule}

# Transitive ancestor (combines Contains edges with method parent edges)
ancestor[desc, asc] := parent_of[desc, asc]
ancestor[desc, asc] := parent_of[desc, intermediate], ancestor[intermediate, asc]

{has_embedding_rule}

batch[id, name, file_path, file_hash, hash, span, namespace, ordering] :=
    has_embedding[id, name, hash, span],
    ancestor[id, mod_id],
    *module{{id: mod_id, tracking_hash: file_hash @ 'NOW'}},
    *file_mod {{ owner_id: mod_id, file_path, namespace @ 'NOW'}},
    target_ids[id, ordering]

?[id, name, file_path, file_hash, hash, span, namespace, ordering] :=
    batch[id, name, file_path, file_hash, hash, span, namespace, ordering]
:sort ordering
"#,
            method_ancestor_rule = METHOD_NODE_ANCESTOR_RULE,
            has_embedding_rule = has_embedding_rule
        );

        debug!(target: "cozo-script", ordered_nodes_script = %script);
        let ids_data: Vec<DataValue> = nodes
            .into_iter()
            .enumerate()
            .map(|(i, id)| {
                DataValue::List(vec![
                    DataValue::Uuid(UuidWrapper(id)),
                    DataValue::from(i as i64),
                ])
            })
            .collect();

        let mut params = BTreeMap::new();
        params.insert("data".into(), DataValue::List(ids_data));
        params.insert(
            "embedding_set_id".into(),
            DataValue::from(embedding_set.hash_id().into_inner() as i64),
        );

        let query_result = self
            .run_script(&script, params, ScriptMutability::Immutable)
            .map(QueryResult::from)
            .map_err(DbError::from)
            .map_err(PlokeError::from)?;
        let query_count = query_result.rows.len();
        let query_headers = &query_result.headers;
        debug!(?query_headers);
        debug!(%query_count);

        query_result.to_embedding_nodes()
    }
    // ANCHOR_END: get_nodes_ordered_for_set_primary_nodes

    fn get_rel_with_cursor(
        &self,
        node_type: NodeType,
        limit: usize,
        cursor: Uuid,
        embedding_set: &EmbeddingSet,
    ) -> Result<TypedEmbedData, PlokeError> {
        let node_relation_name = node_type.relation_str();
        let embed_rel = embedding_set.rel_name.as_ref().replace('-', "_");

        // IMPORTANT (Validity-coercion hardening): every temporal stored-relation read goes
        // through a derived `live_*` rule that binds a value column under `@ 'NOW'` and projects
        // ONLY non-`Validity` columns. The `batch` join then operates exclusively on derived
        // relations (no `at` column in scope), so cozo's planner cannot route a `Validity` key
        // into a `Uuid` output slot regardless of join order.
        //
        // `content_key` is intentionally NOT part of this join. Carrying it here required either a
        // `content_key = null` default for nodes without a key or a `content_key @ 'NOW'` value
        // bind unioned with the rest; over snapshot history with retracted rows cozo coerced a
        // `Validity` into the `content_key` output column (the live `p1-contentkey-gate` panic
        // `Expected Uuid, found Validity { retracted: true }`). Content keys are fetched in a
        // separate, simple single-relation query below and merged in Rust.
        let script = format!(
            r#"
{ancestor_rules}
{method_ancestor_rule}

    live_module[id, mod_hash] := *module {{ id, tracking_hash: mod_hash @ 'NOW' }}
    live_file_mod[owner_id, file_path, namespace] := *file_mod {{ owner_id, file_path, namespace @ 'NOW' }}
    is_root_module[id] := live_module[id, _], live_file_mod[id, _, _]

    has_embedding[id] := *{embed_rel} {{
            node_id: id,
            embedding_set_id: set_id,
            vector @ 'NOW'
        }},
        set_id = $embedding_set_id

    needs_embedding[id, name, hash, span] := *{node_relation_name} {{
            name,
            tracking_hash: hash,
            span,
            id @ 'NOW'
        }},
        not has_embedding[id]

    batch[id, name, file_path, file_hash, hash, span, namespace, string_id] :=
        needs_embedding[id, name, hash, span],
        ancestor[id, mod_id],
        is_root_module[mod_id],
        live_module[mod_id, file_hash],
        live_file_mod[mod_id, file_path, namespace],
        to_string(id) > to_string($cursor),
        string_id = to_string(id)

    ?[id, name, file_path, file_hash, hash, span, namespace, string_id] :=
        batch[id, name, file_path, file_hash, hash, span, namespace, string_id]
        :sort string_id
        :limit $limit
     "#,
            ancestor_rules = ANCESTOR_RULES_NOW,
            method_ancestor_rule = METHOD_NODE_ANCESTOR_RULE,
            node_relation_name = node_relation_name,
            embed_rel = embed_rel,
        );

        let mut params = BTreeMap::new();
        params.insert("limit".into(), DataValue::from(limit as i64));
        params.insert("cursor".into(), DataValue::Uuid(UuidWrapper(cursor)));
        params.insert(
            "embedding_set_id".into(),
            DataValue::from(embedding_set.hash_id().into_inner() as i64),
        );

        tracing::debug!(
            target: "cozo-script",
            ?cursor,
            limit,
            rel = %node_relation_name,
            embed_rel = %embed_rel,
            script = %script
        );
        let query_result = self
            .run_script(&script, params, cozo::ScriptMutability::Immutable)
            .inspect_err(|e| tracing::error!("{e}"))
            .map_err(|e| DbError::Cozo(e.to_string()))?;
        let count_less_flat = query_result.rows.len();
        let cols = query_result.headers.len();
        tracing::debug!(
            target: "ploke-db::get_rel_with_cursor",
            rel = %node_relation_name,
            rows = count_less_flat,
            cols = cols,
        );
        let mut v = QueryResult::from(query_result).to_embedding_nodes()?;
        v.truncate(limit.min(count_less_flat));

        // Attach content keys via a separate, simple single-relation query (no joins / null
        // defaults / negation), then merge in Rust. This keeps content-key reuse working without
        // exposing the join above to the `content_key` Validity-coercion described in the comment.
        // A missing `node_content_key` relation is a real schema-drift error and is propagated
        // (the restore/dense-seed path ensures the relation before reindex; see
        // `ensure_node_content_key_relation`).
        if !v.is_empty() {
            let ck_result = self
                .run_script(
                    "?[node_id, content_key] := *node_content_key { node_id, content_key @ 'NOW' }",
                    BTreeMap::new(),
                    cozo::ScriptMutability::Immutable,
                )
                .map_err(|e| DbError::Cozo(e.to_string()))?;
            let mut content_keys: std::collections::HashMap<Uuid, Uuid> =
                std::collections::HashMap::with_capacity(ck_result.rows.len());
            for row in &ck_result.rows {
                if let (Some(DataValue::Uuid(UuidWrapper(node_id))), Some(DataValue::Uuid(UuidWrapper(ck)))) =
                    (row.first(), row.get(1))
                {
                    content_keys.insert(*node_id, *ck);
                }
            }
            for emb in v.iter_mut() {
                emb.content_key = content_keys.get(&emb.id).copied().map(ContentKey);
            }
        }

        tracing::debug!(
            target: "ploke-db::get_rel_with_cursor",
            rel = %node_relation_name,
            returned = v.len(),
            limit,
            cursor = %cursor
        );
        Ok(TypedEmbedData { v, ty: node_type })
    }
    // ANCHOR_END: get_rel_with_cursor_primary_nodes

    fn update_embeddings_batch(
        &self,
        updates: Vec<(Uuid, Vec<f64>)>,
        embedding_set: &EmbeddingSet,
    ) -> Result<(), DbError> {
        if updates.is_empty() {
            return Ok(());
        }

        // Convert updates into cozo-friendly values after validation.
        let mut updates_data = Vec::with_capacity(updates.len());
        for (node_id, vector) in updates {
            let vector = embedding_set.new_vector_with_node(node_id, vector);
            vector.validate_embedding_vec()?;
            updates_data.push(vector.into_cozo_datavalue());
        }

        let params = BTreeMap::from([("updates".to_string(), DataValue::List(updates_data))]);
        let script = embedding_set.script_put_vector_with_param_batch();

        self.run_script(&script, params, ScriptMutability::Mutable)
            .map_err(DbError::from)?;

        Ok(())
    }

    fn get_unembed_rel(
        &self,
        node_type: NodeType,
        limit: usize,
        cursor: usize,
        embedding_set: EmbeddingSet,
    ) -> Result<TypedEmbedData, PlokeError> {
        let node_relation_name = node_type.relation_str();
        let embed_rel = embedding_set.vector_relation_name();
        let script = format!(
            r#"
    parent_of[child, parent] := *syntax_edge{{ source_id: parent, target_id: child, relation_kind: "Contains" @ 'NOW' }}
    {method_ancestor_rule}

    ancestor[desc, asc] := parent_of[desc, asc]
    ancestor[desc, asc] := parent_of[desc, intermediate], ancestor[intermediate, asc]

    has_live_embedding[id] := *{embed_rel} {{ node_id: id, vector @ 'NOW' }}

    needs_embedding[id, name, hash, span] := *{node_relation_name} {{
            id,
            name,
            tracking_hash: hash,
            span,
         }}, not has_live_embedding[id]

    is_root_module[id] := *module{{ id }}, *file_mod {{owner_id: id}}

    batch[id, name, file_path, file_hash, hash, span, namespace] :=
        needs_embedding[id, name, hash, span],
        ancestor[id, mod_id],
        is_root_module[mod_id],
        *module{{ id: mod_id, tracking_hash: file_hash }},
        *file_mod {{  owner_id: mod_id, file_path, namespace  }},

    ?[id, name, file_path, file_hash, hash, span, namespace] :=
        batch[id, name, file_path, file_hash, hash, span, namespace]
        :sort id
        :limit $limit
     "#,
            method_ancestor_rule = METHOD_NODE_ANCESTOR_RULE
        );

        // Create parameters map
        let mut params = BTreeMap::new();
        params.insert("limit".into(), DataValue::from(limit as i64));
        params.insert("cursor".into(), DataValue::from(cursor as i64));

        let query_result = self
            .run_script(&script, params, cozo::ScriptMutability::Immutable)
            .map_err(|e| DbError::Cozo(e.to_string()))?;
        let count_more_flat = query_result.rows.iter().flatten().count();
        let count_less_flat = query_result.rows.len();
        tracing::info!("== more_flat: {count_more_flat} | less_flat: {count_less_flat} ==");
        let more_flat_row = query_result.rows.iter().flatten().next();
        let less_flat_row = query_result.rows.first();
        tracing::info!("== \nmore_flat: {more_flat_row:?}\nless_flat: {less_flat_row:?}\n ==");
        let mut v = QueryResult::from(query_result).to_embedding_nodes()?;
        v.truncate(limit.min(count_less_flat));
        let ty_embed = TypedEmbedData { v, ty: node_type };
        Ok(ty_embed)
    }

    fn ensure_default_relation_set(&self) -> Result<(), PlokeError> {
        let embedding_set = EmbeddingSet::default();

        // Check that the relation "embedding_set" is registered
        if !self.is_embedding_set_registered()? {
            self.create_embedding_set_relation()?;
        }

        // Check that the given relation for the spectific "embedding_set" relation has already
        // been "put" into the database
        if !self.is_embedding_set_row_present(&embedding_set)? {
            self.put_embedding_set(&embedding_set)?;
            tracing::info!("{}: put default embedding set", "Db".log_step());
        }

        // Check that the given relation already has a specific relation_name in the database.
        let vector_rel_name = embedding_set.vector_relation_name();
        if !self.is_relation_registered(&vector_rel_name)? {
            EmbeddingVector::script_create_from_set(&embedding_set);
        }
        Ok(())
    }

    fn replace_embedding_set_relation(
        &self,
        embedding_set: EmbeddingSet,
    ) -> Result<(), PlokeError> {
        let replace_rel_script = EmbeddingSet::script_replace();
        let relation_name = EmbeddingSet::embedding_set_relation_name();
        let db_result = self
            .run_script(
                replace_rel_script,
                BTreeMap::new(),
                ScriptMutability::Mutable,
            )
            .map_err(DbError::from)?;
        Ok(())
    }

    fn create_embedding_set_relation(&self) -> Result<(), PlokeError> {
        let create_rel_script = EmbeddingSet::script_create();
        let db_result = self
            .run_script(
                create_rel_script,
                BTreeMap::new(),
                ScriptMutability::Mutable,
            )
            .map_err(DbError::from)?;
        Ok(())
    }
    fn put_embedding_set(&self, embedding_set: &EmbeddingSet) -> Result<(), PlokeError> {
        let script_put = embedding_set.script_put();
        let db_result = self
            .run_script(&script_put, BTreeMap::new(), ScriptMutability::Mutable)
            .map_err(DbError::from)?;
        // tracing::info!(put_embedding_set = ?db_result.rows);
        Ok(())
    }

    fn is_hnsw_relation_registered(&self, relation_name: &HnswRelName) -> Result<bool, DbError> {
        let rows = self
            .run_script(
                "::hnsw relations",
                BTreeMap::new(),
                ScriptMutability::Immutable,
            )
            .map_err(|err| DbError::HnswEmbeddingScriptFailure {
                action: "hnsw relations lookup",
                relation: relation_name.clone(),
                details: err.to_string(),
            })?;
        let is_found = rows.rows.iter().any(|row| {
            row.iter().any(|value| {
                value
                    .get_str()
                    .map(|name| name == relation_name.as_ref())
                    .unwrap_or(false)
            })
        });
        Ok(is_found)
    }

    fn create_vector_embedding_relation(
        &self,
        embedding_set: &EmbeddingSet,
    ) -> Result<(), DbError> {
        let script_create_vector_rel = EmbeddingVector::script_create_from_set(embedding_set);
        self.run_script(
            &script_create_vector_rel,
            BTreeMap::new(),
            ScriptMutability::Mutable,
        )
        .map_err(DbError::from)?;
        Ok(())
    }

    fn ensure_vector_embedding_relation(
        &self,
        embedding_set: &EmbeddingSet,
    ) -> Result<(), DbError> {
        // Check that the relation "embedding_set" is registered
        if !self.is_vector_embedding_registered(embedding_set)? {
            self.create_vector_embedding_relation(embedding_set)?;
        }
        Ok(())
    }

    #[instrument(skip(self), fields(embedding_set, ret, count))]
    fn is_vector_embedding_registered(
        &self,
        embedding_set: &EmbeddingSet,
    ) -> Result<bool, DbError> {
        let set_id = embedding_set.hash_id().into_inner() as i64;
        let rel_name = embedding_set.rel_name();
        let get_rel_name_script =
            format!("?[count( node_id)] := *{rel_name}{{ node_id, vector @ 'NOW'}}");
        let result = self
            .run_script(
                &get_rel_name_script,
                BTreeMap::new(),
                cozo::ScriptMutability::Immutable,
            )
            .map_err(|e| DbError::Cozo(e.to_string()));

        let expected_err_msg = format!(r#"Cannot find requested stored relation '{rel_name}'"#);
        match result {
            Ok(count) => Ok(true),
            Err(e) if e == DbError::Cozo(expected_err_msg) => Ok(false),
            Err(e) => Err(DbError::from(e)),
        }
        //
        // Ok(is_present)
    }

    fn setup_multi_embedding(&self) -> Result<(), ploke_error::Error> {
        // Ensure the embedding-set relation exists (idempotent).
        self.ensure_embedding_set_relation()?;

        tracing::info!(
            "{}: New multi_embedding relations created in the database
(both embedding_set and default embeddings vector for sentence-transformers)",
            "Setup"
        );

        // Always ensure the default local embedding set exists for backwards compatibility.
        tracing::info!("{}: put default embedding set", "Db".log_step());
        let default_set = EmbeddingSet::new(
            EmbeddingProviderSlug::new_from_str("local"),
            EmbeddingModelId::new_from_str("sentence-transformers/all-MiniLM-L6-v2"),
            EmbeddingShape::new_dims_default(384),
        );

        self.put_embedding_set(&default_set)?;

        tracing::info!("{}: create default vector embedding relation", "Db");

        self.ensure_vector_embedding_relation(&default_set)?;
        Ok(())
    }

    fn get_rel_name_by_id(&self, embedding_set_id: EmbeddingSetId) -> Result<NamedRows, DbError> {
        let params = BTreeMap::from([(
            "embedding_set_name".into(),
            cozo::DataValue::from(embedding_set_id.into_inner() as i64),
        )]);

        let get_rel_name_script = format!(
            "?[rel_name] := *{embedding_set_rel}{{id: $embedding_set_name, rel_name @ 'NOW'}}",
            embedding_set_rel = EmbeddingSet::RELATION_NAME
        );
        let result = self
            .run_script(
                &get_rel_name_script,
                params,
                cozo::ScriptMutability::Immutable,
            )
            .map_err(|e| DbError::Cozo(e.to_string()))?;
        Ok(result)
    }
    fn ensure_embedding_set_relation(&self) -> Result<(), PlokeError> {
        // Check that the relation "embedding_set" is registered
        if !self.is_embedding_set_registered()? {
            return self.create_embedding_set_relation();
        }
        Ok(())
    }

    fn count_complete_embeddings(&self, embedding_set: &EmbeddingSet) -> Result<usize, DbError> {
        let pending_nodes_rhs = self.script_complete_nodes_rhs(embedding_set);

        let query = format!("?[count(id)] := {}", pending_nodes_rhs);
        debug!(target: "cozo-script", ?query);

        let result = self
            .run_script(
                &query,
                Default::default(),
                cozo::ScriptMutability::Immutable,
            )
            .map_err(|e| DbError::Cozo(e.to_string()))?;

        let count = Database::into_usize(result);
        debug!(?count);
        count
    }

    fn script_complete_nodes_rhs(&self, embedding_set: &EmbeddingSet) -> String {
        let rel_name = &embedding_set.rel_name;
        let emb_now_rhs = Self::script_embeddable_nodes_now_rhs();
        let emb_vec_rel = embedding_set.rel_name();
        let script =
            format!(r#"( {emb_now_rhs} ), *{emb_vec_rel} {{node_id: id, vector @ 'NOW'}}"#);
        debug!(script_complete_nodes_rhs = ?script);
        script
    }

    fn set_embeddings_rule(&self, embedding_set: &EmbeddingSet) -> String {
        let rel_name = embedding_set.rel_name();
        let set_id = embedding_set.hash_id().into_inner() as i64;
        format!(
            "*{rel_name}{{embedding_set_id, node_id, vector @ 'NOW'}},
    embedding_set_id = {set_id}"
        )
    }

    fn count_embeddings_for_set(&self, embedding_set: &EmbeddingSet) -> Result<usize, DbError> {
        let rel_name = embedding_set.rel_name();
        let set_id = embedding_set.hash_id().into_inner() as i64;
        let embedding_rule_head = "embeddings[node_id, embedding_set_id, vector]";
        let set_embeddings_rule = format!(
            "{embedding_rule_head} :=
                *{rel_name}{{
                    node_id,
                    embedding_set_id,
                    vector @ 'NOW'
                }},
                embedding_set_id == {set_id}"
        );
        let query = format!(
            r#"
        {set_embeddings_rule}

        ?[count(node_id)] := {embedding_rule_head}"#
        );
        //         let query = format!(
        //             "
        // ?[count(node_id)] :=
        //     *{rel_name}{{embedding_set_id, node_id, vector @ 'NOW'}},
        //     embedding_set_id == {set_id}
        // "
        //         );
        info!(target: "cozo-script", %query);

        let result = self
            .run_script(
                &query,
                Default::default(),
                cozo::ScriptMutability::Immutable,
            )
            .map_err(|e| DbError::Cozo(e.to_string()))?;

        let count = Database::into_usize(result);
        debug!(?count);
        count
    }

    // fn get_node_info<T: From<NamedRows>>(&self, rel_name: &str) -> Result<T, DbError> {
    //     let script = format!("::columns {rel_name}");
    //     let result = self.run_script(&script, BTreeMap::new(), ScriptMutability::Immutable)?;
    //     let first_row = result.into_iter().next().ok_or(DbError::NotFound)?;
    //
    //     // starting with the query to eventally look like:
    //     // ?[field_one, field_two, <more>] := *rel_name { field_one, field_two, <more> }
    //     //
    //     // Where
    //     //  `fields` will be: field_one, field_two, <more>
    //     let mut fields: Vec<&str> = Vec::new();
    //     for cell in first_row {
    //         // TODO: add better error type with call site info + contextual info (which relation,
    //         // which column index + name is causing error)
    //         let rel_field = cell.get_str().ok_or(DbError::NotFound)?;
    //         fields.push(rel_field);
    //     }
    //     let fields_string = fields.join(", ");
    //     let script_info = format!("?[{fields_string}] := *{rel_name} {{ {fields_string} }}");
    //     let result = self.run_script(&script, BTreeMap::new(), ScriptMutability::Immutable)?;
    // }
}

/// Trait used to extend the database with embeddings-aware methods
impl EmbeddingExt for Database {
    fn count_complete_embeddings(&self, embedding_set: &EmbeddingSet) -> Result<usize, DbError> {
        self.deref().count_complete_embeddings(embedding_set)
    }

    fn count_embeddings_for_set(&self, embedding_set: &EmbeddingSet) -> Result<usize, DbError> {
        self.deref().count_embeddings_for_set(embedding_set)
    }

    fn count_pending_embeddings(&self, embedding_set_id: &EmbeddingSet) -> Result<usize, DbError> {
        self.deref().count_pending_embeddings(embedding_set_id)
    }

    fn count_unembedded_files(&self, embedding_set_id: &EmbeddingSet) -> Result<usize, DbError> {
        self.deref().count_unembedded_files(embedding_set_id)
    }

    fn count_unembedded_nonfiles(&self, embedding_set_id: &EmbeddingSet) -> Result<usize, DbError> {
        self.deref().count_unembedded_nonfiles(embedding_set_id)
    }

    fn create_embedding_set_relation(&self) -> Result<(), PlokeError> {
        self.deref().create_embedding_set_relation()
    }

    fn create_vector_embedding_relation(
        &self,
        embedding_set: &EmbeddingSet,
    ) -> Result<(), DbError> {
        self.deref().create_vector_embedding_relation(embedding_set)
    }

    fn ensure_default_relation_set(&self) -> Result<(), PlokeError> {
        self.deref().ensure_default_relation_set()
    }

    fn ensure_embedding_set_relation(&self) -> Result<(), PlokeError> {
        self.deref().ensure_embedding_set_relation()
    }

    fn ensure_vector_embedding_relation(
        &self,
        embedding_set: &EmbeddingSet,
    ) -> Result<(), DbError> {
        self.deref().ensure_vector_embedding_relation(embedding_set)
    }

    fn get_common_nodes(&self) -> Result<QueryResult, PlokeError> {
        self.deref().get_common_nodes()
    }

    fn get_embedding_rel_name(
        &self,
        embedding_set_id: EmbeddingSetId,
    ) -> Result<EmbRelName, DbError> {
        self.deref().get_embedding_rel_name(embedding_set_id)
    }

    fn get_nodes_ordered_for_set(
        &self,
        nodes: Vec<Uuid>,
        embedding_set: &EmbeddingSet,
    ) -> Result<Vec<EmbeddingData>, PlokeError> {
        self.deref().get_nodes_ordered_for_set(nodes, embedding_set)
    }

    fn get_rel_name_by_id(&self, embedding_set_id: EmbeddingSetId) -> Result<NamedRows, DbError> {
        self.deref().get_rel_name_by_id(embedding_set_id)
    }

    fn get_rel_with_cursor(
        &self,
        node_type: NodeType,
        limit: usize,
        cursor: Uuid,
        embedding_set: &EmbeddingSet,
    ) -> Result<TypedEmbedData, PlokeError> {
        self.deref()
            .get_rel_with_cursor(node_type, limit, cursor, embedding_set)
    }

    fn get_unembed_rel(
        &self,
        node_type: NodeType,
        limit: usize,
        cursor: usize,
        embedding_set: EmbeddingSet,
    ) -> Result<TypedEmbedData, PlokeError> {
        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let active_embedding_set = self.with_active_set(|set| set.clone())?;
        self.deref()
            .get_unembed_rel(node_type, limit, cursor, active_embedding_set)
    }

    fn is_embedding_id_present(&self, embedding_set_id: EmbeddingSetId) -> Result<bool, DbError> {
        self.deref().is_embedding_id_present(embedding_set_id)
    }

    fn is_embedding_set_row_present(
        &self,
        embedding_set_id: &EmbeddingSet,
    ) -> Result<bool, DbError> {
        self.deref().is_embedding_set_row_present(embedding_set_id)
    }

    fn is_embedding_set_registered(&self) -> Result<bool, DbError> {
        self.deref().is_embedding_set_registered()
    }

    fn is_hnsw_relation_registered(&self, relation_name: &HnswRelName) -> Result<bool, DbError> {
        self.deref().is_hnsw_relation_registered(relation_name)
    }

    fn is_relation_registered(&self, relation_name: &EmbRelName) -> Result<bool, DbError> {
        self.deref().is_relation_registered(relation_name)
    }

    fn is_vector_embedding_registered(
        &self,
        embedding_set: &EmbeddingSet,
    ) -> Result<bool, DbError> {
        self.deref().is_vector_embedding_registered(embedding_set)
    }

    fn put_embedding_set(&self, embedding_set: &EmbeddingSet) -> Result<(), PlokeError> {
        self.deref().put_embedding_set(embedding_set)
    }

    fn replace_embedding_set_relation(
        &self,
        embedding_set: EmbeddingSet,
    ) -> Result<(), PlokeError> {
        self.deref().replace_embedding_set_relation(embedding_set)
    }

    fn script_complete_nodes_rhs(&self, embedding_set: &EmbeddingSet) -> String {
        self.deref().script_complete_nodes_rhs(embedding_set)
    }

    fn script_embeddable_nodes_now_rhs() -> &'static str {
        // WARNING: This is not really good practice, and is just copied from the above
        // implementation for cozo::Db.
        // Revisit this once we are ready to do a better refactor for wrapper databases
        EMBEDDABLE_NODES_NOW.as_str()
    }

    fn script_get_common_nodes(&self) -> Result<String, DbError> {
        self.deref().script_get_common_nodes()
    }

    fn script_pending_nodes_rhs(&self, embedding_set: &EmbeddingSet) -> String {
        self.deref().script_pending_nodes_rhs(embedding_set)
    }

    fn script_embeddable_nodes_extended_rhs(&self, embedding_set: &EmbeddingSet) -> String {
        self.deref()
            .script_embeddable_nodes_extended_rhs(embedding_set)
    }

    fn count_pending_embeddings_including_methods(
        &self,
        embedding_set: &EmbeddingSet,
    ) -> Result<usize, DbError> {
        self.deref()
            .count_pending_embeddings_including_methods(embedding_set)
    }

    fn set_embeddings_rule(&self, embedding_set: &EmbeddingSet) -> String {
        todo!()
    }

    fn setup_multi_embedding(&self) -> Result<(), ploke_error::Error> {
        self.deref().setup_multi_embedding()?;
        Ok(())
    }

    // TODO: After we get this to work, try removing the async (I don't know if it really wins us
    // anything here)
    fn update_embeddings_batch(
        &self,
        updates: Vec<(Uuid, Vec<f64>)>,
        embedding_set: &EmbeddingSet,
    ) -> Result<(), DbError> {
        self.deref().update_embeddings_batch(updates, embedding_set)
    }

    fn count_common_nodes(&self) -> Result<usize, PlokeError> {
        self.deref().count_common_nodes()
    }

    // fn get_node_info(&self) -> Result<QueryResult, DbError> {
    //     todo!()
    // }
}

pub fn into_usize(named_rows: QueryResult) -> Result<usize, DbError> {
    named_rows
        .rows
        .first()
        .and_then(|row| row.first())
        .and_then(|v| v.get_int())
        .inspect(|v| tracing::info!("the value in first row, first cell is: {:?}", v))
        .map(|n| n as usize)
        .ok_or(DbError::NotFound)
}

/// Test helper to print all the relations found in the database.
///
/// Useful when you don't find the expected relation in the database, or to help manually inspect
/// to just poke around and get more familiar with database structure.
pub fn print_all_relations(db: &cozo::Db<cozo::MemStorage>) -> Result<(), DbError> {
    let rows = db
        .run_script("::relations", BTreeMap::new(), ScriptMutability::Immutable)
        .map_err(DbError::from)?;
    for row in rows.rows.iter() {
        for value in row.iter() {
            let found_relation = value.get_str().unwrap_or("non-string row");
            println!("{found_relation}");
        }
    }
    Ok(())
}

pub async fn load_db(db: &Database, crate_name: String) -> Result<(), ploke_error::Error> {
    let mut default_dir = dirs::config_local_dir().ok_or_else(|| {
        let err_msg = "Could not locate default config directory on system";
        let e =
            ploke_error::Error::Fatal(ploke_error::FatalError::DefaultConfigDir { msg: err_msg });
        e
    })?;
    default_dir.push("ploke/data");
    let valid_file = match find_file_by_prefix(default_dir.as_path(), &crate_name).await {
        Ok(Some(path_buf)) => Ok(path_buf),
        Ok(None) => {
            let err_msg = "No backup file detected at default configuration location";
            let error = ploke_error::WarningError::PlokeDb(err_msg.to_string());
            Err(error)
        }
        Err(e) => {
            // TODO: Improve this error message
            error!("Failed to load file: {}", e);
            let err_msg = "Could not find saved file, io error";
            Err(ploke_error::FatalError::DefaultConfigDir { msg: err_msg })?
        }
    }?;

    // // need to drop hnsw indices before loading backup
    // db.clear_hnsw_idx().await?;

    db.import_backup_with_embeddings(&valid_file)
        .map_err(crate::DbError::from)
        .map_err(ploke_error::Error::from)?;
    let selection = db
        .restore_embedding_set(&crate_name)
        .map_err(crate::DbError::from)?;
    if let Some((set, reason)) = selection {
        tracing::info!(
            "Restored embedding set {:?} via {:?}",
            set.rel_name(),
            reason
        );
        crate::create_index_for_set(db, &set)?;
    } else {
        return Err(ploke_error::WarningError::PlokeDb(
            "No populated embedding set found after restore".to_string(),
        )
        .into());
    }

    // get count for sanity and user feedback
    match db.count_relations().await {
        Ok(count) if count > 0 => {
            {
                let script = format!(
                    "?[root_path] := *crate_context {{name: crate_name, root_path @ 'NOW' }}, crate_name = \"{crate_name}\""
                );
                let db_res = db.raw_query(&script)?;
                let crate_root_path = db_res
                    .rows
                    .first()
                    .and_then(|c| c.first())
                    .ok_or_else(|| {
                        let msg = "Incorrect retrieval of crate context, no first row/column";
                        error!(msg);
                        ploke_error::Error::Warning(ploke_error::WarningError::PlokeDb(
                            msg.to_string(),
                        ))
                    })
                    .map(|v| v.get_str().expect("Crate must always be a string"))?;
                // crate_root_path is expected to be absolute from DB context; use directly
                let root_path = std::path::PathBuf::from(crate_root_path);
                let crate_focus = Some(root_path.clone());
                // Also update IoManager roots for IO-level enforcement
                debug!(load_db_crate_focus = ?root_path);
            }
            Ok(())
        }
        Ok(_count) => Ok(()),
        Err(e) => Err(e),
    }?;

    pub async fn find_file_by_prefix(
        dir: impl AsRef<std::path::Path>,
        prefix: &str,
    ) -> std::io::Result<Option<std::path::PathBuf>> {
        let mut entries = fs::read_dir(dir).await?;
        while let Some(entry) = entries.next_entry().await? {
            let name = entry.file_name();
            if let Some(name_str) = name.to_str() {
                tracing::debug!(
                    "
checking file to load:                  | {name_str}
name_str.starts_with(prefix):           | {}
name_str.len() == prefix.len() + 1 + 36 | {}
",
                    name_str.starts_with(prefix),
                    name_str.len() == prefix.len() + 1 + 36
                );
                if name_str.starts_with(prefix) && name_str.len() == prefix.len() + 1 + 36 {
                    tracing::debug!("passes checks: {}", name_str);
                    // fixture_tracking_hash_aa1d3812-abb4-5d05-a69f-fe80aa856e3d
                    // prefix + '_' + 36-char UUID
                    return Ok(Some(entry.path()));
                }
            }
        }
        Ok(None)
    }
    Ok(())
}

#[cfg(test)]
pub(crate) use tests::TEST_DB_IMMUTABLE;
#[cfg(test)]
pub(crate) use tests::load_registered_fixture_nodes_local_embeddings;

#[cfg(test)]
mod tests {
    use lazy_static::lazy_static;
    use std::collections::BTreeMap;
    use std::path::Path;
    use syn_parser::utils::LogStyle;

    use super::*;
    use cozo::{MemStorage, ScriptMutability};
    use ploke_core::embeddings::{
        EmbeddingModelId, EmbeddingProviderSlug, EmbeddingSet, EmbeddingShape,
    };
    use ploke_test_utils::FIXTURE_NODES_LOCAL_EMBEDDINGS;
    use tracing::Level;

    use crate::{
        Database,
        multi_embedding::{
            db_ext::EmbeddingExt,
            hnsw_ext::HnswExt,
            schema::{EmbeddingSetExt, EmbeddingVector},
        },
    };

    const EXPECTED_FIXTURE_NODES_COMMON_NODE_COUNT: usize = 152;
    const EXPECTED_FIXTURE_NODES_UNEMBEDDED_FILE_COUNT: usize = 10;
    const EXPECTED_FIXTURE_NODES_UNEMBEDDED_NONFILE_COUNT: usize =
        EXPECTED_FIXTURE_NODES_COMMON_NODE_COUNT - EXPECTED_FIXTURE_NODES_UNEMBEDDED_FILE_COUNT;

    lazy_static! {
        /// Convenience/speed struct for a test db that can be used in tests that do not require
        /// mutable access to the underlying database.
        ///
        /// This helps speed up testing a bit, since we don't need to re-parse the target fixture
        /// each time for tests that only need immutable access anyways.
        ///
        /// Note that cozo::Db implements Arc::clone under the hood, so cloning this static ref is
        /// cheap.
        pub static ref TEST_DB_IMMUTABLE: cozo::Db<cozo::MemStorage> =
            ploke_test_utils::setup_db_full_multi_embedding("fixture_nodes")
                .expect("database must be set up correctly");
    }

    /// Load the registered local-embedding backup fixture directly from the repo so these
    /// tests do not depend on whichever `fixture_nodes_*` backup happens to exist in the config
    /// dir.
    pub(crate) fn load_registered_fixture_nodes_local_embeddings(
        db: &Database,
    ) -> Result<(), PlokeError> {
        let fixture_path = FIXTURE_NODES_LOCAL_EMBEDDINGS.checked_path()?.into_path();
        import_fixture_with_embeddings(db, &fixture_path, "fixture_nodes")
    }

    fn import_fixture_with_embeddings(
        db: &Database,
        fixture_path: &Path,
        embedding_set_key: &str,
    ) -> Result<(), PlokeError> {
        db.import_plain_fixture_backup_with_embeddings(fixture_path)
            .map_err(crate::DbError::from)
            .map_err(PlokeError::from)?;
        let selection = db
            .restore_embedding_set(embedding_set_key)
            .map_err(crate::DbError::from)?;
        if let Some((set, reason)) = selection {
            tracing::info!(
                "Restored embedding set {:?} via {:?}",
                set.rel_name(),
                reason
            );
            crate::create_index_for_set(db, &set)?;
            Ok(())
        } else {
            Err(ploke_error::WarningError::PlokeDb(
                "No populated embedding set found after restore".to_string(),
            )
            .into())
        }
    }

    /// Helper macro to reduce boilderplate for printing logging statements when printing
    /// cozoscript in tests, see `run_script!` macro.
    #[macro_export]
    macro_rules! log_script {
        ($label:expr, $name:expr, $script:expr) => {
            info!(
                target: "cozo-script",
                step = %$label.log_step(),
                name = %$name.log_name(),
                script = %$script.log_magenta()
            );
        };
    }

    /// Arguments:
    /// $db:expr, $mutability:expr, $label:expr, $name:expr, $script:expr
    ///
    /// Example usage:
    /// ```
    /// let empty_db = cozo::Db::new(cozo::MemStorage::default()).map_err(DbError::from)?;
    /// empty_db.initialize().map_err(DbError::from)?;
    ///
    /// let create_rel_script = r#"
    ///     :create example_relation { field_one: Int, field_two: String }
    /// "#;
    ///
    /// // run_script! uses log_script! to log the tracing call
    /// let db_result = run_script!(empty_db, cozo::ScriptMutability::Mutable, "Testing Script:", "create
    /// example_relation relation", create_rel_script)?;.
    /// ```
    #[macro_export]
    macro_rules! run_script {
        ($db:expr, $mutability:expr, $label:expr, $name:expr, $script:expr) => {{
            let script = $script;
            log_script!($label, $name, script);
            $db.run_script(script, BTreeMap::new(), $mutability)
                .map_err(DbError::from)
        }};
    }

    #[macro_export]
    macro_rules! run_script_params {
        ($db:expr, $mutability:expr, $label:expr, $name:expr, $script:expr, $params:expr) => {{
            let script = $script;
            log_script!($label, $name, script);
            $db.run_script(script, $params, $mutability)
                .map_err(DbError::from)
        }};
    }

    async fn print_embedding_info(
        db: &Database,
        embedding_set: &EmbeddingSet,
    ) -> Result<(), PlokeError> {
        let vector_rel = embedding_set.vector_relation_name();
        let hnsw_rel = embedding_set.hnsw_rel_name();
        info!("count rels = {:?}", db.count_relations().await);
        info!(
            "count pending (no embedding) = {}",
            db.count_pending_embeddings()?
        );
        info!(
            "count pending (no embedding) non_files = {}",
            db.count_unembedded_files()?
        );
        info!(
            "count pending (no embedding) files = {}",
            db.count_unembedded_nonfiles()?
        );
        info!(
            "is_embedding_set_registered: {}",
            db.is_embedding_set_registered()?
        );
        info!(
            "is_embedding_set_row_present: {} - ({})",
            db.is_embedding_set_row_present(embedding_set)?,
            vector_rel
        );
        info!(
            "is_hnsw_relation: {} - ({})",
            db.is_hnsw_index_registered(embedding_set)?,
            hnsw_rel
        );
        Ok(())
    }

    fn setup_db() -> Result<cozo::Db<MemStorage>, ploke_error::Error> {
        ploke_test_utils::setup_db_full_multi_embedding("fixture_nodes")
    }
    use crate::multi_embedding::schema::CozoEmbeddingSetExt;

    use ploke_error::Error as PlokeError;

    pub(crate) fn eprint_relations(fixture_db: cozo::Db<MemStorage>) -> Result<(), PlokeError> {
        let script = "::relations";
        let list_relations = fixture_db
            .run_script(script, BTreeMap::new(), ScriptMutability::Mutable)
            .map_err(DbError::from)?;
        for rel in list_relations {
            eprintln!("{rel:?}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn test_load_backup() -> Result<(), PlokeError> {
        // crate::multi_embedding::hnsw_ext::init_tracing_once("cozo-script", Level::DEBUG);

        let db = Database::new(setup_db()?);
        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let active_embedding_set = db.with_active_set(|set| set.clone())?;
        let vector_rel = &active_embedding_set.rel_name();
        let hnsw_rel = &active_embedding_set.hnsw_rel_name();
        info!("count rels = {:?}", db.count_relations().await);
        info!("count pending = {}", db.count_pending_embeddings()?);
        info!("count pending files = {}", db.count_unembedded_files()?);
        info!(
            "count pending non-files = {}",
            db.count_unembedded_nonfiles()?
        );
        info!(
            "is_embedding_set_registered: {}",
            db.is_embedding_set_registered()?
        );
        info!(
            "is_embedding_set_row_present: {} - ({})",
            db.is_embedding_set_row_present(&active_embedding_set)?,
            vector_rel
        );
        info!(
            "is_hnsw_relation: {} - ({})",
            db.is_hnsw_index_registered(&active_embedding_set)?,
            hnsw_rel
        );
        // info!("{}", db.is_hnsw_relation_registered(hnsw_rel)?);
        load_registered_fixture_nodes_local_embeddings(&db)?;

        info!("count rels = {:?}", db.count_relations().await);
        info!(
            "count pending (no embedding) = {}",
            db.count_pending_embeddings()?
        );
        info!("count pending non_files = {}", db.count_unembedded_files()?);
        info!("count pending files = {}", db.count_unembedded_nonfiles()?);
        info!(
            "is_embedding_set_registered: {}",
            db.is_embedding_set_registered()?
        );
        info!(
            "is_embedding_set_row_present: {} - ({})",
            db.is_embedding_set_row_present(&active_embedding_set)?,
            vector_rel
        );
        info!(
            "is_hnsw_relation: {} - ({})",
            db.is_hnsw_index_registered(&active_embedding_set)?,
            hnsw_rel
        );

        let pp = |script: &str| -> Result<(), DbError> {
            let s = script;
            info!("trying basic script:\n\t{}", s.log_magenta());
            // let out = db.run_script(&s, BTreeMap::new(), ScriptMutability::Immutable).map_err(DbError::from)
            //     .map(|r| format!("{r:?}\n"))?;
            // debug!(%out);
            Ok(())
        };

        let const_with_embed = format!(
            r#"?[id, name, vector] := *const {{ name, id }}, *{vector_rel} {{node_id: id, vector }}"#
        );
        pp(&const_with_embed)?;

        let script_count_vecs = format!("?[id] := *{vector_rel} {{node_id: id }}");
        pp(&script_count_vecs)?;

        Ok(())
    }

    #[test]
    fn test_hnsw_rel_name_script() -> Result<(), PlokeError> {
        let empty_db = cozo::Db::new(MemStorage::default()).map_err(DbError::from)?;
        empty_db.initialize().map_err(DbError::from)?;

        let hnsw_rel_name = HnswRelName::new_from_str(
            "emb_sentence_transformers_slash_all_MiniLM_L6_v2_384:hnsw_idx",
        );
        // empty_db.is_hnsw_relation_registered(&hnsw_rel_name)?;

        let fixture_db = setup_db()?;
        eprint_relations(fixture_db.clone())?;

        fixture_db.ensure_default_relation_set()?;
        eprint_relations(fixture_db)?;

        Ok(())
    }

    #[test]
    fn test_put_vector_with_params_batch() -> Result<(), PlokeError> {
        // ploke_test_utils::init_test_tracing_with_target("cozo-script", Level::INFO);
        let empty_db = cozo::Db::new(MemStorage::default()).map_err(DbError::from)?;
        empty_db.initialize().map_err(DbError::from)?;

        let n_vectors = 100;
        const VECTOR_LENGTH: usize = 64;
        let embedding_set = EmbeddingSet::new(
            EmbeddingProviderSlug::new_from_str("test_provider"),
            EmbeddingModelId::new_from_str("test_model"),
            EmbeddingShape::new_dims_default(VECTOR_LENGTH as u32),
        );

        let test_vector: Vec<f64> = Vec::from([0.2; VECTOR_LENGTH]);
        let mut test_vecs: Vec<(Uuid, Vec<f64>)> = Vec::new();
        let test_namespace = Uuid::nil();
        for n in 0..100 {
            test_vecs.push((Uuid::new_v5(&test_namespace, &[n; 8]), test_vector.clone()));
        }

        // create underlying embedding set relation (has metadata for embedding model)
        let script_create_embedding_set = EmbeddingSet::script_create();
        run_script!(
            empty_db,
            cozo::ScriptMutability::Mutable,
            "Testing Script:",
            "create embedding_set",
            script_create_embedding_set
        )?;

        // put the embedding set data
        let script_put_embedding_set = embedding_set.script_put();
        run_script!(
            empty_db,
            cozo::ScriptMutability::Mutable,
            "Testing Script:",
            "put_embedding_set",
            &script_put_embedding_set
        )?;

        // create relation for the given vector embedding
        let script_create_vector_embedding =
            EmbeddingVector::script_create_from_set(&embedding_set);
        run_script!(
            empty_db,
            cozo::ScriptMutability::Mutable,
            "Testing Script:",
            "create vector embedding rel",
            &script_create_vector_embedding
        )?;

        let updates_data = test_vecs
            .into_iter()
            .map(|(node_id, vector)| embedding_set.new_vector_with_node(node_id, vector))
            .map(|ev| ev.validate_embedding_vec().map(|_| ev))
            .map_ok(EmbeddingVector::into_cozo_datavalue)
            .try_collect()?;

        let params = BTreeMap::from([("updates".to_string(), DataValue::List(updates_data))]);
        let put_vectors_batch = embedding_set.script_put_vector_with_param_batch();
        // put the embedding set data
        run_script_params!(
            empty_db,
            cozo::ScriptMutability::Mutable,
            "Testing Script:",
            "put vector embeddings batch with params",
            &put_vectors_batch,
            params
        )?;

        let get_vector_rows = embedding_set.script_get_vector_rows();
        let named_rows = run_script!(
            empty_db,
            cozo::ScriptMutability::Immutable,
            "Testing Script:",
            "get vector rows",
            &get_vector_rows
        )?;

        let counted_vectors = named_rows.into_iter().count();
        assert_eq!(n_vectors, counted_vectors);

        Ok(())
    }

    #[test]
    fn get_nodes_ordered_for_set_preserves_order() -> Result<(), PlokeError> {
        let db = TEST_DB_IMMUTABLE.clone();
        let embedding_set = EmbeddingSet::new(
            EmbeddingProviderSlug::new_from_str("local"),
            EmbeddingModelId::new_from_str("sentence-transformers/all-MiniLM-L6-v2"),
            EmbeddingShape::new_dims_default(384),
        );
        db.ensure_embedding_relation(&embedding_set)?;

        // Take a couple of node ids from the fixture functions and insert vectors for our embedding set.
        let rows = run_script!(
            db,
            ScriptMutability::Immutable,
            "Testing Script:",
            "fetch function ids",
            "?[id] := *function { id @ 'NOW' } :limit 2"
        )?;
        let ids: Vec<Uuid> = rows
            .rows
            .iter()
            .filter_map(|row| row.first())
            .filter_map(|v| {
                if let DataValue::Uuid(UuidWrapper(u)) = v {
                    Some(*u)
                } else {
                    None
                }
            })
            .collect();
        assert!(!ids.is_empty(), "fixture must contain function ids");

        let updates = ids
            .iter()
            .map(|id| embedding_set.new_vector_with_node(*id, vec![0.1; 384]))
            .map(EmbeddingVector::into_cozo_datavalue)
            .collect_vec();
        let mut params = BTreeMap::new();
        params.insert("updates".to_string(), DataValue::List(updates));
        let put_vectors = embedding_set.script_put_vector_with_param_batch();
        run_script_params!(
            db,
            ScriptMutability::Mutable,
            "Testing Script:",
            "insert vectors for ordered nodes",
            &put_vectors,
            params
        )?;

        let ordered = db.get_nodes_ordered_for_set(ids.clone(), &embedding_set)?;
        let returned_ids: Vec<Uuid> = ordered.iter().map(|e| e.id).collect();
        assert_eq!(returned_ids, ids);

        Ok(())
    }

    #[test]
    fn hnsw_index_filters_embedding_set() -> Result<(), PlokeError> {
        let db = cozo::Db::new(MemStorage::default()).map_err(DbError::from)?;
        db.initialize().map_err(DbError::from)?;

        let set_a = EmbeddingSet::new(
            EmbeddingProviderSlug::new_from_str("prov_a"),
            EmbeddingModelId::new_from_str("test_model"),
            EmbeddingShape::new_dims_default(3),
        );
        let set_b = EmbeddingSet::new(
            EmbeddingProviderSlug::new_from_str("prov_b"),
            EmbeddingModelId::new_from_str("test_model"),
            EmbeddingShape::new_dims_default(3),
        );

        db.ensure_embedding_relation(&set_a)?;

        let create_fn_rel = ":create function { id: Uuid, at: Validity => name: String }";
        db.run_script(
            create_fn_rel,
            BTreeMap::new(),
            cozo::ScriptMutability::Mutable,
        )
        .map_err(DbError::from)?;

        let id_a1 = Uuid::new_v4();
        let id_a2 = Uuid::new_v4();
        let id_b = Uuid::new_v4();
        let insert_functions = format!(
            "?[id, at, name] <- [[ '{id_a1}', 'ASSERT', 'a1' ], [ '{id_a2}', 'ASSERT', 'a2' ], [ '{id_b}', 'ASSERT', 'b' ]]\n:put function {{ id, at => name }}",
        );
        db.run_script(
            &insert_functions,
            BTreeMap::new(),
            cozo::ScriptMutability::Mutable,
        )
        .map_err(DbError::from)?;

        let updates = vec![
            set_a
                .new_vector_with_node(id_a1, vec![1.0, 0.0, 0.0])
                .into_cozo_datavalue(),
            set_a
                .new_vector_with_node(id_a2, vec![0.0, 1.0, 0.0])
                .into_cozo_datavalue(),
            set_b
                .new_vector_with_node(id_b, vec![0.0, 0.0, 1.0])
                .into_cozo_datavalue(),
        ];
        let mut params = BTreeMap::new();
        params.insert("updates".to_string(), DataValue::List(updates));
        let put_vectors = set_a.script_put_vector_with_param_batch();
        db.run_script(&put_vectors, params, cozo::ScriptMutability::Mutable)
            .map_err(DbError::from)?;

        db.create_embedding_index(&set_a)?;

        let neighbors = db.hnsw_neighbors_for_type(NodeType::Function, &set_a, 2, 10)?;
        assert!(
            !neighbors.is_empty(),
            "expected neighbors to be returned for set_a"
        );
        assert!(
            neighbors.iter().all(|(id, _, _)| *id != id_b),
            "hnsw results should ignore other embedding_set_id rows"
        );

        Ok(())
    }

    #[test]
    fn get_rel_with_cursor_returns_rows_without_panic() -> Result<(), PlokeError> {
        let cozo_db = setup_db()?;
        let db = Database::new(cozo_db);
        db.ensure_default_relation_set()?;

        let pending = db.count_unembedded_nonfiles()?;
        assert!(pending > 0, "fixture should contain unembedded nodes");

        let typed = db.get_rel_with_cursor(NodeType::Function, 8, Uuid::nil())?;
        assert!(
            typed.v.len() <= 8,
            "get_rel_with_cursor respects limit even with multi-embedding schema"
        );

        Ok(())
    }

    #[test]
    fn get_pending_test_multi_embedding_path() -> Result<(), PlokeError> {
        let cozo_db = setup_db()?;
        let db = Database::new(cozo_db);
        db.ensure_default_relation_set()?;

        let pending = db.get_pending_test()?;
        assert!(
            !pending.rows.is_empty(),
            "fixture should return pending rows for active embedding set"
        );

        Ok(())
    }

    #[test]
    fn get_rel_with_cursor_all_primary_nodes() -> Result<(), PlokeError> {
        let cozo_db = setup_db()?;
        let db = Database::new(cozo_db);
        db.ensure_default_relation_set()?;

        for node_type in NodeType::primary_nodes() {
            let res = db.get_rel_with_cursor(node_type, 16, Uuid::nil());
            assert!(
                res.is_ok(),
                "get_rel_with_cursor failed for {:?}: {:?}",
                node_type,
                res.err()
            );
        }

        Ok(())
    }

    #[test]
    fn test_get_common_nodes() -> Result<(), PlokeError> {
        let db = TEST_DB_IMMUTABLE.clone();

        let common_nodes_result = db.get_common_nodes()?;
        info!(
            "{} {}\n{}",
            "Testing Script:".log_step(),
            "create embedding_set relation".log_name(),
            format_args!("Running script:\n{}", db.script_get_common_nodes()?)
        );
        let script_get_common_nodes = db.script_get_common_nodes()?;
        let db_result = db
            .run_script(
                &script_get_common_nodes,
                BTreeMap::new(),
                ScriptMutability::Immutable,
            )
            .map_err(DbError::from)?;
        eprintln!("db_result.rows: {:#?}", db_result.rows);
        let count_common_nodes = common_nodes_result.rows.len();

        assert_eq!(
            EXPECTED_FIXTURE_NODES_COMMON_NODE_COUNT, count_common_nodes,
            r#"
Should match the number of expected nodes (more means the syn_parser has likely become more
sensitive/accurate, less is likely bad)\nTotal count was: {count_common_nodes}"#
        );
        Ok(())
    }

    #[test]
    fn test_slash_model_invalid_cozoscript() -> Result<(), PlokeError> {
        // ploke_test_utils::init_test_tracing_with_target("cozo-script", Level::INFO);
        let empty_db = cozo::Db::new(cozo::MemStorage::default()).map_err(DbError::from)?;
        empty_db.initialize().map_err(DbError::from)?;

        // This should give us an invalid script:
        //
        //:create emb_test_model/with_slash_123 {
        // node_id: Uuid,
        // at: Validity,
        // =>
        // vector: <F32; 123>,
        // embedding_set_id: Int
        // }
        let embedding_set = EmbeddingSet::new(
            EmbeddingProviderSlug::new_from_str("test_provider"),
            EmbeddingModelId::new_from_str("test_model/with_slash"),
            EmbeddingShape::new_dims_default(123),
        );

        // manually rewriting the cozoscript here because now we sanitize it out in the
        // constructor for embedding_set
        let relation_name = "test_model/with_slash";
        let create_rel_script_bad = format!(
            r#":create {relation_name} {{
    node_id: Uuid,
    at: Validity,
    =>
    vector: <F32; {dims}>,
    embedding_set_id: Int }}"#,
            dims = embedding_set.dims()
        );
        let db_result = run_script!(
            empty_db,
            ScriptMutability::Mutable,
            "Testing Script:",
            relation_name,
            &create_rel_script_bad
        );
        assert!(
            db_result.is_err(),
            "Expect an EmbeddingModelId with a slash '/' in the name to error"
        );

        // now testing the sanitizer is catching the forward-slash `/`
        let create_rel_script_good = EmbeddingVector::script_create_from_set(&embedding_set);

        let relation_name = embedding_set.rel_name();
        let db_result = run_script!(
            empty_db,
            ScriptMutability::Mutable,
            "Testing Script:",
            relation_name,
            &create_rel_script_good
        );
        assert!(
            db_result.is_ok(),
            "Expect an EmbeddingModelId with a slash '/' in the name to error"
        );

        Ok(())
    }

    #[test]
    fn test_slash_provider_field_valid_cozoscript() -> Result<(), PlokeError> {
        // ploke_test_utils::init_test_tracing_with_target("cozo-script", Level::INFO);
        let empty_db = cozo::Db::new(cozo::MemStorage::default()).map_err(DbError::from)?;
        empty_db.initialize().map_err(DbError::from)?;

        let embedding_set = EmbeddingSet::new(
            EmbeddingProviderSlug::new_from_str("test_provider/with_slash_in_name"),
            EmbeddingModelId::new_from_str("test_model"),
            EmbeddingShape::new_dims_default(123),
        );
        let create_rel_script = EmbeddingSet::script_create();
        let relation_name = EmbeddingSet::embedding_set_relation_name();

        let db_result = run_script!(
            empty_db,
            ScriptMutability::Mutable,
            "Testing Script:",
            relation_name,
            &create_rel_script
        );
        assert!(db_result.is_ok(), "Should be valid create script");

        let script_put = embedding_set.script_put();
        let db_result = run_script!(
            empty_db,
            ScriptMutability::Mutable,
            "Testing Script:",
            relation_name,
            &script_put
        );
        assert!(
            db_result.is_ok(),
            "Having a slash '/' in a cozo String field should be fine."
        );

        Ok(())
    }

    #[test]
    fn multi_pending_embeddings_count_basic() -> Result<(), ploke_error::Error> {
        let db = setup_db()?;

        let common_nodes_result = db.get_common_nodes()?;
        let common_nodes_count = common_nodes_result.rows.len();

        info!(?common_nodes_count);

        let embedding_set = EmbeddingSet::new(
            EmbeddingProviderSlug::new_from_str("test_provider/with_slash_in_name"),
            EmbeddingModelId::new_from_str("test_model"),
            EmbeddingShape::new_dims_default(123),
        );
        let create_rel_script = EmbeddingSet::script_create();

        let put_rel_script = embedding_set.script_put();

        info!(
            "{} {}\n{}",
            "Testing Script:".log_step(),
            "put embedding_set relation".log_name(),
            format_args!("Running script:\n{put_rel_script}")
        );
        let db_result = db
            .run_script(&put_rel_script, BTreeMap::new(), ScriptMutability::Mutable)
            .map_err(DbError::from)?;
        info!(?db_result.rows);

        let vector_relation_name = embedding_set.rel_name();
        let create_vector_script = EmbeddingVector::script_create_from_set(&embedding_set);
        let step_msg = format!("create {} relation", embedding_set.rel_name());
        run_script!(
            db,
            cozo::ScriptMutability::Mutable,
            "Testing Script:",
            &step_msg,
            &create_vector_script
        )?;
        info!(create_vector_script_result = ?db_result.rows);

        // check that the relation for the embedding vector has been registered in the database. If
        // true then the database is prepared to receive vector embedding `put` commands.
        let relation_name = embedding_set.rel_name();
        info!(
            "{}\n{}",
            "Listing Relations".log_step(),
            "Using ::relations to list relations and filter for expected embedding relation name"
                .log_name(),
        );
        let is_relation_registered =
            db.is_relation_registered(relation_name).inspect_err(|_e| {
                if let Err(e) = print_all_relations(&db) {
                    tracing::error!("Issue printing all relations: {e}");
                }
            })?;
        info!(?is_relation_registered);
        assert!(
            is_relation_registered,
            "Expect the relation to be registered after running create_rel_script"
        );

        info!(?db_result.rows);
        let count_all_embeddable =
            <cozo::Db<MemStorage> as EmbeddingExt>::count_pending_embeddings(&db, &embedding_set)?;
        info!(target: "cozo-script",
            "{}: {}",
            "count_pending_embeddings".log_step(), "Total nodes found without embeddings using new method:\n\t{count}");
        assert_eq!(
            common_nodes_count, count_all_embeddable,
            "Expect all nodes present (flaky, add better count later)"
        );

        let count_unembedded_files =
            <cozo::Db<MemStorage> as EmbeddingExt>::count_unembedded_files(&db, &embedding_set)?;
        info!(target: "cozo-script",
            "{}: {}",
            "count_unembedded_files".log_step(), "Total nodes found without embeddings using new method:\n\t{count}");
        assert_eq!(
            EXPECTED_FIXTURE_NODES_UNEMBEDDED_FILE_COUNT, count_unembedded_files,
            "Expect all file nodes present"
        );

        let count_unembedded_nonfiles =
            <cozo::Db<MemStorage> as EmbeddingExt>::count_unembedded_nonfiles(&db, &embedding_set)?;
        info!(target: "cozo-script",
            "{}: {}",
            "count_unembedded_nonfiles".log_step(), "Total nodes found without embeddings using new method:\n\t{count}");
        assert_eq!(
            EXPECTED_FIXTURE_NODES_UNEMBEDDED_NONFILE_COUNT, count_unembedded_nonfiles,
            "Expect all non-file nodes present"
        );

        assert!(
            count_all_embeddable == (count_unembedded_nonfiles + count_unembedded_files),
            "totals should line up"
        );

        Ok(())
    }

    /// Historical replay over a REAL cached starting-db snapshot (full temporal history) that the
    /// live prototype1 loop restores via `Database::create_new_backup_default`. Drives the
    /// production retract -> reindex-finalization query path (`retract_embedded_files` +
    /// `get_rel_with_cursor` + `count_complete_embeddings` + `count_unembedded_nonfiles`) and
    /// asserts NO Cozo `Expected Uuid, found Validity` panic.
    ///
    /// Gated on `PLOKE_REPLAY_SNAPSHOT` (a `~/.ploke-eval/cache/starting-dbs/<sha>.sqlite` path)
    /// because snapshots are machine-local and not in-repo. Run with:
    /// `PLOKE_REPLAY_SNAPSHOT=<path> cargo test -p ploke-db --lib snapshot_retract_reindex_finalization_no_validity_panic -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "requires a machine-local PLOKE_REPLAY_SNAPSHOT snapshot path"]
    async fn snapshot_retract_reindex_finalization_no_validity_panic() -> Result<(), PlokeError> {
        let Ok(snapshot) = std::env::var("PLOKE_REPLAY_SNAPSHOT") else {
            eprintln!("SKIP: set PLOKE_REPLAY_SNAPSHOT to a starting-db .sqlite path");
            return Ok(());
        };
        let db = Database::create_new_backup_default(&snapshot).await?;
        // Fix B: the restore path (`create_new_backup_default`) must ensure `node_content_key`
        // exists even for snapshots that predate it, so the dense-seed reindex cannot hard-crash
        // with `Cannot find requested stored relation 'node_content_key'`.
        let existing = db
            .raw_query("::relations")
            .map_err(DbError::from)?
            .rows
            .iter()
            .filter_map(|r| r.first().and_then(|v| v.get_str().map(str::to_string)))
            .collect::<Vec<_>>();
        assert!(
            existing.iter().any(|r| r == "node_content_key"),
            "restore must ensure node_content_key relation (Fix B); relations: {existing:?}"
        );

        let set = db.with_active_set(|s| s.clone())?;
        let baseline_complete = db.count_complete_embeddings(&set)?;
        let baseline_pending = db.count_unembedded_nonfiles()?;
        eprintln!(
            "[replay] restored snapshot active_set={} baseline_complete={baseline_complete} baseline_pending={baseline_pending}",
            set.rel_name()
        );

        let files = db.get_file_data()?;
        let file_id = files.first().map(|f| f.id).expect("snapshot should have a file module");

        let mut retracted = 0usize;
        for ty in NodeType::primary_nodes() {
            let res = db.retract_embedded_files(file_id, ty)?;
            retracted += res.rows.len();
        }
        eprintln!("[replay] retracted {retracted} embedding rows under file {file_id}");

        // The production indexer's pending/next-batch + finalization path. This is where the live
        // loop panicked with `Expected Uuid, found Validity { retracted: true }` at HEAD `6f1bf388`.
        // The coercion is plan-sensitive over the snapshot's retracted temporal history, so we
        // stress each node type to defeat any "passed once by luck" outcome.
        let mut errors: Vec<String> = Vec::new();
        for _ in 0..8 {
            for ty in NodeType::primary_nodes() {
                if let Err(e) = db.get_rel_with_cursor(ty, 64, Uuid::nil()) {
                    let msg = format!("{ty:?}: {e}");
                    if !errors.contains(&msg) {
                        eprintln!("[replay] get_rel_with_cursor {msg}");
                        errors.push(msg);
                    }
                }
            }
        }
        assert!(
            errors.is_empty(),
            "get_rel_with_cursor must not coerce Validity on snapshot temporal data; errors: {errors:?}"
        );

        let after_complete = db.count_complete_embeddings(&set)?;
        let after_pending = db.count_unembedded_nonfiles()?;
        let pending_incl_methods = db.count_pending_embeddings_including_methods(&set)?;
        eprintln!(
            "[replay] PASS no Validity panic: after_complete={after_complete} after_pending={after_pending} pending_incl_methods={pending_incl_methods}"
        );
        assert!(
            after_complete <= baseline_complete,
            "retraction must not increase complete count ({after_complete} <= {baseline_complete})"
        );
        Ok(())
    }

    #[test]
    fn fixture_nodes_setup_populates_node_content_key() -> Result<(), PlokeError> {
        let db = Database::new(setup_db()?);
        let rows = db
            .raw_query("?[node_id] := *node_content_key { node_id } :limit 1")
            .map_err(DbError::from)?;
        assert!(
            !rows.rows.is_empty(),
            "parsed fixture_nodes graph should populate node_content_key side relation"
        );
        Ok(())
    }

    /// Helper: collect up to `limit` live function ids from the fixture.
    fn live_function_ids(db: &Database, limit: usize) -> Result<Vec<Uuid>, PlokeError> {
        let rows = db
            .raw_query(&format!(
                "?[id] := *function {{ id @ 'NOW' }} :limit {limit}"
            ))
            .map_err(DbError::from)?;
        Ok(rows
            .rows
            .iter()
            .filter_map(|row| row.first())
            .filter_map(|v| {
                if let DataValue::Uuid(UuidWrapper(u)) = v {
                    Some(*u)
                } else {
                    None
                }
            })
            .collect())
    }

    /// Regression for the re-index finalization path: after embeddings are retracted (as happens
    /// when a file is edited) the "complete embeddings" stat query must (a) not panic and (b)
    /// report the same count as `count_embeddings_for_set`.
    ///
    /// Before the fix, `script_complete_nodes_rhs` bound `at: 'NOW'` (a literal-string compare
    /// against the `Validity` column) instead of `vector @ 'NOW'`, so `count_complete_embeddings`
    /// always returned 0 regardless of how many embeddings existed. The original
    /// `get_rel_with_cursor` regression test did not exercise this finalization query, so it gave
    /// false confidence while the re-index stat path stayed broken.
    #[test]
    fn complete_count_tracks_embeddings_across_retract_and_reembed() -> Result<(), PlokeError> {
        let cozo_db = setup_db()?;
        let db = Database::new(cozo_db);
        db.ensure_default_relation_set()?;
        let embedding_set = db.with_active_set(|set| set.clone())?;

        let ids = live_function_ids(&db, 4)?;
        assert!(ids.len() >= 2, "fixture must contain >=2 function ids");

        let updates: Vec<(Uuid, Vec<f32>)> =
            ids.iter().map(|id| (*id, vec![0.1f32; 384])).collect();
        db.update_embeddings_batch(updates)?;

        // After embedding, the "complete" stat must match the raw embedded-row count.
        // (Pre-fix: count_complete_embeddings == 0 here, so this assertion fails.)
        let embedded = db.count_embeddings_for_set(&embedding_set)?;
        assert_eq!(embedded, ids.len(), "all inserted vectors should be live");
        assert_eq!(
            db.count_complete_embeddings(&embedding_set)?,
            embedded,
            "count_complete_embeddings must match count_embeddings_for_set after embedding"
        );

        // Retract a single node's embedding (the per-file edit case).
        let embed_rel = embedding_set.rel_name.as_ref().replace('-', "_");
        let target = ids[0];
        let retract_one = format!(
            r#"
?[node_id, embedding_set_id, vector, at] :=
    *{embed_rel} {{ node_id, embedding_set_id, vector @ 'NOW' }},
    node_id = to_uuid("{target}"),
    at = 'RETRACT'
:put {embed_rel} {{ node_id, embedding_set_id, vector, at }}
"#
        );
        db.raw_query_mut(&retract_one).map_err(DbError::from)?;

        // The finalization stat queries must exclude the retracted row (no panic, correct count).
        let after_retract = db.count_embeddings_for_set(&embedding_set)?;
        assert_eq!(after_retract, embedded - 1, "one row retracted");
        assert_eq!(
            db.count_complete_embeddings(&embedding_set)?,
            after_retract,
            "count_complete_embeddings must follow retraction, not over- or under-count"
        );

        // Re-embed the retracted node (the re-index recompute step) and confirm the stat recovers.
        db.update_embeddings_batch(vec![(target, vec![0.2f32; 384])])?;
        let reembedded = db.count_embeddings_for_set(&embedding_set)?;
        assert_eq!(reembedded, embedded, "re-embedding restores the row");
        assert_eq!(
            db.count_complete_embeddings(&embedding_set)?,
            reembedded,
            "count_complete_embeddings must recover after re-embedding"
        );

        Ok(())
    }

    #[test]
    fn get_rel_with_cursor_ignores_retracted_embedding_rows() -> Result<(), PlokeError> {
        let cozo_db = setup_db()?;
        let db = Database::new(cozo_db);
        db.ensure_default_relation_set()?;

        let embedding_set = db.with_active_set(|set| set.clone())?;
        let embed_rel = embedding_set.rel_name.as_ref().replace('-', "_");
        let retract_embeddings = format!(
            r#"
?[node_id, embedding_set_id, vector, at] :=
    *{embed_rel} {{ node_id, embedding_set_id, vector @ 'NOW' }},
    at = 'RETRACT'
:put {embed_rel} {{ node_id, embedding_set_id, vector, at }}
"#
        );
        db.raw_query_mut(&retract_embeddings)
            .map_err(DbError::from)?;

        db.raw_query_mut(
            r#"
?[node_id, at, content_key] :=
    *node_content_key { node_id, content_key @ 'NOW' },
    at = 'RETRACT'
:put node_content_key { node_id, at => content_key }
"#,
        )
        .map_err(DbError::from)?;

        for node_type in NodeType::primary_nodes() {
            let result = db.get_rel_with_cursor(node_type, 16, Uuid::nil());
            assert!(
                result.is_ok(),
                "get_rel_with_cursor failed for {:?} after retracting embedding/content_key rows: {:?}",
                node_type,
                result.err()
            );
        }

        Ok(())
    }
}
