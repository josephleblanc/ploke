//! Persistent content-addressed embedding cache backed by SQLite Cozo storage.
//!
//! Vectors are stored per [`EmbeddingSet`] in relations named
//! `content_embedding_<set.rel_name>`, keyed by [`ContentKey`]. The cache is
//! content-addressed and idempotent: repeated `put_batch` calls with the same
//! `(content_key, vector)` pair are safe, and concurrent seed writers may run
//! in parallel — SQLite serializes writes while readers proceed concurrently.

use std::collections::{BTreeMap, HashMap};
use std::env;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use cozo::{DataValue, Num, ScriptMutability, SqliteStorage, UuidWrapper};
use itertools::Itertools as _;
use ploke_core::ContentKey;
use ploke_core::embeddings::EmbeddingSet;
use uuid::Uuid;

use crate::{
    DbError,
    database::{to_uuid, to_vector},
    multi_embedding::schema::EmbeddingSetExt,
};

const PLOKE_EVAL_HOME_ENV: &str = "PLOKE_EVAL_HOME";
const DEFAULT_DB_FILE: &str = "content_embed_cache.cozo.sqlite";

/// Default SQLite path for the shared content embedding cache.
///
/// Uses `PLOKE_EVAL_HOME` when set, otherwise `~/.ploke-eval/cache/embeddings/content_embed_cache.cozo.sqlite`.
pub fn default_cache_db_path() -> Result<PathBuf, DbError> {
    let root = env::var_os(PLOKE_EVAL_HOME_ENV)
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".ploke-eval")))
        .ok_or_else(|| DbError::QueryExecution("missing home directory".into()))?;
    Ok(root.join("cache").join("embeddings").join(DEFAULT_DB_FILE))
}

/// SQLite-backed store mapping `(embedding_set, content_key)` to dense vectors.
pub struct ContentEmbeddingCache {
    db: Mutex<cozo::Db<SqliteStorage>>,
    path: PathBuf,
}

impl std::fmt::Debug for ContentEmbeddingCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContentEmbeddingCache")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl ContentEmbeddingCache {
    /// Open (or create) a cache at `path`.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, DbError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| {
                DbError::QueryExecution(format!(
                    "failed to create content cache directory {}: {err}",
                    parent.display()
                ))
            })?;
        }

        let db = cozo::new_cozo_sqlite(&path).map_err(DbError::from)?;
        Ok(Self {
            db: Mutex::new(db),
            path,
        })
    }

    /// Open the cache at [`default_cache_db_path`].
    pub fn open_default() -> Result<Self, DbError> {
        Self::open(default_cache_db_path()?)
    }

    fn db_lock(&self) -> Result<std::sync::MutexGuard<'_, cozo::Db<SqliteStorage>>, DbError> {
        self.db
            .lock()
            .map_err(|_| DbError::QueryExecution("content embedding cache mutex poisoned".into()))
    }

    /// Path to the underlying SQLite Cozo database file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Upsert embeddings for `set`. Empty `entries` is a no-op.
    pub fn put_batch(
        &self,
        set: &EmbeddingSet,
        entries: &[(ContentKey, Vec<f64>)],
    ) -> Result<(), DbError> {
        if entries.is_empty() {
            return Ok(());
        }

        self.ensure_content_embedding_relation(set)?;

        let dims = set.dims() as usize;
        let mut updates = Vec::with_capacity(entries.len());
        for (content_key, vector) in entries {
            validate_vector(dims, vector)?;
            updates.push(content_key_row(*content_key, vector));
        }

        let rel_name = content_embedding_rel_name(set);
        let script = format!(
            r#"{{
    input[content_key, vector] <- $updates

    ?[content_key, vector] :=
        input[content_key, vector]

    :put {rel_name} {{ content_key => vector }}
}}"#,
        );

        let params = BTreeMap::from([("updates".to_string(), DataValue::List(updates))]);
        self.db_lock()?
            .run_script(&script, params, ScriptMutability::Mutable)
            .map_err(DbError::from)?;
        Ok(())
    }

    /// Fetch cached vectors for `keys`. Missing keys are omitted from the result.
    pub fn get_batch(
        &self,
        set: &EmbeddingSet,
        keys: &[ContentKey],
    ) -> Result<HashMap<ContentKey, Vec<f64>>, DbError> {
        if keys.is_empty() {
            return Ok(HashMap::new());
        }

        if !self.relation_exists(&content_embedding_rel_name(set))? {
            return Ok(HashMap::new());
        }

        let rel_name = content_embedding_rel_name(set);
        let script = format!(
            r#"{{
    input[content_key] <- $keys

    ?[content_key, vector] :=
        input[content_key],
        *{rel_name} {{ content_key, vector }}
}}"#,
        );

        let key_rows = keys
            .iter()
            .map(|key| DataValue::List(vec![DataValue::Uuid(UuidWrapper(key.0))]))
            .collect_vec();
        let params = BTreeMap::from([("keys".to_string(), DataValue::List(key_rows))]);

        let rows = self
            .db_lock()?
            .run_script(&script, params, ScriptMutability::Immutable)
            .map_err(DbError::from)?;

        let mut hits = HashMap::with_capacity(rows.rows.len());
        for row in rows.rows {
            let content_key = row
                .first()
                .ok_or_else(|| DbError::QueryExecution("missing content_key column".into()))
                .and_then(to_uuid)
                .map(ContentKey)?;
            let vector = row
                .get(1)
                .ok_or_else(|| DbError::QueryExecution("missing vector column".into()))
                .and_then(|value| to_vector(value, set))?;
            hits.insert(content_key, vector);
        }
        Ok(hits)
    }

    fn ensure_content_embedding_relation(&self, set: &EmbeddingSet) -> Result<(), DbError> {
        let rel_name = content_embedding_rel_name(set);
        if self.relation_exists(&rel_name)? {
            return Ok(());
        }

        let script = format!(
            ":create {rel_name} {{
    content_key: Uuid
    =>
    vector: <F32; {dims}>
}}",
            dims = set.dims()
        );
        let create_result = {
            let db = self.db_lock()?;
            db.run_script(&script, BTreeMap::new(), ScriptMutability::Mutable)
        };
        match create_result {
            Ok(_) => Ok(()),
            Err(err) => {
                if self.relation_exists(&rel_name)? {
                    Ok(())
                } else {
                    Err(DbError::from(err))
                }
            }
        }
    }

    fn relation_exists(&self, relation: &str) -> Result<bool, DbError> {
        let rows = self
            .db_lock()?
            .run_script("::relations", BTreeMap::new(), ScriptMutability::Immutable)
            .map_err(DbError::from)?;
        Ok(rows.rows.iter().any(|row| {
            row.first()
                .and_then(|value| value.get_str())
                .is_some_and(|name| name == relation)
        }))
    }
}

fn content_embedding_rel_name(set: &EmbeddingSet) -> String {
    format!("content_embedding_{}", set.rel_name.as_ref())
}

fn validate_vector(expected_dims: usize, vector: &[f64]) -> Result<(), DbError> {
    if vector.is_empty() {
        return Err(DbError::QueryExecution(
            "embedding vector must not be empty".into(),
        ));
    }
    if vector.len() != expected_dims {
        return Err(DbError::QueryExecution(format!(
            "embedding vector length {} does not match set dims {expected_dims}",
            vector.len()
        )));
    }
    Ok(())
}

fn content_key_row(content_key: ContentKey, vector: &[f64]) -> DataValue {
    DataValue::List(vec![
        DataValue::Uuid(UuidWrapper(content_key.0)),
        vector_to_datavalue(vector),
    ])
}

fn vector_to_datavalue(vector: &[f64]) -> DataValue {
    DataValue::List(
        vector
            .iter()
            .copied()
            .map(|value| DataValue::Num(Num::Float(value)))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier};
    use std::thread;

    use ploke_core::embeddings::{
        EmbeddingModelId, EmbeddingProviderSlug, EmbeddingSet, EmbeddingShape,
    };

    use super::*;

    fn test_embedding_set() -> EmbeddingSet {
        EmbeddingSet::new(
            EmbeddingProviderSlug::new_from_str("local"),
            EmbeddingModelId::new_from_str("sentence-transformers/all-MiniLM-L6-v2"),
            EmbeddingShape::new_dims_default(4),
        )
    }

    fn temp_cache_path() -> PathBuf {
        std::env::temp_dir().join(format!(
            "ploke-content-embed-cache-{}.cozo.sqlite",
            Uuid::new_v4()
        ))
    }

    fn sample_vector(seed: f64) -> Vec<f64> {
        (0..4).map(|idx| seed + idx as f64).collect()
    }

    #[test]
    fn put_then_get_batch_returns_cached_vectors() -> Result<(), DbError> {
        let path = temp_cache_path();
        let cache = ContentEmbeddingCache::open(&path)?;
        let set = test_embedding_set();
        let key_a = ContentKey(Uuid::new_v4());
        let key_b = ContentKey(Uuid::new_v4());
        let vector_a = sample_vector(1.0);
        let vector_b = sample_vector(2.0);

        cache.put_batch(
            &set,
            &[(key_a, vector_a.clone()), (key_b, vector_b.clone())],
        )?;

        let hits = cache.get_batch(&set, &[key_a, key_b])?;
        assert_eq!(hits.len(), 2);
        assert_eq!(hits.get(&key_a), Some(&vector_a));
        assert_eq!(hits.get(&key_b), Some(&vector_b));

        let _ = std::fs::remove_file(path);
        Ok(())
    }

    #[test]
    fn get_batch_miss_returns_empty_map() -> Result<(), DbError> {
        let path = temp_cache_path();
        let cache = ContentEmbeddingCache::open(&path)?;
        let set = test_embedding_set();
        let cached_key = ContentKey(Uuid::new_v4());
        let missing_key = ContentKey(Uuid::new_v4());

        cache.put_batch(&set, &[(cached_key, sample_vector(3.0))])?;

        let hits = cache.get_batch(&set, &[missing_key])?;
        assert!(hits.is_empty());

        let mixed = cache.get_batch(&set, &[cached_key, missing_key])?;
        assert_eq!(mixed.len(), 1);
        assert!(mixed.contains_key(&cached_key));
        assert!(!mixed.contains_key(&missing_key));

        let _ = std::fs::remove_file(path);
        Ok(())
    }

    #[test]
    fn repeated_puts_are_idempotent() -> Result<(), DbError> {
        let path = temp_cache_path();
        let cache = ContentEmbeddingCache::open(&path)?;
        let set = test_embedding_set();
        let key = ContentKey(Uuid::new_v4());
        let vector = sample_vector(4.0);
        let entries = [(key, vector.clone())];

        cache.put_batch(&set, &entries)?;
        cache.put_batch(&set, &entries)?;

        let hits = cache.get_batch(&set, &[key])?;
        assert_eq!(hits.get(&key), Some(&vector));

        let _ = std::fs::remove_file(path);
        Ok(())
    }

    #[test]
    fn concurrent_puts_from_multiple_threads() -> Result<(), DbError> {
        let path = temp_cache_path();
        let cache = Arc::new(ContentEmbeddingCache::open(&path)?);
        let set = test_embedding_set();
        let thread_count = 4;
        let barrier = Arc::new(Barrier::new(thread_count));

        let handles: Vec<_> = (0..thread_count)
            .map(|thread_idx| {
                let cache = Arc::clone(&cache);
                let set = set.clone();
                let barrier = Arc::clone(&barrier);
                thread::spawn(move || -> Result<(), DbError> {
                    barrier.wait();
                    let key = ContentKey(Uuid::new_v4());
                    let vector = sample_vector(thread_idx as f64);
                    cache.put_batch(&set, &[(key, vector.clone())])?;
                    let hits = cache.get_batch(&set, &[key])?;
                    assert_eq!(hits.get(&key), Some(&vector));
                    Ok(())
                })
            })
            .collect();

        for handle in handles {
            handle.join().expect("thread panicked")?;
        }

        let _ = std::fs::remove_file(path);
        Ok(())
    }
}
