use std::{collections::BTreeMap, ops::Deref as _};

use cozo::{DataValue, Num, ScriptMutability, UuidWrapper};
use itertools::Itertools;
use ploke_core::RetrievalScope;
use ploke_core::embeddings::EmbeddingSet;
use syn_parser::utils::LogStyle;
use tracing::{debug, info, instrument};
use uuid::Uuid;

use crate::{
    Database, DbError, NodeType, QueryResult, SearchHit,
    database::HNSW_SUFFIX,
    multi_embedding::{
        db_ext::{ABOVE_WANTED_RULES, COMPUTE_ONCE, EmbeddingExt},
        schema::{EmbeddingSetExt, EmbeddingVector},
        vector_index::{VectorIndex, nearest_items},
    },
    result::get_pos,
};

pub(crate) const HNSW_TARGET: &str = "hnsw-index";

/// How to search for one kind of item.
#[derive(Debug, Clone, Copy)]
pub struct KindSearch {
    pub ty: NodeType,
    /// A setting of the vector index, which a search does not use now.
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
    ) -> Result<Vec<SearchHit>, ploke_error::Error>;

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
    ) -> Result<Vec<Vec<SearchHit>>, ploke_error::Error>;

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

        // Only skip creation if the HNSW index relation already exists.
        if self.is_hnsw_index_registered(embedding_set)? {
            return Ok(());
        }
        let index = VectorIndex::of(self, embedding_set.rel_name.as_ref());
        index.create(embedding_set.dims())
    }

    fn hnsw_neighbors_for_type(
        &self,
        node_type: NodeType,
        embedding_set: &EmbeddingSet,
        k: usize,
        ef: usize,
    ) -> Result<Vec<(Uuid, String, DataValue)>, ploke_error::Error> {
        let rel_name = node_type.relation_str();

        let mut params = BTreeMap::new();
        params.insert("k".into(), DataValue::from(k as i64));
        params.insert("ef".into(), DataValue::from(ef as i64));
        params.insert(
            "embedding_set_id".into(),
            DataValue::from(embedding_set.hash_id().into_inner() as i64),
        );

        let index = VectorIndex::of(self, embedding_set.rel_name.as_ref());
        let near = index.rule_of_neighbors("near", "ef: $ef,");
        let script = format!(
            r#"
{near}
?[result_id, name, distance] :=
    near[result_id, distance],
    *{rel_name}{{ id: result_id, name @ 'NOW' }}
"#
        );

        tracing::debug!(
            target: "cozo-script",
            script = %script,
            rel = %rel_name,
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
                if !self.is_hnsw_index_registered(embedding_set)? {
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
    ) -> Result<Vec<SearchHit>, ploke_error::Error> {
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
    ) -> Result<Vec<Vec<SearchHit>>, ploke_error::Error> {
        let query = Self::vec_to_param(vector_query);
        let near = match nearest_items(self, embedding_set, query, k, radius) {
            Ok(near) => near.into_iter(),
            Err(err) if !self.is_relation_registered(&embedding_set.rel_name)? => {
                let warning = ploke_error::WarningError::PlokeDb(err.to_string());
                return Err(ploke_error::Error::Warning(warning));
            }
            Err(err) => return Err(err.into()),
        };
        let near = near.map(|(id, distance)| {
            let id = DataValue::Uuid(UuidWrapper(id));
            DataValue::List(vec![id, DataValue::from(distance)])
        });
        let mut params = BTreeMap::from([("near".to_string(), DataValue::List(near.collect()))]);
        let scope_filter_clause = if let Some(namespace) = scope.namespace_filter() {
            params.insert(
                "scope_namespace".into(),
                DataValue::Uuid(UuidWrapper(namespace)),
            );
            ",\n    namespace == $scope_namespace"
        } else {
            ""
        };

        let hit_rules = kinds
            .iter()
            .map(|kind| {
                let rel = kind.ty.relation_str();
                format!(
                    r#"
hit[id, distance, kind] :=
    near[id, distance],
    *{rel}{{ id @ 'NOW' }},
    kind = '{rel}'
"#
                )
            })
            .join("");
        let script = format!(
            r#"
near[id, distance] <- $near
{hit_rules}
wanted[id] := hit[id, distance, kind]
{ABOVE_WANTED_RULES}

?[id, namespace, distance, kind] :=
    hit[id, distance, kind],
    above[id, mod_id],
    *file_mod {{ owner_id: mod_id, namespace @ 'NOW'}}{scope_filter_clause}
:order distance
{COMPUTE_ONCE}
"#
        );
        debug!(target: "cozo-script", hnsw_script = %script);

        let rows = self.run_script(&script, params, ScriptMutability::Immutable);
        let query_result = QueryResult::from(rows.map_err(DbError::from)?);
        debug!(hnsw_query_result = ?query_result);
        let mut found = vec![Vec::new(); kinds.len()];
        for row in query_result.row_refs() {
            let relation = row.get::<String>("kind")?;
            let hit = SearchHit {
                id: row.get("id")?,
                namespace: row.get("namespace")?,
                distance: row.get("distance")?,
            };
            for (kind, hits) in kinds.iter().zip(&mut found) {
                if kind.ty.relation_str() == relation && hits.len() < kind.max_hits {
                    hits.push(hit.clone());
                }
            }
        }
        Ok(found)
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
    ) -> Result<Vec<Vec<SearchHit>>, ploke_error::Error> {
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
    ) -> Result<Vec<SearchHit>, ploke_error::Error> {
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
}

#[cfg(test)]
pub(crate) use tests::init_tracing_once;

#[cfg(test)]
mod tests {
    use std::{
        cell::RefCell,
        collections::{BTreeMap, BTreeSet, HashSet},
        sync::{Arc, Once},
    };

    use super::*;
    use crate::multi_embedding::vector_index::tests::assert_index_follows;
    use cozo::{NamedRows, UuidWrapper};
    use ploke_core::CrateId;
    use ploke_core::embeddings::{EmbeddingModelId, EmbeddingProviderSlug, EmbeddingShape};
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
        let prior_rels = db.prior_rels_for_current_schema_backup_import()?;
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
        db.create_embedding_index(&embedding_set)?;

        let db_res = db.is_hnsw_index_registered(&embedding_set)?;
        info!(is_hnsw_index_registered_after = ?db_res);
        assert!(
            db_res,
            "Expect hnsw index is registered after running create script"
        );

        // Manually run the neighbors script to surface parser errors directly.
        let rel_name = NodeType::Function.relation_str();
        let mut params = BTreeMap::new();
        params.insert("k".into(), DataValue::from(2i64));
        params.insert("ef".into(), DataValue::from(10i64));
        params.insert(
            "embedding_set_id".into(),
            DataValue::from(embedding_set.hash_id().into_inner() as i64),
        );
        let near = VectorIndex::of(&db, embedding_set.rel_name.as_ref())
            .rule_of_neighbors("near", "ef: $ef,");
        let script = format!(
            r#"
{near}
?[result_id, name, distance] :=
    near[result_id, distance],
    *{rel_name}{{ id: result_id, name @ 'NOW' }}
"#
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

        let neighbors = db.hnsw_neighbors_for_type(NodeType::Function, &embedding_set, 2, 10)?;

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
            !result.is_empty(),
            "expected search_similar_for_set to return neighbors"
        );
        assert!(result.len() <= limit, "results should respect limit");
        assert!(
            result.iter().all(|hit| seeded.contains(&hit.id)),
            "returned ids should come from seeded vectors"
        );
        assert!(
            result[0].distance < 1e-6,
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
            radius_result.len() == 1,
            "radius filter should reduce to the exact match neighbor"
        );
        assert!(
            radius_result[0].distance.abs() < 1e-6,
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
        let ids = |found: &[SearchHit]| found.iter().map(|hit| hit.id).collect::<HashSet<_>>();

        assert_eq!(together.len(), 3);
        assert_eq!(ids(&together[0]), structs.into_iter().collect());
        assert_eq!(together[1].len(), 3);
        assert!(ids(&together[1]).iter().all(|id| functions.contains(id)));
        assert!(together[2].is_empty());
        for (kind, found) in kinds.iter().zip(&together) {
            let alone = search(&[*kind])?.remove(0);
            assert_eq!(ids(found), ids(&alone));
            let distances =
                |found: &[SearchHit]| found.iter().map(|hit| hit.distance).collect_vec();
            assert_eq!(distances(found), distances(&alone));
        }
        Ok(())
    }

    /// The items that a search finds for a vector, with a distance of nearly 0.
    fn equal_items(db: &Database, set: &EmbeddingSet, vector: &[f64]) -> BTreeSet<Uuid> {
        let query = vector.iter().map(|part| *part as f32).collect();
        let query = <Database as HnswExt>::vec_to_param(query);
        let found = nearest_items(db, set, query, 160, Some(0.01)).expect("a search");
        found.into_iter().map(|(id, _)| id).collect()
    }

    /// Made-up vectors: all apart from each other, or about 24 around each of several points.
    struct MadeUp {
        seed: u64,
        dims: usize,
        points: Vec<Vec<f64>>,
    }

    impl MadeUp {
        fn new(dims: usize, points: usize) -> Self {
            let mut made = Self {
                seed: 88_172_645_463_325_252,
                dims,
                points: Vec::new(),
            };
            made.points = (0..points).map(|_| made.random()).collect();
            made
        }

        fn number(&mut self) -> f64 {
            self.seed ^= self.seed << 13;
            self.seed ^= self.seed >> 7;
            self.seed ^= self.seed << 17;
            (self.seed >> 40) as f64 / (1_u64 << 24) as f64 - 0.5
        }

        fn random(&mut self) -> Vec<f64> {
            (0..self.dims).map(|_| self.number()).collect()
        }

        fn vector(&mut self) -> Vec<f64> {
            let mut own = self.random();
            if !self.points.is_empty() {
                let place = ((self.number() + 0.5) * self.points.len() as f64) as usize;
                let parts = own.iter_mut().zip(&self.points[place]);
                parts.for_each(|(part, point)| *part = *part / 4.0 + point);
            }
            own
        }
    }

    /// Edits `count` items several times, and searches `searches` of them by their own vector after each edit.
    fn assert_found_after_edits(count: usize, grouped: bool, indexed: bool, searches: usize) {
        let db = Database::init_with_schema().expect("a database");
        db.setup_multi_embedding().expect("tables");
        let set = EmbeddingSet::new(
            EmbeddingProviderSlug::new_from_str("test"),
            EmbeddingModelId::new_from_str("made up"),
            EmbeddingShape::new_dims_default(64),
        );
        db.put_embedding_set(&set).expect("the set");
        db.ensure_embedding_relation(&set).expect("a table");
        let mut made = MadeUp::new(64, if grouped { count.div_ceil(24) } else { 0 });
        let ids: Vec<_> = (1..=count as u128).map(Uuid::from_u128).collect();
        let mut current: BTreeMap<Uuid, Vec<f64>> = BTreeMap::new();
        let mut write = |ids: &[Uuid], current: &mut BTreeMap<Uuid, Vec<f64>>| {
            let vectors: Vec<_> = ids.iter().map(|id| (*id, made.vector())).collect();
            for part in vectors.chunks(200) {
                EmbeddingExt::update_embeddings_batch(&db, part.to_vec(), &set).expect("written");
            }
            current.extend(vectors);
        };
        let check = |step: &str, current: &BTreeMap<Uuid, Vec<f64>>| {
            let some = current.iter().step_by(current.len().div_ceil(searches));
            let lost = some.filter(|(id, vector)| equal_items(&db, &set, vector) != [**id].into());
            let (lost, kind) = (lost.count(), if grouped { "grouped" } else { "random" });
            assert_eq!(lost, 0, "{count} {kind} vectors, {step}: items not found");
        };
        let third = |from: usize| ids.iter().skip(from).step_by(3).copied().collect_vec();

        write(&ids, &mut current);
        if indexed {
            db.create_embedding_index(&set).expect("an index");
        }
        check("as written", &current);
        for id in ids.iter().step_by(ids.len().div_ceil(20)) {
            write(&[*id], &mut current);
        }
        check("single items edited", &current);
        for from in 0..3 {
            write(&third(from), &mut current);
            check("a third edited", &current);
        }
        let gone: BTreeSet<_> = third(1).into_iter().collect();
        let rows = db.retracted_search_rows(&gone).expect("the rows");
        db.import_relations(rows).expect("retracted");
        db.leave_index(&gone).expect("left");
        current.retain(|id, _| !gone.contains(id));
        check("a third deleted", &current);
    }

    #[test]
    fn every_item_is_found_after_edits() {
        for grouped in [false, true] {
            for (count, indexed, searches) in [
                (20, true, 20),
                (60, true, 60),
                (300, false, 300),
                (20_000, false, 5),
            ] {
                assert_found_after_edits(count, grouped, indexed, searches);
            }
        }
    }

    /// Cozo links equal vectors to each other only, 64 at most for each. When every item had a place of its own in
    /// the index, a larger group was an island: what was added near it got no link that led to it.
    #[test]
    fn equal_vectors_do_not_hide_other_items() -> Result<(), Error> {
        let db = Database::new(setup_db()?);
        let set = db.with_active_set(|set| set.clone())?;
        let dims = set.dims() as usize;
        let own_vector = |place: usize| {
            let mut vector = vec![0.1; dims];
            vector[place] = 1.0;
            vector
        };
        let equal: BTreeSet<_> = (0..200).map(|_| Uuid::new_v4()).collect();
        let others: Vec<_> = (0..5).map(|at| (Uuid::new_v4(), own_vector(at))).collect();
        let write = |vectors: Vec<(Uuid, Vec<f64>)>| {
            EmbeddingExt::update_embeddings_batch(&db, vectors, &set)
        };
        let check = |step: &str| {
            assert_eq!(equal_items(&db, &set, &vec![0.1; dims]), equal, "{step}");
            for (id, vector) in &others {
                assert_eq!(equal_items(&db, &set, vector), [*id].into(), "{step}");
            }
        };

        db.create_embedding_index(&set)?;
        write(equal.iter().map(|id| (*id, vec![0.1; dims])).collect())?;
        write(others.clone())?;
        check("written to an index");

        VectorIndex::of(&db, set.rel_name.as_ref()).remove()?;
        db.create_embedding_index(&set)?;
        check("indexed at once");
        Ok(())
    }

    /// Saved, opened and put in the place of another database with an index of its own.
    #[tokio::test]
    async fn a_loaded_database_finds_every_item() -> Result<(), Error> {
        let db = Database::init_with_schema()?;
        db.setup_multi_embedding()?;
        let set = db.with_active_set(|set| set.clone())?;
        db.put_embedding_set(&set)?;
        let vector = |place: usize| {
            let mut vector = vec![0.1; set.dims() as usize];
            vector[place] = 1.0;
            vector
        };
        // Groups of 200, 1, 1 and 90 items with equal vectors
        let groups = [200, 1, 1, 90].map(|size| (0..size).map(|_| Uuid::new_v4()).collect());
        let groups: [BTreeSet<Uuid>; 4] = groups;
        for (place, group) in groups.iter().enumerate() {
            let items = group.iter().map(|id| (*id, vector(place))).collect();
            EmbeddingExt::update_embeddings_batch(&db, items, &set)?;
        }
        db.create_embedding_index(&set)?;

        let folder = tempfile::tempdir().expect("a folder");
        let file = folder.path().join("saved.sqlite");
        db.write_backup_to_path(&file)?;
        let loaded = Database::init_with_schema()?;
        loaded.setup_multi_embedding()?;
        loaded.ensure_embedding_relation(&set)?;
        let other = vec![(Uuid::new_v4(), vector(0))];
        EmbeddingExt::update_embeddings_batch(&loaded, other, &set)?;
        loaded.create_embedding_index(&set)?;
        loaded
            .replace_tables(&Database::open_backup(&file)?)
            .await?;
        assert!(!loaded.is_hnsw_index_registered(&set)?);
        loaded.create_embedding_index(&set)?;
        for (place, group) in groups.iter().enumerate() {
            assert_eq!(equal_items(&loaded, &set, &vector(place)), *group);
        }
        assert_index_follows(&loaded, &set, "loaded");
        Ok(())
    }

    /// Every write is in the index afterwards, whenever it came while the index was made or removed.
    #[test]
    fn writes_while_the_index_is_made_are_in_it() -> Result<(), Error> {
        let db = Database::new(setup_db()?);
        let set = db.with_active_set(|set| set.clone())?;
        db.ensure_embedding_relation(&set)?;
        let write = |items: std::ops::Range<u128>, value: f64| {
            let vector = vec![value; set.dims() as usize];
            let items = items.map(|id| (Uuid::from_u128(id), vector.clone()));
            EmbeddingExt::update_embeddings_batch(&db, items.collect(), &set)
        };
        write(1000..1200, 0.1)?;
        for round in 0..20_u128 {
            let made = std::sync::atomic::AtomicBool::new(false);
            std::thread::scope(|threads| {
                let writer = threads.spawn(|| {
                    let mut step = 0;
                    while step < 8 || !made.load(std::sync::atomic::Ordering::Relaxed) {
                        let first = 1000 + (step * 7 + round) % 200;
                        write(first..first + 3, step as f64 / 100.0).expect("written");
                        let item = [Uuid::from_u128(first + 1)].into();
                        let gone = db.retracted_search_rows(&item).expect("the rows");
                        db.import_relations(gone).expect("retracted");
                        db.leave_index(&item).expect("left");
                        step += 1;
                    }
                });
                VectorIndex::of(&db, set.rel_name.as_ref())
                    .remove()
                    .expect("removed");
                db.create_embedding_index(&set).expect("an index");
                made.store(true, std::sync::atomic::Ordering::Relaxed);
                writer.join().expect("the writer");
            });
            assert_index_follows(&db, &set, &format!("round {round}"));
        }
        Ok(())
    }

    #[test]
    fn a_vector_stays_as_long_as_an_item_has_it() -> Result<(), Error> {
        let db = Database::new(setup_db()?);
        let set = db.with_active_set(|set| set.clone())?;
        db.create_embedding_index(&set)?;
        let [a, b, c] = [1, 2, 3].map(Uuid::from_u128);
        let write = |items: &[(Uuid, f64)]| {
            let vector = |value| vec![value; set.dims() as usize];
            let items = items.iter().map(|(id, value)| (*id, vector(*value)));
            EmbeddingExt::update_embeddings_batch(&db, items.collect(), &set)
        };
        let found = |value: f64| equal_items(&db, &set, &vec![value; set.dims() as usize]);

        write(&[(a, 0.5), (b, 0.5)])?;
        assert_index_follows(&db, &set, "one vector for two items");
        assert_eq!(found(0.5), [a, b].into());

        write(&[(a, 0.7), (c, 0.7)])?;
        assert_index_follows(&db, &set, "an item changes its vector");
        assert_eq!((found(0.5), found(0.7)), ([b].into(), [a, c].into()));

        write(&[(a, 0.7)])?;
        assert_index_follows(&db, &set, "the same again");

        write(&[(b, 0.7)])?;
        assert_index_follows(&db, &set, "nobody has the first vector now");
        assert_eq!((found(0.5), found(0.7)), ([].into(), [a, b, c].into()));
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
        assert_eq!(search(0.9)?.len(), 1);
        assert_eq!(search(0.1)?.len(), 0);
        Ok(())
    }

    #[test]
    fn search_similar_for_set_specific_crate_scope_filters_before_limit() -> Result<(), Error> {
        let db = load_workspace_fixture_db()?;
        let embedding_set = db.with_active_set(|set| set.clone())?;
        db.ensure_embedding_relation(&embedding_set)?;

        let [(root_id, root_namespace), (nested_id, nested_namespace)] =
            workspace_fixture_function_rows(&db)?;

        let dims = embedding_set.dims() as usize;
        db.update_embeddings_batch(vec![
            (root_id, vec![0.0; dims]),
            (nested_id, vec![0.1; dims]),
        ])?;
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
            unscoped.len(),
            1,
            "unscoped limit=1 should truncate to one hit"
        );
        assert_eq!(
            unscoped[0].id, root_id,
            "unscoped search should prefer the stronger out-of-scope vector before limit"
        );
        assert_eq!(
            unscoped[0].namespace, root_namespace,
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
            scoped.len(),
            1,
            "scoped limit=1 should still return one hit"
        );
        assert_eq!(
            scoped[0].id, nested_id,
            "crate scope must be applied before the final dense :limit truncation"
        );
        assert_eq!(
            scoped[0].namespace, nested_namespace,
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
            .prior_rels_for_current_schema_backup_import()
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
        let prior_rels_vec = db.prior_rels_for_current_schema_backup_import()?;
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
