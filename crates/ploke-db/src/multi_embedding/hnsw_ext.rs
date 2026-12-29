use std::{collections::BTreeMap, ops::Deref as _};

use cozo::{DataValue, NamedRows, Num, ScriptMutability, UuidWrapper};
use itertools::Itertools;
use ploke_core::RetrievalScope;
use ploke_core::embeddings::EmbeddingSet;
use syn_parser::utils::LogStyle;
use tracing::{debug, info, instrument};
use uuid::Uuid;

use crate::{
    Database, DbError, EmbedDataVerbose, NodeType, QueryResult, TypedEmbedData,
    database::HNSW_SUFFIX,
    multi_embedding::{
        db_ext::{ABOVE_WANTED_RULES, EmbeddingExt, READ_LINKS_ONCE},
        schema::{EmbeddingSetExt, EmbeddingVector},
    },
    result::get_pos,
};

pub(crate) const HNSW_TARGET: &str = "hnsw-index";

/// How to search for one kind of item.
#[derive(Debug, Clone, Copy)]
pub struct KindSearch {
    pub ty: NodeType,
    pub ef: usize,
    pub max_hits: usize,
}

pub trait HnswExt {
    fn ensure_embedding_relation(&self, embedding_set: &EmbeddingSet) -> Result<(), DbError>;
    fn create_embedding_index(&self, embedding_set: &EmbeddingSet) -> Result<(), DbError>;
    fn hnsw_neighbors_for_type(
        &self,
        node_type: NodeType,
        embedding_set: &EmbeddingSet,
        k: usize,
        ef: usize,
    ) -> Result<Vec<(Uuid, String, DataValue)>, ploke_error::Error>;
    fn search_similar_for_set(
        &self,
        embedding_set: &EmbeddingSet,
        node_type: NodeType,
        scope: RetrievalScope,
        vector_query: Vec<f32>,
        k: usize,
        ef: usize,
        limit: usize,
        radius: Option<f64>,
    ) -> Result<EmbedDataVerbose, ploke_error::Error>;

    /// [`Self::search_similar_for_set`] for several kinds at once: one result for each of `kinds`, in order.
    /// The cost is about that of one kind.
    fn search_similar_kinds(
        &self,
        embedding_set: &EmbeddingSet,
        kinds: &[KindSearch],
        scope: RetrievalScope,
        vector_query: Vec<f32>,
        k: usize,
        radius: Option<f64>,
    ) -> Result<Vec<EmbedDataVerbose>, ploke_error::Error>;

    fn search_similar_for_set_test(
        &self,
        embedding_set: &EmbeddingSet,
        node_type: NodeType,
        scope: RetrievalScope,
        vector_query: Vec<f32>,
        k: usize,
        ef: usize,
        limit: usize,
        radius: Option<f64>,
    ) -> Result<EmbedDataVerbose, ploke_error::Error>;

    fn vec_to_param(vector_query: Vec<f32>) -> DataValue {
        let as_list = vector_query
            .into_iter()
            .map(|fl| {
                if (fl as f64).is_subnormal() {
                    1.0
                } else {
                    fl as f64
                }
            })
            .map(|fl| DataValue::Num(Num::Float(fl)))
            .collect_vec();
        DataValue::List(as_list)
    }

    fn is_hnsw_index_registered(&self, embedding_set: &EmbeddingSet) -> Result<bool, DbError>;

    fn create_index_warn(&self, enbedding_set: &EmbeddingSet) -> Result<(), ploke_error::Error>;
}

/// Does `work` while these rows of a table of embeddings are deleted, and puts them back.
///
/// Afterwards the table is as before, and its vector index has none of the rows: Cozo takes a row out of the index only
/// when it is deleted, and does not index what an import writes.
pub(crate) fn while_deleted(
    db: &cozo::Db<cozo::MemStorage>,
    table: &str,
    rows: NamedRows,
    work: impl FnOnce() -> Result<(), DbError>,
) -> Result<(), DbError> {
    if rows.rows.is_empty() {
        return work();
    }
    let place = |column| get_pos(&rows.headers, column);
    let (node_id, at) = (place("node_id")?, place("at")?);
    let keys = rows.rows.iter();
    let keys = keys.map(|row| DataValue::List(vec![row[node_id].clone(), row[at].clone()]));
    let params = BTreeMap::from([("keys".to_string(), DataValue::List(keys.collect()))]);
    let delete = format!("?[node_id, at] <- $keys :rm {table} {{ node_id, at }}");
    db.run_script(&delete, params, ScriptMutability::Mutable)
        .map_err(DbError::from)?;
    let done = work();
    db.import_relations(BTreeMap::from([(table.to_string(), rows)]))
        .map_err(DbError::from)?;
    done
}

impl HnswExt for cozo::Db<cozo::MemStorage> {
    fn ensure_embedding_relation(&self, embedding_set: &EmbeddingSet) -> Result<(), DbError> {
        if self.is_relation_registered(&embedding_set.rel_name)? {
            return Ok(());
        }

        let script = EmbeddingVector::script_create_from_set(embedding_set);
        self.run_script(&script, BTreeMap::new(), ScriptMutability::Mutable)
            .map(|_| ())
            .map_err(|err| DbError::EmbeddingScriptFailure {
                action: "create_embedding_relation",
                relation: embedding_set.rel_name.clone(),
                details: err.to_string(),
            })
    }

    fn create_embedding_index(&self, embedding_set: &EmbeddingSet) -> Result<(), DbError> {
        self.ensure_embedding_relation(embedding_set)?;

        let rel_name = embedding_set.rel_name.as_ref().replace('-', "_");
        let hnsw_suffix = HNSW_SUFFIX;

        let hnsw_index_rel_name = embedding_set.hnsw_rel_name();
        let dim = embedding_set.dims();

        // Only skip creation if the HNSW index relation already exists.
        if self
            .is_hnsw_index_registered(embedding_set)
            .map_err(|e| DbError::Cozo(e.to_string()))?
        {
            return Ok(());
        }
        tracing::info!(target: "cozo-script",
            "create new relation: '{hnsw_index_rel_name}'\nrel_name = '{rel_name}'\nhnsw_suffix = '{hnsw_suffix}'",
        );
        let script = format!(
            r#"
::hnsw create {hnsw_index_rel_name} {{
    fields: [vector],
    dim: {dim},
    dtype: F32,
    m: 32,
    ef_construction: 200,
    distance: L2
}}
"#
        );

        tracing::debug!(target: "cozo-script", "create_embedding_index script:\n{script}");

        // Cozo would index the whole history, with the vectors of deleted items and of code that was replaced.
        let past = format!(
            r#"
current[node_id, at] := *{rel_name}{{ node_id, at @ 'NOW' }}
?[{fields}] := *{rel_name}{{ {fields} }}, not current[node_id, at]
"#,
            fields = EmbeddingVector::script_fields()
        );
        let past = self
            .run_script(&past, BTreeMap::new(), ScriptMutability::Immutable)
            .map_err(DbError::from)?;
        while_deleted(self, &rel_name, past, || {
            self.run_script(&script, BTreeMap::new(), ScriptMutability::Mutable)
                .map(|_| ())
                .map_err(|err| {
                    tracing::error!(
                        target: "cozo-script",
                        "create_embedding_index error: {err}; script:\n{script}"
                    );
                    DbError::Cozo(err.to_string())
                })
        })
    }

    fn hnsw_neighbors_for_type(
        &self,
        node_type: NodeType,
        embedding_set: &EmbeddingSet,
        k: usize,
        ef: usize,
    ) -> Result<Vec<(Uuid, String, DataValue)>, ploke_error::Error> {
        let rel_name = node_type.relation_str();
        let embed_rel = embedding_set.rel_name.as_ref().replace('-', "_");

        let mut params = BTreeMap::new();
        params.insert("k".into(), DataValue::from(k as i64));
        params.insert("ef".into(), DataValue::from(ef as i64));
        params.insert(
            "embedding_set_id".into(),
            DataValue::from(embedding_set.hash_id().into_inner() as i64),
        );

        let script = format!(
            r#"
?[result_id, name, distance] :=
    *{embed_rel}{{ node_id: id, vector: v, embedding_set_id: set_id @ 'NOW' }},
    set_id = $embedding_set_id,
    ~{embed_rel}{hnsw_suffix}{{ node_id: result_id, embedding_set_id: idx_set, vector: found |
        query: v,
        k: $k,
        ef: $ef,
        bind_distance: distance
    }},
    idx_set = $embedding_set_id,
    *{embed_rel}{{ node_id: result_id, vector: found @ 'NOW' }},
    *{rel_name}{{ id: result_id, name @ 'NOW' }}
"#,
            embed_rel = embed_rel,
            hnsw_suffix = HNSW_SUFFIX,
            rel_name = rel_name,
        );

        tracing::debug!(
            target: "cozo-script",
            script = %script,
            rel = %rel_name,
            embed_rel = %embed_rel,
            k,
            ef,
            set_id = embedding_set.hash_id().into_inner()
        );
        let result = match self.run_script(&script, params, ScriptMutability::Immutable) {
            Ok(rows) => Ok(rows),
            Err(err) => {
                tracing::error!(
                    target: "cozo-script",
                    "hnsw_neighbors_for_type error: {err}; script:\n{script}"
                );
                if err.to_string().contains("hnsw_idx") {
                    Err(ploke_error::Error::Warning(
                        ploke_error::WarningError::PlokeDb(err.to_string()),
                    ))
                } else {
                    Err(DbError::Cozo(err.to_string()).into())
                }
            }
        }?;

        let mut neighbors = Vec::new();
        for row in result.rows {
            let id = match row.get(0) {
                Some(DataValue::Uuid(UuidWrapper(uuid))) => *uuid,
                _ => continue,
            };
            let name = row
                .get(1)
                .and_then(|v| v.get_str())
                .unwrap_or_default()
                .to_string();
            let dist = row.get(2).cloned().unwrap_or(DataValue::Null);
            neighbors.push((id, name, dist));
        }
        Ok(neighbors)
    }

    // TODO: Delete once this is actually working
    fn search_similar_for_set_test(
        &self,
        embedding_set: &EmbeddingSet,
        node_type: NodeType,
        _scope: RetrievalScope,
        vector_query: Vec<f32>,
        k: usize,
        ef: usize,
        limit: usize,
        radius: Option<f64>,
    ) -> Result<EmbedDataVerbose, ploke_error::Error> {
        let mut params = BTreeMap::new();
        params.insert("k".into(), DataValue::from(k as i64));
        params.insert("ef".into(), DataValue::from(ef as i64));
        params.insert("limit".into(), DataValue::from(limit as i64));
        params.insert("vector_query".into(), Self::vec_to_param(vector_query));
        params.insert(
            "embedding_set_id".into(),
            DataValue::from(embedding_set.hash_id().into_inner() as i64),
        );
        if let Some(radius) = radius {
            params.insert("radius".into(), DataValue::Num(Num::Float(radius)));
        }

        let rel = node_type.relation_str();
        let embed_rel = embedding_set.rel_name.as_ref().replace('-', "_");
        let radius_clause = if radius.is_some() {
            ",\n        radius: $radius,"
        } else {
            ","
        };
        let hnsw_rel = embedding_set.hnsw_rel_name();
        let p = |script: &str| -> Result<(), DbError> {
            let s = format!("::indices {}", script);
            info!("trying basic script:\n\t{}", s.log_magenta());
            let out = self
                .run_script(&s, BTreeMap::new(), ScriptMutability::Immutable)
                .map_err(DbError::from)
                .map(|r| format!("{r:?}\n"))?;
            debug!(%out);
            Ok(())
        };
        let pp = |script: &str| -> Result<(), DbError> {
            let s = script;
            info!("trying basic script:\n\t{}", s.log_magenta());
            let out = self
                .run_script(&s, BTreeMap::new(), ScriptMutability::Immutable)
                .map_err(DbError::from)
                .map(|r| format!("{r:?}\n"))?;
            debug!(%out);
            Ok(())
        };
        p(hnsw_rel.as_ref())?;
        p(embed_rel.as_ref())?;
        let const_with_embed = format!(
            r#"?[id, name, vector] := *const {{ name, id }}, *{embed_rel} {{node_id: id, vector }}"#
        );
        pp(&const_with_embed)?;
        let count_pending = self.count_pending_embeddings(embedding_set)?;
        info!(?count_pending);
        let script_count_vecs = format!("?[id] := *{embed_rel} {{node_id: id }}");
        pp(&script_count_vecs)?;
        pp("::relations")?;
        let script = format!(
            r#"
from_index[node_id, distance] :=
    ~{embed_rel}{hnsw_suffix}{{ node_id, embedding_set_id: set_id, vector |
        query: vec($vector_query),
        k: $k,
        ef: $ef{radius_clause}
        bind_distance: distance
    }},
    set_id = $embedding_set_id,
    *{embed_rel}{{ node_id, vector @ 'NOW' }}

has_embedding[id, name, distance] :=
    from_index[node_id, distance],
    *{rel}{{ id, name, tracking_hash: hash, span @ 'NOW' }},
    id == node_id

?[id, name, distance] :=
    has_embedding[id, name, distance]
:limit $limit
"#,
            embed_rel = embed_rel,
            hnsw_suffix = HNSW_SUFFIX,
            rel = rel,
            radius_clause = radius_clause,
        );
        debug!(hnsw_script = %script);

        let query_result = match self.run_script(&script, params, ScriptMutability::Immutable) {
            Ok(rows) => Ok(QueryResult::from(rows)),
            Err(err) => {
                if err.to_string().contains("hnsw_idx") {
                    Err(ploke_error::Error::Warning(
                        ploke_error::WarningError::PlokeDb(err.to_string()),
                    ))
                } else {
                    Err(DbError::Cozo(err.to_string()).into())
                }
            }
        };
        debug!(hnsw_query_result = ?query_result);
        let query_result = query_result?;

        let mut dist_vec = Vec::new();
        if let Some(dist_idx) = query_result.headers.iter().position(|h| h == "distance") {
            dist_vec.extend(
                query_result
                    .rows
                    .iter()
                    .filter_map(|row| row.get(dist_idx).and_then(|v| v.get_float())),
            );
        }

        let v = query_result.to_embedding_nodes()?;
        let typed_data = TypedEmbedData { v, ty: node_type };
        Ok(EmbedDataVerbose {
            typed_data,
            dist: dist_vec,
        })
    }

    fn search_similar_for_set(
        &self,
        embedding_set: &EmbeddingSet,
        node_type: NodeType,
        scope: RetrievalScope,
        vector_query: Vec<f32>,
        k: usize,
        ef: usize,
        limit: usize,
        radius: Option<f64>,
    ) -> Result<EmbedDataVerbose, ploke_error::Error> {
        let kind = KindSearch {
            ty: node_type,
            ef,
            max_hits: limit,
        };
        self.search_similar_kinds(embedding_set, &[kind], scope, vector_query, k, radius)
            .map(|mut found| found.remove(0))
    }

    fn search_similar_kinds(
        &self,
        embedding_set: &EmbeddingSet,
        kinds: &[KindSearch],
        scope: RetrievalScope,
        vector_query: Vec<f32>,
        k: usize,
        radius: Option<f64>,
    ) -> Result<Vec<EmbedDataVerbose>, ploke_error::Error> {
        let mut params = BTreeMap::new();
        params.insert("k".into(), DataValue::from(k as i64));
        params.insert("vector_query".into(), Self::vec_to_param(vector_query));
        params.insert(
            "embedding_set_id".into(),
            DataValue::from(embedding_set.hash_id().into_inner() as i64),
        );
        if let Some(radius) = radius {
            params.insert("radius".into(), DataValue::Num(Num::Float(radius)));
        }
        let scope_filter_clause = if let Some(namespace) = scope.namespace_filter() {
            params.insert(
                "scope_namespace".into(),
                DataValue::Uuid(UuidWrapper(namespace)),
            );
            ",\n    namespace == $scope_namespace"
        } else {
            ""
        };

        let embed_rel = embedding_set.rel_name.as_ref().replace('-', "_");
        let radius_clause = if radius.is_some() {
            ",\n        radius: $radius,"
        } else {
            ","
        };
        let index_rules = kinds
            .iter()
            .map(|kind| kind.ef.max(k))
            .unique()
            .map(|ef| {
                format!(
                    r#"
from_index_{ef}[node_id, distance] :=
    ~{embed_rel}{HNSW_SUFFIX}{{ node_id, embedding_set_id: set_id, vector |
        query: vec($vector_query),
        k: $k,
        ef: {ef}{radius_clause}
        bind_distance: distance
    }},
    set_id = $embedding_set_id,
    *{embed_rel}{{ node_id, vector @ 'NOW' }}
"#
                )
            })
            .join("");
        let hit_rules = kinds
            .iter()
            .map(|kind| {
                let (rel, ef) = (kind.ty.relation_str(), kind.ef.max(k));
                format!(
                    r#"
hit[id, name, hash, span, distance, kind] :=
    from_index_{ef}[id, distance],
    *{rel}{{ id, name, tracking_hash: hash, span @ 'NOW' }},
    kind = '{rel}'
"#
                )
            })
            .join("");
        let script = format!(
            r#"
{index_rules}
{hit_rules}
wanted[id] := hit[id, name, hash, span, distance, kind]
{ABOVE_WANTED_RULES}

?[id, name, file_path, file_hash, hash, span, namespace, distance, kind] :=
    hit[id, name, hash, span, distance, kind],
    above[id, mod_id],
    *file_mod {{ owner_id: mod_id, file_path, file_hash, namespace @ 'NOW'}}{scope_filter_clause}
:order distance
{READ_LINKS_ONCE}
"#
        );
        debug!(target: "cozo-script", hnsw_script = %script);

        let query_result = match self.run_script(&script, params, ScriptMutability::Immutable) {
            Ok(rows) => Ok(QueryResult::from(rows)),
            Err(err) => {
                if err.to_string().contains("hnsw_idx") {
                    Err(ploke_error::Error::Warning(
                        ploke_error::WarningError::PlokeDb(err.to_string()),
                    ))
                } else {
                    Err(DbError::Cozo(err.to_string()).into())
                }
            }
        };
        debug!(hnsw_query_result = ?query_result);
        let QueryResult { rows, headers } = query_result?;
        let kind_column = get_pos(&headers, "kind")?;
        let distance_column = get_pos(&headers, "distance")?;

        kinds
            .iter()
            .map(|kind| {
                let relation = kind.ty.relation_str();
                let of_kind = |row: &&Vec<DataValue>| row[kind_column].get_str() == Some(relation);
                let rows: Vec<_> = rows
                    .iter()
                    .filter(of_kind)
                    .take(kind.max_hits)
                    .cloned()
                    .collect();
                let distances = rows
                    .iter()
                    .filter_map(|row| row[distance_column].get_float());
                let dist = distances.collect();
                let headers = headers.clone();
                let v = QueryResult { rows, headers }.to_embedding_nodes()?;
                let typed_data = TypedEmbedData { v, ty: kind.ty };
                Ok(EmbedDataVerbose { typed_data, dist })
            })
            .collect()
    }

    #[instrument(
        skip(self),
        fields(?embedding_set, script_check_indices),
        level = "debug",
        ret
    )]
    fn is_hnsw_index_registered(&self, embedding_set: &EmbeddingSet) -> Result<bool, DbError> {
        // TODO: introspect ::indices output to avoid repeated creation; currently we
        // always attempt to create the index, but we still run the query to ensure the
        // script is valid under the current embedding schema.
        let hnsw_rel_name = embedding_set.hnsw_rel_name();
        let script_check_indices = format!("::indices {hnsw_rel_name}");
        let db_res = self
            .run_script(
                &script_check_indices,
                BTreeMap::new(),
                cozo::ScriptMutability::Immutable,
            )
            .map_err(DbError::from);
        let expect_err_msg = format!("Cannot find requested stored relation '{hnsw_rel_name}'");
        match db_res {
            // the script succeeds, finding the item in the database
            Ok(_) => Ok(true),
            // the script fails, with a message that the item is not found in the database
            Err(e) if e == DbError::Cozo(expect_err_msg) => Ok(false),
            // the script fails for some other reason
            Err(e) => Err(e),
        }
    }

    fn create_index_warn(&self, enbedding_set: &EmbeddingSet) -> Result<(), ploke_error::Error> {
        todo!()
    }
}

impl HnswExt for Database {
    fn search_similar_kinds(
        &self,
        embedding_set: &EmbeddingSet,
        kinds: &[KindSearch],
        scope: RetrievalScope,
        vector_query: Vec<f32>,
        k: usize,
        radius: Option<f64>,
    ) -> Result<Vec<EmbedDataVerbose>, ploke_error::Error> {
        self.deref()
            .search_similar_kinds(embedding_set, kinds, scope, vector_query, k, radius)
    }

    fn ensure_embedding_relation(&self, embedding_set: &EmbeddingSet) -> Result<(), DbError> {
        self.deref().ensure_embedding_relation(embedding_set)
    }

    fn create_embedding_index(&self, embedding_set: &EmbeddingSet) -> Result<(), DbError> {
        self.deref().create_embedding_index(embedding_set)
    }

    fn hnsw_neighbors_for_type(
        &self,
        node_type: NodeType,
        embedding_set: &EmbeddingSet,
        k: usize,
        ef: usize,
    ) -> Result<Vec<(Uuid, String, DataValue)>, ploke_error::Error> {
        self.deref()
            .hnsw_neighbors_for_type(node_type, embedding_set, k, ef)
    }

    fn search_similar_for_set(
        &self,
        embedding_set: &EmbeddingSet,
        node_type: NodeType,
        scope: RetrievalScope,
        vector_query: Vec<f32>,
        k: usize,
        ef: usize,
        limit: usize,
        radius: Option<f64>,
    ) -> Result<EmbedDataVerbose, ploke_error::Error> {
        self.deref().search_similar_for_set(
            embedding_set,
            node_type,
            scope,
            vector_query,
            k,
            ef,
            limit,
            radius,
        )
    }

    fn is_hnsw_index_registered(&self, embedding_set: &EmbeddingSet) -> Result<bool, DbError> {
        self.deref().is_hnsw_index_registered(embedding_set)
    }

    fn create_index_warn(&self, enbedding_set: &EmbeddingSet) -> Result<(), ploke_error::Error> {
        todo!()
    }

    fn search_similar_for_set_test(
        &self,
        embedding_set: &EmbeddingSet,
        node_type: NodeType,
        scope: RetrievalScope,
        vector_query: Vec<f32>,
        k: usize,
        ef: usize,
        limit: usize,
        radius: Option<f64>,
    ) -> Result<EmbedDataVerbose, ploke_error::Error> {
        self.deref().search_similar_for_set_test(
            embedding_set,
            node_type,
            scope,
            vector_query,
            k,
            ef,
            limit,
            radius,
        )
    }
}

#[cfg(test)]
pub(crate) use tests::init_tracing_once;

#[cfg(test)]
mod tests {
    use std::{
        cell::RefCell,
        collections::{BTreeMap, HashSet},
        sync::{Arc, Once},
    };

    use super::*;
    use cozo::{NamedRows, UuidWrapper};
    use ploke_core::CrateId;
    use ploke_error::Error;
    use ploke_test_utils::WS_FIXTURE_01_CANONICAL;
    use syn_parser::utils::LogStyle;
    use tracing::info;

    use crate::{
        create_index_primary,
        database::{ImmutQuery, to_uuid},
        log_script,
        multi_embedding::{
            schema::CozoEmbeddingSetExt,
            test_utils::{eprint_relations, setup_db, setup_empty_db},
        },
        run_script_params,
    };

    thread_local! {
        static TEST_TRACING_GUARD: RefCell<Option<ploke_test_utils::TestTracingGuard>> =
            RefCell::new(None);
    }

    static TEST_TRACING: Once = Once::new();
    pub(crate) fn init_tracing_once(target: &'static str, level: tracing::Level) {
        TEST_TRACING.call_once(|| {
            TEST_TRACING_GUARD.with(|guard| {
                *guard.borrow_mut() = Some(ploke_test_utils::init_test_tracing_with_target(
                    target, level,
                ));
            });
        });
    }

    fn log_step(header: &'static str, relation_name: &str) {
        tracing::info!(
            target: "cozo-script",
            "{}\n\t{}: {}",
            header.log_header(),
            "relation".log_step(),
            relation_name.log_magenta()
        );
    }

    /// Seed a handful of vectors for functions so HNSW queries can run against real data.
    fn seed_function_vectors(
        db: &Database,
        embedding_set: &EmbeddingSet,
        limit: usize,
    ) -> Result<Vec<Uuid>, Error> {
        let fetch_ids = format!(
            "?[id, name] := *function{{ id, name @ 'NOW' }} :limit {limit}",
            limit = limit
        );
        let rows = db
            .run_script(&fetch_ids, BTreeMap::new(), ScriptMutability::Immutable)
            .map_err(DbError::from)?;
        let ids: Vec<Uuid> = rows
            .rows
            .iter()
            .filter_map(|r| {
                if let DataValue::Uuid(UuidWrapper(u)) = r[0] {
                    Some(u)
                } else {
                    None
                }
            })
            .collect();
        assert!(
            !ids.is_empty(),
            "fixture should contain function ids for HNSW neighbors test"
        );

        let updates = ids
            .iter()
            .enumerate()
            .map(|(i, id)| {
                let val = (i as f64) + 0.1;
                embedding_set
                    .new_vector_with_node(*id, vec![val; embedding_set.dims() as usize])
                    .into_cozo_datavalue()
            })
            .collect::<Vec<_>>();
        let mut params = BTreeMap::new();
        params.insert("updates".to_string(), DataValue::List(updates));
        let put_vectors = embedding_set.script_put_vector_with_param_batch();
        db.run_script(&put_vectors, params, ScriptMutability::Mutable)
            .map_err(DbError::from)?;

        Ok(ids)
    }

    fn load_workspace_fixture_db() -> Result<Database, Error> {
        let db = Database::init_with_schema()?;
        let target_file = WS_FIXTURE_01_CANONICAL.checked_path()?.into_path();
        let prior_rels = db.prior_rels_for_plain_backup_import()?;
        db.import_from_backup(&target_file, &prior_rels)
            .map_err(DbError::from)?;
        db.ensure_compilation_unit_relations()
            .map_err(ploke_error::Error::from)?;
        create_index_primary(&db)?;
        Ok(db)
    }

    fn workspace_fixture_function_rows(db: &Database) -> Result<[(Uuid, Uuid); 2], Error> {
        let rows = db.raw_query(
            r#"
?[id, name, namespace] :=
    *function{id, name @ 'NOW'},
    *syntax_edge{source_id: mod_id, target_id: id, relation_kind: "Contains" @ 'NOW'},
    *file_mod{owner_id: mod_id, namespace @ 'NOW'}
"#,
        )?;

        let mut by_name = BTreeMap::new();
        for row in rows.rows {
            let id = match row.first() {
                Some(DataValue::Uuid(UuidWrapper(id))) => *id,
                other => {
                    return Err(Error::from(DbError::Cozo(format!(
                        "expected function id uuid, found {other:?}"
                    ))));
                }
            };
            let name = row
                .get(1)
                .and_then(DataValue::get_str)
                .ok_or_else(|| {
                    Error::from(DbError::Cozo(
                        "expected function name string in workspace fixture query".to_string(),
                    ))
                })?
                .to_string();
            let namespace = match row.get(2) {
                Some(DataValue::Uuid(UuidWrapper(namespace))) => *namespace,
                other => {
                    return Err(Error::from(DbError::Cozo(format!(
                        "expected namespace uuid, found {other:?}"
                    ))));
                }
            };
            by_name.insert(name, (id, namespace));
        }

        let root = by_name.remove("root_value").ok_or_else(|| {
            Error::from(DbError::Cozo(
                "missing root_value in workspace fixture".into(),
            ))
        })?;
        let nested = by_name.remove("nested_value").ok_or_else(|| {
            Error::from(DbError::Cozo(
                "missing nested_value in workspace fixture".into(),
            ))
        })?;
        Ok([root, nested])
    }

    #[test]
    // WARNING: This test verifies that if we rely on the old version of the embeddings stored in
    // the database under the "multi_embedding_*" flags we cannot load the old database due to the
    // way we do not expose the old chema under the new flags. Under the cfg flag combinations it
    // is impossible to load the old schema.
    //
    // NOTE: Keeping this just so we don't try to do the same thing again in the future.
    fn test_is_hnsw_index_registered() -> Result<(), Error> {
        // init_tracing_once("cozo-script", tracing::Level::INFO);
        let cozo_db = setup_db()?;
        let db = Database::new(cozo_db);

        let embedding_set = EmbeddingSet::default();
        let db_res = db.is_hnsw_index_registered(&embedding_set);
        eprint_relations(&db)?;

        let relation = embedding_set.rel_name().as_ref();
        log_step("create vector-unique relation", relation);
        let db_ret = db.create_embedding_index(&embedding_set);
        info!(create_vector_rel = ?db_ret);

        log_step("check for previous hnsw indices per type", "primary nodes");

        let legacy_node_script = script_get_legacy_node_embeddings();
        log_script!(
            "get vector embeddings from 'embedding' field",
            "primary nodes",
            legacy_node_script
        );
        let rows_result = db
            .run_script(
                &legacy_node_script,
                BTreeMap::new(),
                ScriptMutability::Immutable,
            )
            .map_err(DbError::from);
        let expected_err =
            DbError::Cozo("stored relation 'function' does not have field 'embedding'".to_string());
        let rows = match rows_result {
            // unexpectedly passing (at time of writing, we do not migrate and use cfg flags to
            // keep the legacy vs multi_embedding schema isolated in different builds)
            Ok(r) => r,
            // expected error, doesn't find legacy "embedding" field with new "multi_embedding"
            // cfg active
            Err(e) if e == expected_err => return Ok(()),
            // unexpected error
            Err(e) => return Err(Error::from(e)),
        };

        let mut updates_data: Vec<DataValue> = Vec::new();
        for row in rows.into_iter() {
            let id = row[0].to_owned();
            let ev = row[1].to_owned();
            if !matches!(id, DataValue::Uuid(_)) {
                tracing::error!("expected id to be of DataValue::Uuid(_) type, found: {id:?}");
                panic!();
            } else if !matches!(ev, DataValue::Vec(_)) {
                tracing::error!("expected ev to be of DataValue::Vec(_) type, found: {ev:?}");
                panic!();
            }
            let set_id = DataValue::Num(Num::Int(embedding_set.hash_id().into_inner() as i64));
            updates_data.push(DataValue::List(vec![id, set_id, ev]));
        }
        let params = BTreeMap::from([("updates".to_string(), DataValue::List(updates_data))]);
        let put_vectors_batch = embedding_set.script_put_vector_with_param_batch();
        run_script_params!(
            db,
            cozo::ScriptMutability::Mutable,
            "Testing Script:",
            "put vector embeddings batch with params",
            &put_vectors_batch,
            params
        )?;

        Ok(())
    }

    #[test]
    fn hnsw_neighbors_for_type_roundtrip() -> Result<(), Error> {
        // init_tracing_once("cozo-script", tracing::Level::DEBUG);
        // Use fixture DB with multi-embedding schema and default embedding set.
        let cozo_db = setup_db()?;
        let db = Database::new(cozo_db);

        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let embedding_set = db.with_active_set(|set| set.clone())?;

        // Ensure vector relation exists.
        db.ensure_embedding_relation(&embedding_set)?;

        // Take a couple of function ids to seed vectors.
        let fetch_ids = r#"?[id, name] := *function{ id, name @ 'NOW' } :limit 3"#;
        let rows = db
            .run_script(fetch_ids, BTreeMap::new(), ScriptMutability::Immutable)
            .map_err(DbError::from)?;
        let ids: Vec<Uuid> = rows
            .rows
            .iter()
            .filter_map(|r| {
                if let DataValue::Uuid(UuidWrapper(u)) = r[0] {
                    Some(u)
                } else {
                    None
                }
            })
            .collect();
        assert!(
            !ids.is_empty(),
            "fixture should contain function ids for HNSW neighbors test"
        );

        let db_res = db.is_hnsw_index_registered(&embedding_set)?;
        info!(is_hnsw_index_registered_before = ?db_res);
        assert!(!db_res, "Expect hnsw index is not registered initially.");

        // Insert vectors for these ids.
        let updates = ids
            .iter()
            .enumerate()
            .map(|(i, id)| {
                let val = (i as f64) + 0.1;
                embedding_set
                    .new_vector_with_node(*id, vec![val; embedding_set.dims() as usize])
                    .into_cozo_datavalue()
            })
            .collect::<Vec<_>>();
        let mut params = BTreeMap::new();
        params.insert("updates".to_string(), DataValue::List(updates));
        let put_vectors = embedding_set.script_put_vector_with_param_batch();
        db.run_script(&put_vectors, params, ScriptMutability::Mutable)
            .map_err(DbError::from)?;

        // Create the HNSW index and query neighbors.
        // Create HNSW index manually to capture parse errors.
        let rel_name_index = embedding_set.rel_name.as_ref().replace('-', "_");
        let index_script = format!(
            r#"
::hnsw create {rel_name}{hnsw_suffix} {{
    fields: [vector],
    dim: {dim},
    dtype: F32,
    m: 32,
    ef_construction: 200,
    distance: L2
}}
"#,
            rel_name = rel_name_index,
            hnsw_suffix = HNSW_SUFFIX,
            dim = embedding_set.dims()
        );
        db.run_script(&index_script, BTreeMap::new(), ScriptMutability::Mutable)
            .unwrap_or_else(|e| {
                panic!("failed to create hnsw index: {e}\nscript:\n{index_script}")
            });

        let db_res = db.is_hnsw_index_registered(&embedding_set)?;
        info!(is_hnsw_index_registered_after = ?db_res);
        assert!(
            db_res,
            "Expect hnsw index is registered after running create script"
        );

        // Manually run the neighbors script to surface parser errors directly.
        let rel_name = NodeType::Function.relation_str();
        let embed_rel = embedding_set.rel_name.as_ref().replace('-', "_");
        let mut params = BTreeMap::new();
        params.insert("k".into(), DataValue::from(2i64));
        params.insert("ef".into(), DataValue::from(10i64));
        params.insert(
            "embedding_set_id".into(),
            DataValue::from(embedding_set.hash_id().into_inner() as i64),
        );
        let script = format!(
            r#"
?[result_id, name, distance] :=
    *{embed_rel}{{ node_id: id, vector: v, embedding_set_id: set_id @ 'NOW' }},
    set_id = $embedding_set_id,
    ~{embed_rel}{hnsw_suffix}{{ node_id: result_id, embedding_set_id: idx_set |
        query: v,
        k: $k,
        ef: $ef,
        bind_distance: distance
    }},
    idx_set = $embedding_set_id,
    *{rel_name}{{ id: result_id, name @ 'NOW' }}
"#,
            embed_rel = embed_rel,
            hnsw_suffix = HNSW_SUFFIX,
            rel_name = rel_name
        );
        let rows = match db.run_script(&script, params, ScriptMutability::Immutable) {
            Ok(r) => r,
            Err(e) => panic!("hnsw neighbor script failed: {e}\nscript:\n{script}"),
        };

        assert!(
            !rows.rows.is_empty(),
            "expected neighbors for functions with inserted vectors"
        );

        Ok(())
    }

    #[test]
    fn hnsw_neighbors_for_type_api_roundtrip() -> Result<(), Error> {
        // init_tracing_once("cozo-script", tracing::Level::DEBUG);
        let cozo_db = setup_db()?;
        let db = Database::new(cozo_db);
        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let embedding_set = db.with_active_set(|set| set.clone())?;

        // Prepare embeddings and index using the public API.
        db.ensure_embedding_relation(&embedding_set)?;
        tracing::info!(target: "cozo-script", "seed vectors for functions");
        let seeded_ids = seed_function_vectors(&db, &embedding_set, 4)?;
        tracing::info!(target: "cozo-script", "seeded ids: {:?}", seeded_ids);
        tracing::info!(target: "cozo-script", "create hnsw index");
        db.create_embedding_index(&embedding_set)?;
        tracing::info!(target: "cozo-script", "invoke hnsw_neighbors_for_type");

        let neighbors = match db.hnsw_neighbors_for_type(NodeType::Function, &embedding_set, 2, 10)
        {
            Ok(n) => n,
            Err(err) => {
                // Mirror the method's script so failures print a runnable query.
                let rel_name = NodeType::Function.relation_str();
                let embed_rel = embedding_set.rel_name.as_ref().replace('-', "_");
                let mut params = BTreeMap::new();
                params.insert("k".into(), DataValue::from(2i64));
                params.insert("ef".into(), DataValue::from(10i64));
                params.insert(
                    "embedding_set_id".into(),
                    DataValue::from(embedding_set.hash_id().into_inner() as i64),
                );
                let script = format!(
                    r#"
?[result_id, name, distance] :=
    *{embed_rel}{{ node_id: id, vector: v, embedding_set_id: set_id @ 'NOW' }},
    set_id = $embedding_set_id,
    ~{embed_rel}{hnsw_suffix}{{ node_id: result_id, embedding_set_id: idx_set |
        query: v,
        k: $k,
        ef: $ef,
        bind_distance: distance
    }},
    idx_set = $embedding_set_id,
    *{rel_name}{{ id: result_id, name @ 'NOW' }}
"#,
                    embed_rel = embed_rel,
                    hnsw_suffix = HNSW_SUFFIX,
                    rel_name = rel_name
                );
                let manual = db.run_script(&script, params, ScriptMutability::Immutable);
                panic!(
                    "hnsw_neighbors_for_type failed: {err:?}\nscript:\n{script}\nmanual run result: {manual:?}"
                );
            }
        };

        let seeded: HashSet<Uuid> = seeded_ids.into_iter().collect();
        assert!(
            !neighbors.is_empty(),
            "expected at least one neighbor row from hnsw_neighbors_for_type"
        );
        assert!(
            neighbors.iter().any(|(id, _, _)| seeded.contains(id)),
            "neighbor ids should come from seeded function vectors"
        );

        Ok(())
    }

    #[test]
    fn search_similar_for_set_returns_expected_neighbors() -> Result<(), Error> {
        // init_tracing_once("cozo-script", tracing::Level::DEBUG);
        let cozo_db = setup_db()?;
        let db = Database::new(cozo_db);
        let embedding_set = db.active_embedding_set.clone();

        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let embedding_set = db.with_active_set(|set| set.clone())?;
        db.ensure_embedding_relation(&embedding_set)?;
        let seeded_ids = seed_function_vectors(&db, &embedding_set, 4)?;

        let before_is_index_registered = db.is_hnsw_index_registered(&embedding_set)?;
        info!(?before_is_index_registered);

        db.create_embedding_index(&embedding_set)?;

        let after_is_index_registered = db.is_hnsw_index_registered(&embedding_set)?;
        info!(?after_is_index_registered);

        let dims = embedding_set.dims() as usize;
        let query_vector = vec![0.1f32; dims];
        let k = 3;
        let ef = 10;
        let limit = 3;

        let result = db.search_similar_for_set(
            &embedding_set,
            NodeType::Function,
            RetrievalScope::LoadedWorkspace,
            query_vector.clone(),
            k,
            ef,
            limit,
            None,
        )?;

        let seeded: HashSet<Uuid> = seeded_ids.iter().copied().collect();
        assert!(
            !result.typed_data.v.is_empty(),
            "expected search_similar_for_set to return neighbors"
        );
        assert_eq!(
            result.typed_data.ty,
            NodeType::Function,
            "typed_data should indicate function nodes"
        );
        assert_eq!(
            result.typed_data.v.len(),
            result.dist.len(),
            "distance vector should align with returned nodes"
        );
        assert!(result.dist.len() <= limit, "results should respect limit");
        assert!(
            result
                .typed_data
                .v
                .iter()
                .all(|row| seeded.contains(&row.id)),
            "returned ids should come from seeded vectors"
        );
        assert!(
            result.dist.iter().copied().fold(f64::INFINITY, f64::min) < 1e-6,
            "closest neighbor should match the query vector"
        );

        let radius = Some(0.5);
        let radius_result = db.search_similar_for_set(
            &embedding_set,
            NodeType::Function,
            RetrievalScope::LoadedWorkspace,
            query_vector,
            k,
            ef,
            limit,
            radius,
        )?;

        assert!(
            radius_result.typed_data.v.len() == 1,
            "radius filter should reduce to the exact match neighbor"
        );
        assert!(
            radius_result.dist.first().map(|d| d.abs()).unwrap_or(1.0) < 1e-6,
            "radius-filtered neighbor should have near-zero distance"
        );

        Ok(())
    }

    #[test]
    fn search_similar_kinds_gives_what_each_kind_gives_alone() -> Result<(), Error> {
        let db = Database::new(setup_db()?);
        let embedding_set = db.with_active_set(|set| set.clone())?;
        db.ensure_embedding_relation(&embedding_set)?;
        let functions = seed_function_vectors(&db, &embedding_set, 4)?;

        let dims = embedding_set.dims() as usize;
        let rows = db
            .raw_query("?[id] := *struct{ id @ 'NOW' } :limit 2")?
            .rows;
        let structs: Vec<Uuid> = rows
            .iter()
            .map(|row| to_uuid(&row[0]))
            .collect::<Result<_, _>>()?;
        assert_eq!(structs.len(), 2);
        let vectors = structs.iter().map(|id| {
            embedding_set
                .new_vector_with_node(*id, vec![0.2; dims])
                .into_cozo_datavalue()
        });
        let params = BTreeMap::from([("updates".to_string(), DataValue::List(vectors.collect()))]);
        let put_vectors = embedding_set.script_put_vector_with_param_batch();
        db.run_script(&put_vectors, params, ScriptMutability::Mutable)
            .map_err(DbError::from)?;
        db.create_embedding_index(&embedding_set)?;

        let search = |kinds: &[KindSearch]| {
            let scope = RetrievalScope::LoadedWorkspace;
            db.search_similar_kinds(&embedding_set, kinds, scope, vec![0.1; dims], 6, None)
        };
        let kind = |ty, ef, max_hits| KindSearch { ty, ef, max_hits };
        // One function fewer than there are, so that the limit counts for this kind only
        let kinds = [
            kind(NodeType::Struct, 10, 6),
            kind(NodeType::Function, 20, 3),
            kind(NodeType::Enum, 10, 6),
        ];
        let together = search(&kinds)?;
        let ids = |found: &EmbedDataVerbose| {
            let rows = found.typed_data.v.iter();
            rows.map(|row| row.id).collect::<HashSet<_>>()
        };

        assert_eq!(together.len(), 3);
        assert_eq!(ids(&together[0]), structs.into_iter().collect());
        assert_eq!(together[1].typed_data.v.len(), 3);
        assert!(ids(&together[1]).iter().all(|id| functions.contains(id)));
        assert!(together[2].typed_data.v.is_empty());
        for (kind, found) in kinds.iter().zip(&together) {
            let alone = search(&[*kind])?.remove(0);
            assert_eq!(found.typed_data.ty, kind.ty);
            assert_eq!(ids(found), ids(&alone));
            assert_eq!(found.dist, alone.dist);
        }
        Ok(())
    }

    /// Cozo links equal vectors to each other only, 64 at most for each. A larger group is an island:
    /// what is added near it gets no link that leads to it. `ash` has six such groups.
    #[test]
    #[ignore = "known gap: more than 64 equal vectors hide other items (vector-index-wren.md)"]
    fn equal_vectors_do_not_hide_other_items() -> Result<(), Error> {
        let db = Database::new(setup_db()?);
        let embedding_set = db.with_active_set(|set| set.clone())?;
        db.create_embedding_index(&embedding_set)?;
        let dims = embedding_set.dims() as usize;
        let own_vector = |place: usize| {
            let mut vector = vec![0.1; dims];
            vector[place] = 1.0;
            vector
        };
        let equal = (0..70).map(|_| (Uuid::new_v4(), vec![0.1; dims]));
        db.update_embeddings_batch(equal.collect())?;
        let others: Vec<_> = (0..5).map(|at| (Uuid::new_v4(), own_vector(at))).collect();
        db.update_embeddings_batch(others.clone())?;

        let script = format!(
            "?[id] := ~{}{HNSW_SUFFIX}{{node_id: id | query: vec($query), k: 160, ef: 160, radius: 0.01}}",
            embedding_set.rel_name()
        );
        let lost = others.iter().filter(|(id, vector)| {
            let query = <Database as HnswExt>::vec_to_param(vector.clone());
            let params = BTreeMap::from([("query".to_string(), query)]);
            let found = db.run_script(&script, params, ScriptMutability::Immutable);
            let rows = found.expect("the index is searched").rows;
            !rows.contains(&vec![DataValue::Uuid(UuidWrapper(*id))])
        });
        assert_eq!(lost.count(), 0, "items not found by their own vector");
        Ok(())
    }

    #[test]
    fn an_item_is_not_found_by_a_vector_that_was_replaced() -> Result<(), Error> {
        let db = Database::new(setup_db()?);
        let embedding_set = db.with_active_set(|set| set.clone())?;
        db.create_embedding_index(&embedding_set)?;
        let dims = embedding_set.dims() as usize;
        let rows = db
            .raw_query("?[id] := *function{ id @ 'NOW' } :limit 1")?
            .rows;
        let id = to_uuid(&rows[0][0])?;
        db.update_embeddings_batch(vec![(id, vec![0.1; dims])])?;
        db.update_embeddings_batch(vec![(id, vec![0.9; dims])])?;

        let search = |query: f32| {
            let scope = RetrievalScope::LoadedWorkspace;
            let (function, query) = (NodeType::Function, vec![query; dims]);
            db.search_similar_for_set(&embedding_set, function, scope, query, 3, 10, 3, Some(0.5))
        };
        assert_eq!(search(0.9)?.typed_data.v.len(), 1);
        assert_eq!(search(0.1)?.typed_data.v.len(), 0);
        Ok(())
    }

    #[test]
    fn search_similar_for_set_specific_crate_scope_filters_before_limit() -> Result<(), Error> {
        let db = load_workspace_fixture_db()?;
        let embedding_set = db.with_active_set(|set| set.clone())?;
        db.ensure_embedding_relation(&embedding_set)?;

        let [(root_id, root_namespace), (nested_id, nested_namespace)] =
            workspace_fixture_function_rows(&db)?;

        let exact_match = embedding_set
            .new_vector_with_node(root_id, vec![0.0; embedding_set.dims() as usize])
            .into_cozo_datavalue();
        let in_scope_match = embedding_set
            .new_vector_with_node(nested_id, vec![0.1; embedding_set.dims() as usize])
            .into_cozo_datavalue();
        let mut params = BTreeMap::new();
        params.insert(
            "updates".to_string(),
            DataValue::List(vec![exact_match, in_scope_match]),
        );
        let put_vectors = embedding_set.script_put_vector_with_param_batch();
        db.run_script(&put_vectors, params, ScriptMutability::Mutable)
            .map_err(DbError::from)?;
        db.create_embedding_index(&embedding_set)?;

        let unscoped = db.search_similar_for_set(
            &embedding_set,
            NodeType::Function,
            RetrievalScope::LoadedWorkspace,
            vec![0.0; embedding_set.dims() as usize],
            2,
            10,
            1,
            None,
        )?;
        assert_eq!(
            unscoped.typed_data.v.len(),
            1,
            "unscoped limit=1 should truncate to one hit"
        );
        assert_eq!(
            unscoped.typed_data.v[0].id, root_id,
            "unscoped search should prefer the stronger out-of-scope vector before limit"
        );
        assert_eq!(
            unscoped.typed_data.v[0].namespace, root_namespace,
            "unscoped search should expose the out-of-scope namespace"
        );

        let scoped = db.search_similar_for_set(
            &embedding_set,
            NodeType::Function,
            RetrievalScope::SpecificCrate(CrateId::new(nested_namespace)),
            vec![0.0; embedding_set.dims() as usize],
            2,
            10,
            1,
            None,
        )?;
        assert_eq!(
            scoped.typed_data.v.len(),
            1,
            "scoped limit=1 should still return one hit"
        );
        assert_eq!(
            scoped.typed_data.v[0].id, nested_id,
            "crate scope must be applied before the final dense :limit truncation"
        );
        assert_eq!(
            scoped.typed_data.v[0].namespace, nested_namespace,
            "scoped result should stay inside the requested crate namespace"
        );

        Ok(())
    }

    fn script_get_legacy_node_embeddings() -> String {
        // let legacy_embeddings_script_rhs = EMBEDDABLE_NODES_NOW_LEGACY_RHS.clone();
        // let legacy_fields = NodeType::LEGACY_EMBEDDABLE_NODE_FIELDS;
        // let legacy_nodes_rule = format_args!("legacy_nodes[id, embedding] := ( {legacy_embeddings_script_rhs} ), !is_null(embedding)");
        let script = format!(
            r#"
 legacy_nodes[id, embedding] := (  *function {{id, name, span, tracking_hash, embedding  @ 'NOW' }} or  *const {{id, name, span,
tracking_hash @ 'NOW' }} or  *enum {{id, name, span, tracking_hash, embedding  @ 'NOW' }} or  *macro
{{id, name, span, tracking_hash, embedding  @ 'NOW' }} or  *module {{id, name, span, tracking_hash,
embedding  @ 'NOW' }} or  *static {{id, name, span, tracking_hash, embedding  @ 'NOW' }} or  *struct
{{id, name, span, tracking_hash, embedding  @ 'NOW' }} or  *trait {{id, name, span, tracking_hash,
embedding  @ 'NOW' }} or  *type_alias {{id, name, span, tracking_hash, embedding  @ 'NOW' }} or *union
{{id, name, span, tracking_hash, embedding  @ 'NOW' }} ), !is_null(embedding)

        ?[id, embedding] := legacy_nodes[id, embedding]
        "#
        );
        script
    }
    #[test]
    fn test_load_db() -> Result<(), Error> {
        use crate::create_index_primary;
        use crate::multi_embedding::{db_ext::EmbeddingExt, hnsw_ext::HnswExt};
        use ploke_test_utils::FIXTURE_NODES_CANONICAL;
        use tracing::{Level, error};

        // init_tracing_once(HNSW_TARGET, Level::TRACE);
        info!(target: HNSW_TARGET, "starting test: test_load_db");

        let db = Database::init_with_schema()?;
        // use default active embedding set of sentence-transformers...

        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let embedding_set = db.with_active_set(|set| set.clone())?;

        // clear hnsw relations before importing from backup (as specified by cozo docs)
        // TODO: needs citation for cozo docs
        let hnsw_rel = embedding_set.hnsw_rel_name();
        let script_clear_hnsw = format!("::hnsw drop {hnsw_rel}");

        let remove_hnsw_result = db.raw_query_mut(&script_clear_hnsw);
        info!(target: HNSW_TARGET, ?remove_hnsw_result);
        if let Err(err) = remove_hnsw_result {
            let err_msg = err.to_string();
            let expected_missing = err_msg.contains("Cannot find requested stored relation");
            let expected_read_only = err_msg.contains("Cannot remove index in read-only mode");
            if expected_missing || expected_read_only {
                info!(
                    target: HNSW_TARGET,
                    "skipping drop failure, expected condition: {err_msg}"
                );
            } else {
                return Err(err.into());
            }
        }

        let target_file = FIXTURE_NODES_CANONICAL.checked_path()?.into_path();
        let prior_rels_vec = db
            .prior_rels_for_plain_backup_import()
            .inspect_err(|e| error!(target: HNSW_TARGET, "{e:#?}"))?;
        let prior_rels_string = format!("{prior_rels_vec:#?}");
        info!(target: HNSW_TARGET, %prior_rels_string);
        db.import_from_backup(&target_file, &prior_rels_vec)
            .expect("the database to be imported without errors");
        db.ensure_compilation_unit_relations()
            .expect("compilation_unit relations after backup import");
        // .map_err(DbError::from)
        // .map_err(ploke_error::Error::from)?;

        // TODO: put the embeddings setup into create_index_primary, then make create_index_primary
        // a method on the database (if possible, weird with Arc)
        create_index_primary(&db)?;

        let embedding_set = ploke_core::embeddings::EmbeddingSet::default();

        // let r1 = db.create_embedding_set_relation();
        // tracing::info!(create_embedding_set_relation = ?r1);
        // r1?;

        let r1 = db.ensure_embedding_set_relation();
        tracing::info!(create_embedding_set_relation = ?r1);
        r1?;

        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let active_embedding_set = db.with_active_set(|set| set.clone())?;
        let r2 = db.ensure_embedding_relation(&active_embedding_set);
        tracing::info!(ensure_embedding_relation = ?r2);
        r2?;

        let r3 = db.create_embedding_index(&active_embedding_set);
        tracing::info!(create_embedding_index = ?r3);
        r3?;

        Ok(())
    }

    fn helper_load_db() -> Result<Database, Error> {
        use crate::create_index_primary;
        use crate::multi_embedding::{db_ext::EmbeddingExt, hnsw_ext::HnswExt};
        use ploke_test_utils::FIXTURE_NODES_CANONICAL;

        let db = Database::init_with_schema()?;
        let target_file = FIXTURE_NODES_CANONICAL.checked_path()?.into_path();
        let prior_rels_vec = db.prior_rels_for_plain_backup_import()?;
        db.import_from_backup(&target_file, &prior_rels_vec)
            .map_err(DbError::from)
            .map_err(ploke_error::Error::from)?;
        db.ensure_compilation_unit_relations()
            .map_err(ploke_error::Error::from)?;

        // TODO: put the embeddings setup into create_index_primary, then make create_index_primary
        // a method on the database (if possible, weird with Arc)
        create_index_primary(&db)?;
        Ok(db)
    }

    #[test]
    fn test_something() -> Result<(), Error> {
        // init_tracing_once("cozo-script", tracing::Level::INFO);
        let db = helper_load_db()?;

        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let embedding_set = db.with_active_set(|set| set.clone())?;

        let rel = NodeType::Const.relation_str();
        let embed_rel = embedding_set.hnsw_rel_name();
        let run_query_with_count = |script: &str| -> Result<(), Error> {
            info!(%script);
            let r = db.raw_query(script)?;
            let count = r.rows.len();
            let headers = &r.headers;
            info!(%count, ?headers);
            Ok(())
        };

        let basic_fields = "id, name, hash, span";
        let basic_batch = format!(
            "batch[{basic_fields}] := *{rel} {{ id, name, tracking_hash: hash, span @ 'NOW'  }}"
        );
        let last_line = format!("?[{basic_fields}] := batch[{basic_fields}]");

        let basic_query = format!(
            r#"
    {basic_batch}
    {last_line}
    "#
        );
        // try basic query
        run_query_with_count(&basic_query)?;

        let ancestor_script = format!(
            r#"
 parent_of[child, parent] := *syntax_edge{{source_id: parent, target_id: child, relation_kind: "Contains" @ 'NOW'}}

 ancestor[desc, asc] := parent_of[desc, asc]
 ancestor[desc, asc] := parent_of[desc, intermediate], ancestor[intermediate, asc]
    "#
        );
        let is_root_module_script = format!(
            r#"
 is_root_module[id] := *module{{id @ 'NOW' }}, *file_mod {{owner_id: id @ 'NOW'}}
    "#
        );
        // let basic_with_ancestor = format!();

        let batch_with_ancestor = format!(
            r#"
 batch[id, name, file_path, file_hash, hash, span, namespace, distance] :=
*{rel}{{ id, name, tracking_hash: hash, span @ 'NOW' }},
ancestor[id, mod_id],
is_root_module[mod_id],
*file_mod {{ owner_id: mod_id, file_path, file_hash, namespace @ 'NOW'}}
    "#
        );

        let basic_batch_with_anc = format!(
            r#"
    {ancestor_script}
    {is_root_module_script}
    {basic_batch}
    {last_line}
    "#
        );
        run_query_with_count(&basic_batch_with_anc)?;

        Ok(())
    }
}
