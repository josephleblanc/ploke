#![allow(clippy::result_large_err)]

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ops::Deref,
};

use cozo::{DataValue, MemStorage, NamedRows, Num, ScriptMutability, UuidWrapper};
use itertools::Itertools;
use ploke_core::embeddings::{
    EmbRelName, EmbeddingModelId, EmbeddingProviderSlug, EmbeddingSet, EmbeddingSetId,
    EmbeddingShape, HnswRelName,
};
use ploke_core::{EmbeddingData, ItemText, TrackingHash, file_hash::FileHash};
use ploke_error::Error as PlokeError;
use syn_parser::utils::LogStyle as _;
use tokio::fs;
use tracing::{debug, error, info, instrument};
use uuid::Uuid;

use crate::{
    Database, DbError, NodeType, QueryResult, TypedEmbedData, create_index_for_set,
    database::{HNSW_SUFFIX, to_usize, to_uuid},
    item_text::{items_in_files, items_of_type},
    multi_embedding::{
        schema::{CozoEmbeddingSetExt, EmbeddingSetExt, EmbeddingVector},
        vector_index::VectorIndex,
    },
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
/// Methods, associated consts, and associated types use `ImplAssociatedItem` /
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

/// Rules `$rule[id, outer]`: the module, impl or trait right around each `$from[id]`, read from the row of the
/// item. A link can only be looked up from its source, so going up through `syntax_edge` reads all links.
macro_rules! outer_rules {
    ($rule:literal, $from:literal) => {
        outer_rules!(@each $rule, $from,
            "module_id": "function" "const" "enum" "macro" "static" "struct" "trait" "type_alias" "union" "impl" "module" "import";
            "owner_id": "method" "assoc_const" "assoc_type";)
    };
    (@each $rule:literal, $from:literal, $($column:literal: $($table:literal)+;)+) => {
        concat!($($(
            $rule, "[id, outer] := ", $from, "[id], *", $table, "{id, ", $column,
            ": outer @ 'NOW'}, outer != null\n",
        )+)+)
    };
}
pub(crate) use outer_rules;

/// `above[id, outer]`: the items around each `wanted[id]`, up to the module of its file, and
/// `outer_of[id, outer]`: the one right around each of all these. The query must define `wanted` and end
/// with [`COMPUTE_ONCE`].
pub const ABOVE_WANTED_RULES: &str = concat!(
    "climbed[id] := wanted[id]\n",
    "climbed[outer] := outer_of[id, outer]\n",
    outer_rules!("outer_of", "climbed"),
    "above[id, outer] := wanted[id], outer_of[id, outer]\n",
    "above[id, outer] := above[id, inner], outer_of[inner, outer]\n",
);

/// By default Cozo rewrites a rule for each place that uses it, and computes it again there. With this it
/// computes every rule once and in full, so each rule must start from the items that are asked for.
pub const COMPUTE_ONCE: &str = ":disable_magic_rewrite true";

/// `in_file[id, file]`: the items in each `wanted_file[file]`, and the file's own module. Items of other
/// files below it are not included. The query must define `wanted_file`.
pub const FILE_CONTENTS_RULES: &str = r#"
in_file[id, file] := wanted_file[file], id = file
in_file[id, file] := in_file[outer, file],
    *syntax_edge{source_id: outer, target_id: id, relation_kind @ 'NOW'},
    relation_kind in ["Contains", "ImplAssociatedItem", "TraitAssociatedItem"]
"#;

/// `module_in[module, file]`: the module of each `wanted_file[file]`, and the modules written in it. Unlike
/// [`FILE_CONTENTS_RULES`] it reads no links, of which derived impls have many. For queries about all items.
pub const MODULES_IN_FILES_RULES: &str = r#"
module_in[module, file] := wanted_file[file], module = file
module_in[module, file] := module_in[outer, file], *module{id: module, module_id: outer @ 'NOW'}
"#;

/// An item without an embedding, from [`EmbeddingExt::list_pending`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingItem {
    pub ty: NodeType,
    pub id: Uuid,
    /// The module of the file that the item is in.
    pub file: Uuid,
}

/// The vector of an item, with what shows whether the item still has the text that the vector was made from.
#[derive(Debug, Clone)]
pub struct VectorOfText {
    pub ty: NodeType,
    pub id: Uuid,
    pub hash: TrackingHash,
    /// Of the file with the item, or with the call that made it. `hash` leaves out comments and spaces.
    pub file_hash: FileHash,
    pub vector: Vec<f32>,
}

impl VectorOfText {
    pub fn new(ty: NodeType, item: &ItemText, vector: Vec<f32>) -> Self {
        Self {
            ty,
            id: item.id(),
            hash: item.tracking_hash(),
            file_hash: item.file_hash(),
            vector,
        }
    }
}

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

    /// The nodes without a current embedding. Uses the `embedded` rule from `script_embedded_rule`.
    fn script_pending_nodes_rhs(&self) -> String;

    /// These nodes are also filtered in the function `embeddable_nodes_now` (cfg-gated) behind the
    /// lazy static for the rhs script, `EMBEDDABLE_NODES_NOW`, and form the set of nodes that we
    /// use for embeddings.
    fn script_embeddable_nodes_now_rhs() -> &'static str;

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

    /// Every item without an embedding that is in a file, in the order in which they are embedded:
    /// that of the kinds in [`NodeType::primary_and_assoc_nodes`]. Within a kind, first what is written in
    /// files, file by file, and then what macros made, call by call.
    ///
    /// This reads all links, since the file of an item cannot be found otherwise. Call it once, and
    /// then [`Self::read_pending`] for each batch.
    fn list_pending(&self, embedding_set: &EmbeddingSet) -> Result<Vec<PendingItem>, PlokeError>;

    /// What is needed to embed these items, in the same order. Items that were deleted or embedded
    /// since they were listed are left out. The cost depends on the items and their files, not on the
    /// crate.
    fn read_pending(
        &self,
        items: &[PendingItem],
        embedding_set: &EmbeddingSet,
    ) -> Result<Vec<TypedEmbedData>, PlokeError>;

    /// The first `limit` items of a kind after `cursor`, without an embedding.
    ///
    /// Each call reads all links, all items of the kind and all embeddings, so do not ask for a crate
    /// in batches with it: use [`Self::list_pending`].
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

    /// Writes the vectors of those items that did not change since their texts were read, and returns these items. Of the
    /// others nothing is written, so they wait for a vector of their new text.
    fn embed_unchanged(
        &self,
        vectors: Vec<VectorOfText>,
        embedding_set: &EmbeddingSet,
    ) -> Result<BTreeSet<Uuid>, DbError>;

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

/// The rule `embedded[id]`: the nodes with a current embedding in this set.
///
/// It has to be a rule of its own, because Cozo 0.7.6 panics on `not *relation{.. @ 'NOW'}`.
fn script_embedded_rule(embedding_set: &EmbeddingSet) -> String {
    let rel_name = embedding_set.rel_name.as_ref().replace('-', "_");
    format!("embedded[id] := *{rel_name} {{node_id: id @ 'NOW'}}")
}

/// Reads the items of one kind in `$items`, each given as `[place, id, file]`. Every table is looked
/// up by the first column of its key. The row of a file lists all that is in it, so it is read once
/// and not again for each item.
fn script_read_pending(ty: NodeType, embedding_set: &EmbeddingSet) -> String {
    let rel = ty.relation_str();
    let vectors = embedding_set.rel_name.as_ref().replace('-', "_");
    format!(
        r#"
input[place, id, file] <- $items
embedded[id] := input[place, id, file], *{vectors}{{node_id: id @ 'NOW'}}
wanted_file[file] := input[place, id, file]
file_row[file, file_path, file_hash, namespace] := wanted_file[file],
    *file_mod{{owner_id: file, file_path, file_hash, namespace @ 'NOW'}}
?[place, id, name, file_path, file_hash, hash, span, namespace] :=
    input[place, id, file],
    not embedded[id],
    *{rel}{{id, name, tracking_hash: hash, span @ 'NOW'}},
    file_row[file, file_path, file_hash, namespace]
:order place
"#
    )
}

/// The steps that keep the vector index in step with new vectors, and all parameters of a script that writes these.
/// The vectors themselves are `$updates`.
fn steps_to_embed(
    db: &cozo::Db<MemStorage>,
    updates: Vec<(Uuid, Vec<f64>)>,
    embedding_set: &EmbeddingSet,
) -> Result<(String, BTreeMap<String, DataValue>), DbError> {
    let index = VectorIndex::of(db, embedding_set.rel_name.as_ref());
    let vectors = updates.iter().map(|(id, vector)| (*id, vector.as_slice()));
    let (steps, more) = index.steps_to_put(vectors);

    // Convert updates into cozo-friendly values after validation.
    let mut updates_data = Vec::with_capacity(updates.len());
    for (node_id, vector) in updates {
        let vector = embedding_set.new_vector_with_node(node_id, vector);
        vector.validate_embedding_vec()?;
        updates_data.push(vector.into_cozo_datavalue());
    }
    let mut params = BTreeMap::from([("updates".to_string(), DataValue::List(updates_data))]);
    params.extend(more);
    Ok((steps, params))
}

impl EmbeddingExt for cozo::Db<cozo::MemStorage> {
    fn count_pending_embeddings(&self, embedding_set: &EmbeddingSet) -> Result<usize, DbError> {
        let pending_nodes_rhs = self.script_pending_nodes_rhs();

        let embedded_rule = script_embedded_rule(embedding_set);
        let query = format!("{embedded_rule}\n?[count(id)] := {pending_nodes_rhs}");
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
        // Use anti-join to find file modules that do NOT have embeddings yet
        let query = format!(
            r#"
{embedded_rule}
unembedded_file_mod[id] := *module{{id @ 'NOW'}}, *file_mod{{owner_id: id @ 'NOW'}},
not embedded[id]

?[count(id)] := unembedded_file_mod[id]
"#,
            embedded_rule = script_embedded_rule(embedding_set)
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
        let found = self.get_rel_name_by_id(embedding_set.hash_id)?;
        let name = found.rows.first().and_then(|row| row.first());
        Ok(name.and_then(|name| name.get_str()) == Some(embedding_set.rel_name.as_ref()))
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

    fn script_pending_nodes_rhs(&self) -> String {
        let emb_now_rhs = Self::script_embeddable_nodes_now_rhs();
        let script = format!("( {emb_now_rhs} ), not embedded[id]");
        debug!(script_pending_nodes_rhs = ?script);
        script
    }

    fn script_embeddable_nodes_now_rhs() -> &'static str {
        EMBEDDABLE_NODES_NOW.as_str()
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
has_embedding[id, name, hash, span] := wanted[id],
    *{rel}{{id, name, tracking_hash: hash, span @ 'NOW'}},
    *{embed_rel}{{ node_id: id, embedding_set_id: set_id @ 'NOW' }},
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

wanted[id] := target_ids[id, ordering]
{ABOVE_WANTED_RULES}

{has_embedding_rule}

batch[id, name, file_path, file_hash, hash, span, namespace, ordering] :=
    target_ids[id, ordering],
    has_embedding[id, name, hash, span],
    above[id, mod_id],
    *file_mod {{ owner_id: mod_id, file_path, file_hash, namespace @ 'NOW'}}

?[id, name, file_path, file_hash, hash, span, namespace, ordering] :=
    batch[id, name, file_path, file_hash, hash, span, namespace, ordering]
:sort ordering
{COMPUTE_ONCE}
"#,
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

        Ok(items_in_files(self, &query_result)?)
    }
    // ANCHOR_END: get_nodes_ordered_for_set_primary_nodes

    fn list_pending(&self, embedding_set: &EmbeddingSet) -> Result<Vec<PendingItem>, PlokeError> {
        let kinds = NodeType::primary_and_assoc_nodes();
        let pending_rules = kinds
            .iter()
            .enumerate()
            .map(|(kind, ty)| {
                let rows = ty.embeddable_in_module("id");
                format!("pending[id, kind, module] := {rows}, not embedded[id], kind = {kind}")
            })
            .join("\n");
        // Cozo cannot compare UUIDs, and writes one as the list of its bytes in decimal. So this is
        // not the order of `Uuid`.
        let script = format!(
            r#"
{embedded_rule}
{pending_rules}
wanted_file[file] := *file_mod{{owner_id: file @ 'NOW'}}
{MODULES_IN_FILES_RULES}
?[kind, string_id, id, file] :=
    pending[id, kind, module],
    module_in[module, file],
    string_id = to_string(id)
:order kind, string_id
{COMPUTE_ONCE}
"#,
            embedded_rule = script_embedded_rule(embedding_set)
        );
        let rows = self
            .run_script(&script, BTreeMap::new(), ScriptMutability::Immutable)
            .map_err(DbError::from)?;
        let made_by = r#"
?[item, call] := *item_of_call{item_id: item, call_id: call, made_span @ 'NOW'}, !is_null(made_span)
"#;
        let made_by = self
            .run_script(made_by, BTreeMap::new(), ScriptMutability::Immutable)
            .map_err(DbError::from)?;
        let made_by = made_by.rows.iter();
        let made_by = made_by.map(|row| Ok((to_uuid(&row[0])?, to_uuid(&row[1])?)));
        let made_by = made_by.collect::<Result<HashMap<_, _>, DbError>>()?;
        let mut pending = Vec::with_capacity(rows.rows.len());
        for row in &rows.rows {
            let kind = to_usize(&row[0])?;
            let item = PendingItem {
                ty: kinds[kind],
                id: to_uuid(&row[2])?,
                file: to_uuid(&row[3])?,
            };
            pending.push((kind, made_by.get(&item.id), item));
        }
        // A batch reads the rows of its files and calls, so it should have few of them. It reads what is stored by
        // then: texts that are held for a run would need a check for what was changed or deleted since.
        pending.sort_by_key(|(kind, call, item)| (*kind, *call, item.file));
        Ok(pending.into_iter().map(|(.., item)| item).collect())
    }

    fn read_pending(
        &self,
        items: &[PendingItem],
        embedding_set: &EmbeddingSet,
    ) -> Result<Vec<TypedEmbedData>, PlokeError> {
        let mut batch = Vec::new();
        for of_kind in items.chunk_by(|a, b| a.ty == b.ty) {
            let ty = of_kind[0].ty;
            let ids = of_kind.iter().enumerate().map(|(place, item)| {
                DataValue::List(vec![
                    DataValue::from(place as i64),
                    DataValue::Uuid(UuidWrapper(item.id)),
                    DataValue::Uuid(UuidWrapper(item.file)),
                ])
            });
            let params = BTreeMap::from([("items".to_string(), DataValue::List(ids.collect()))]);
            let rows = self
                .run_script(
                    &script_read_pending(ty, embedding_set),
                    params,
                    ScriptMutability::Immutable,
                )
                .map_err(DbError::from)?;
            let found = items_of_type(self, &rows.into(), ty)?;
            if !found.is_empty() {
                batch.push(found);
            }
        }
        Ok(batch)
    }

    fn get_rel_with_cursor(
        &self,
        node_type: NodeType,
        limit: usize,
        cursor: Uuid,
        embedding_set: &EmbeddingSet,
    ) -> Result<TypedEmbedData, PlokeError> {
        let node_relation_name = node_type.relation_str();
        let embed_rel = embedding_set.rel_name.as_ref().replace('-', "_");

        // Two steps in one transaction: only the items of this page are looked up in the other tables
        let script = format!(
            r#"
{{
    has_embedding[id] := *{embed_rel} {{
            node_id: id,
            embedding_set_id: set_id @ 'NOW'
        }},
        set_id = $embedding_set_id

    ?[id, name, hash, span, string_id] := {rows},
        string_id = to_string(id),
        string_id > to_string($cursor),
        not has_embedding[id]
        :sort string_id
        :limit $limit
}} as _page
{{
    wanted[id] := *_page{{ id }}
{ABOVE_WANTED_RULES}
    ?[id, name, file_path, file_hash, hash, span, namespace, string_id] :=
        *_page{{ id, name, hash, span, string_id }},
        above[id, mod_id],
        *file_mod {{ owner_id: mod_id, file_path, file_hash, namespace @ 'NOW' }}
        :sort string_id
        {COMPUTE_ONCE}
}}
     "#,
            rows = node_type.embeddable_rows("id, name, tracking_hash: hash, span"),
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
        Ok(items_of_type(self, &query_result.into(), node_type)?)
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

        let (steps, params) = steps_to_embed(self, updates, embedding_set)?;
        let mut script = embedding_set.script_put_vector_with_param_batch();
        script.push_str(&steps);
        self.run_script(&script, params, ScriptMutability::Mutable)
            .map_err(DbError::from)?;

        Ok(())
    }

    fn embed_unchanged(
        &self,
        vectors: Vec<VectorOfText>,
        embedding_set: &EmbeddingSet,
    ) -> Result<BTreeSet<Uuid>, DbError> {
        if vectors.is_empty() {
            return Ok(BTreeSet::new());
        }
        let kinds: BTreeSet<_> = vectors.iter().map(|one| one.ty).collect();
        let texts = vectors.iter().map(|one| {
            DataValue::List(vec![
                DataValue::Uuid(UuidWrapper(one.id)),
                DataValue::from(one.ty.relation_str()),
                DataValue::Uuid(UuidWrapper(one.hash.0)),
                DataValue::Bytes(one.file_hash.0.to_vec()),
            ])
        });
        let texts = DataValue::List(texts.collect());
        let updates = vectors.into_iter().map(|one| {
            let vector = one.vector.into_iter().map(f64::from).collect();
            (one.id, vector)
        });
        let (steps, mut params) = steps_to_embed(self, updates.collect(), embedding_set)?;
        params.insert("texts".to_string(), texts);

        // This may have waited for a rescan to end. `NOW` is the time before that, so it would show the old rows.
        let same_item = kinds.iter().map(|kind| {
            let row = kind.embeddable_in_module("id, tracking_hash");
            let row = row.replace("'NOW'", "'END'");
            let table = kind.relation_str();
            format!(
                "above[id, module] := given[id, \"{table}\", hash, _], {row}, tracking_hash == hash"
            )
        });
        let script = format!(
            r#"
{{
    given[id, table, hash, file_hash] <- $texts
    {same_item}
    above[id, outer] := above[id, module], *module{{ id: module, module_id: outer @ 'END' }}, outer != null
    module[module] := above[_, module]
    file[module, file_hash] := module[module], *file_mod{{ owner_id: module, file_hash @ 'END' }}
    ?[node_id] := given[node_id, _, _, file_hash], above[node_id, module], file[module, file_hash]
    {COMPUTE_ONCE}
}} as _unchanged
{{
    input[node_id, embedding_set_id, vector] <- $updates
    ?[node_id, embedding_set_id, vector, at] := input[node_id, embedding_set_id, vector], *_unchanged{{ node_id }}, at = 'ASSERT'
    :put {vectors} {{ node_id, embedding_set_id, vector, at }}
}}
{steps}
{{ ?[node_id] := *_unchanged{{ node_id }} }}
"#,
            same_item = same_item.format("\n    "),
            vectors = embedding_set.rel_name
        );
        let written = self
            .run_script(&script, params, ScriptMutability::Mutable)
            .map_err(DbError::from)?;
        written.rows.iter().map(|row| to_uuid(&row[0])).collect()
    }

    fn get_unembed_rel(
        &self,
        node_type: NodeType,
        limit: usize,
        cursor: usize,
        embedding_set: EmbeddingSet,
    ) -> Result<TypedEmbedData, PlokeError> {
        let node_relation_name = node_type.relation_str();
        let embedded_rule = script_embedded_rule(&embedding_set);
        let script = format!(
            r#"
    parent_of[child, parent] := *syntax_edge{{ source_id: parent, target_id: child, relation_kind: "Contains" @ 'NOW' }}
    {method_ancestor_rule}

    ancestor[desc, asc] := parent_of[desc, asc]
    ancestor[desc, asc] := parent_of[desc, intermediate], ancestor[intermediate, asc]

    {embedded_rule}

    needs_embedding[id, name, hash, span] := *{node_relation_name} {{
            id,
            name,
            tracking_hash: hash,
            span,
         }}, not embedded[id]

    is_root_module[id] := *module{{ id }}, *file_mod {{owner_id: id}}

    batch[id, name, file_path, file_hash, hash, span, namespace] :=
        needs_embedding[id, name, hash, span],
        ancestor[id, mod_id],
        is_root_module[mod_id],
        *file_mod {{  owner_id: mod_id, file_path, file_hash, namespace  }},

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
        Ok(items_of_type(self, &query_result.into(), node_type)?)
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
        // Tables keep history: the same row again would be one more
        if self.is_embedding_set_row_present(embedding_set)? {
            return Ok(());
        }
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
        let get_rel_name_script = format!("?[count( node_id)] := *{rel_name}{{ node_id @ 'NOW'}}");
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
            cozo::DataValue::from(embedding_set_id.to_string()),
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
        let script = format!(r#"( {emb_now_rhs} ), *{emb_vec_rel} {{node_id: id, at: 'NOW'}}"#);
        debug!(script_complete_nodes_rhs = ?script);
        script
    }

    fn set_embeddings_rule(&self, embedding_set: &EmbeddingSet) -> String {
        let rel_name = embedding_set.rel_name();
        let set_id = embedding_set.hash_id().into_inner() as i64;
        format!(
            "*{rel_name}{{embedding_set_id, node_id @ 'NOW'}},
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

    fn list_pending(&self, embedding_set: &EmbeddingSet) -> Result<Vec<PendingItem>, PlokeError> {
        self.deref().list_pending(embedding_set)
    }

    fn read_pending(
        &self,
        items: &[PendingItem],
        embedding_set: &EmbeddingSet,
    ) -> Result<Vec<TypedEmbedData>, PlokeError> {
        self.deref().read_pending(items, embedding_set)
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

    fn script_pending_nodes_rhs(&self) -> String {
        self.deref().script_pending_nodes_rhs()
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

    fn embed_unchanged(
        &self,
        vectors: Vec<VectorOfText>,
        embedding_set: &EmbeddingSet,
    ) -> Result<BTreeSet<Uuid>, DbError> {
        self.deref().embed_unchanged(vectors, embedding_set)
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
    use cozo::{JsonData, MemStorage, ScriptMutability};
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

    const EXPECTED_FIXTURE_NODES_COMMON_NODE_COUNT: usize = 197;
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
        db.import_backup_with_embeddings(fixture_path)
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

    /// Until 2026-12-29 each batch of items to embed read all links, all embeddings and all items of
    /// a kind, so that the time to index grew with the square of the crate.
    #[test]
    fn read_pending_looks_every_row_up_by_its_key() -> Result<(), PlokeError> {
        let cozo_db = setup_db()?;
        cozo_db.ensure_default_relation_set()?;
        let params = BTreeMap::from([("items".to_string(), DataValue::List(Vec::new()))]);
        for ty in NodeType::primary_and_assoc_nodes() {
            let script = script_read_pending(ty, &EmbeddingSet::default());
            let plan = cozo_db
                .run_script(
                    &format!("::explain {{ {script} }}"),
                    params.clone(),
                    ScriptMutability::Immutable,
                )
                .map_err(DbError::from)?;
            let column = |name: &str| {
                let at = plan.headers.iter().position(|head| head == name);
                at.expect("a column of `::explain`")
            };
            let (op, table, joins) = (column("op"), column("ref"), column("joins_on"));
            let names = plan.rows.iter().filter_map(|row| row[table].get_str());
            let read = names.filter_map(|name| name.strip_prefix(':'));
            let read = read.sorted().collect_vec();
            let vectors = EmbeddingSet::default().rel_name.as_ref().replace('-', "_");
            let tables = [vectors.as_str(), "file_mod", ty.relation_str()];
            assert_eq!(read, tables.into_iter().sorted().collect_vec(), "{plan:?}");
            // A table that is read in full has no join, a `stored_mat_join`, or one on no column.
            let no_column = DataValue::Json(JsonData(serde_json::json!({})));
            let by_key = plan.rows.iter().filter(|row| {
                row[op].get_str() == Some("stored_prefix_join") && row[joins] != no_column
            });
            assert_eq!(by_key.count(), tables.len(), "{plan:?}");
        }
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

    /// A kind that is not in the list would have nothing around it, and so be left out of every search.
    #[test]
    fn going_up_starts_from_every_kind_of_item() {
        for kind in NodeType::primary_and_assoc_nodes()
            .into_iter()
            .chain([NodeType::Impl])
        {
            let (table, column) = (kind.relation_str(), kind.outer_column());
            let rule = format!(
                "outer_of[id, outer] := climbed[id], *{table}{{id, {column}: outer @ 'NOW'}}, outer != null\n"
            );
            assert!(ABOVE_WANTED_RULES.contains(&rule), "no rule for `{table}`");
        }
    }
}
