//! The vector index of an embedding set. Each different vector is in it once, with all items that have it.
//!
//! Cozo links equal vectors only to each other, 64 at most for each. If every item had a place of its own, more than 64
//! items with the same text would be an island, and items added near it could not be found (`vector-index-wren.md`).
//!
//! The index and its three tables follow from the current rows of the table of embeddings, which has the history. They
//! have none, and are made again after a database is loaded.

use std::collections::{BTreeMap, BTreeSet};

use cozo::{DataValue, Db, MemStorage, NamedRows, ScriptMutability, UuidWrapper, Vector};
use uuid::Uuid;

use crate::database::HNSW_SUFFIX;
use crate::{Database, DbError};

/// The end of the name of the table with the vectors, over which the index is made.
pub(crate) const DISTINCT_SUFFIX: &str = "_distinct";
/// `{vector_id, node_id}`: the items of each vector.
const ITEMS_SUFFIX: &str = "_distinct_items";
/// `{node_id => vector_id}`: the same from the other side.
const PLACES_SUFFIX: &str = "_distinct_places";

/// Whether a table belongs to a vector index, so that it is made again and not loaded.
pub(crate) fn is_index_table(name: &str) -> bool {
    [DISTINCT_SUFFIX, ITEMS_SUFFIX, PLACES_SUFFIX]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

/// Equal vectors have one ID.
fn vector_id(vector: &[f32]) -> Uuid {
    let bytes: Vec<u8> = vector.iter().flat_map(|part| part.to_le_bytes()).collect();
    Uuid::new_v5(&Uuid::NAMESPACE_OID, &bytes)
}

fn uuid_value(id: Uuid) -> DataValue {
    DataValue::Uuid(UuidWrapper(id))
}

/// The index of one table of embeddings.
pub(crate) struct VectorIndex<'a> {
    db: &'a Db<MemStorage>,
    /// The table of embeddings
    table: &'a str,
}

impl<'a> VectorIndex<'a> {
    pub(crate) fn of(db: &'a Db<MemStorage>, table: &'a str) -> Self {
        Self { db, table }
    }

    fn tables(&self) -> Result<BTreeSet<String>, DbError> {
        let rows = self.run("::relations", BTreeMap::new())?.rows;
        let names = rows.iter().filter_map(|row| row[0].get_str());
        Ok(names.map(str::to_string).collect())
    }

    fn run(&self, script: &str, params: BTreeMap<String, DataValue>) -> Result<NamedRows, DbError> {
        self.db
            .run_script(script, params, ScriptMutability::Mutable)
            .map_err(DbError::from)
    }

    pub(crate) fn exists(&self) -> Result<bool, DbError> {
        let index = format!("{}{DISTINCT_SUFFIX}{HNSW_SUFFIX}", self.table);
        Ok(self.tables()?.contains(&index))
    }

    /// Makes the index from the current embeddings.
    pub(crate) fn create(&self, dims: u32) -> Result<(), DbError> {
        // What is left without its index does not follow the embeddings any more
        self.remove()?;
        let table = self.table;
        for columns in [
            format!("{table}{DISTINCT_SUFFIX} {{ vector_id: Uuid => vector: <F32; {dims}> }}"),
            format!("{table}{ITEMS_SUFFIX} {{ vector_id: Uuid, node_id: Uuid }}"),
            format!("{table}{PLACES_SUFFIX} {{ node_id: Uuid => vector_id: Uuid }}"),
        ] {
            self.run(&format!(":create {columns}"), BTreeMap::new())?;
        }

        let script = format!("?[node_id, vector] := *{table} {{ node_id, vector @ 'NOW' }}");
        let (mut distinct, mut items, mut places) = (BTreeMap::new(), Vec::new(), Vec::new());
        for row in self.run(&script, BTreeMap::new())?.rows {
            let [node, vector] = <[DataValue; 2]>::try_from(row)
                .map_err(|row| DbError::QueryExecution(format!("not an embedding: {row:?}")))?;
            let DataValue::Vec(Vector::F32(parts)) = &vector else {
                let found = format!("the vector of {node:?} is not made of `F32`");
                return Err(DbError::QueryExecution(found));
            };
            let id = vector_id(&parts.to_vec());
            distinct.entry(id).or_insert(vector);
            items.push(vec![uuid_value(id), node.clone()]);
            places.push(vec![node, uuid_value(id)]);
        }
        let distinct = distinct.into_iter();
        let distinct = distinct.map(|(id, vector)| vec![uuid_value(id), vector]);
        let rows =
            |columns: [&str; 2], rows| NamedRows::new(columns.map(String::from).into(), rows);
        self.db
            .import_relations(BTreeMap::from([
                (
                    format!("{table}{DISTINCT_SUFFIX}"),
                    rows(["vector_id", "vector"], distinct.collect()),
                ),
                (
                    format!("{table}{ITEMS_SUFFIX}"),
                    rows(["vector_id", "node_id"], items),
                ),
                (
                    format!("{table}{PLACES_SUFFIX}"),
                    rows(["node_id", "vector_id"], places),
                ),
            ]))
            .map_err(DbError::from)?;

        let script = format!(
            r#"
::hnsw create {table}{DISTINCT_SUFFIX}{HNSW_SUFFIX} {{
    fields: [vector],
    dim: {dims},
    dtype: F32,
    m: 32,
    ef_construction: 200,
    distance: L2
}}
"#
        );
        self.run(&script, BTreeMap::new())?;
        Ok(())
    }

    /// Removes the index. Embeddings stay.
    pub(crate) fn remove(&self) -> Result<(), DbError> {
        let tables = self.tables()?;
        let index = format!("{}{DISTINCT_SUFFIX}{HNSW_SUFFIX}", self.table);
        if tables.contains(&index) {
            self.run(&format!("::hnsw drop {index}"), BTreeMap::new())?;
        }
        for suffix in [DISTINCT_SUFFIX, ITEMS_SUFFIX, PLACES_SUFFIX] {
            let table = format!("{}{suffix}", self.table);
            if tables.contains(&table) {
                self.run(&format!("::remove {table}"), BTreeMap::new())?;
            }
        }
        Ok(())
    }

    /// Steps for the script that writes new embeddings, and their parameters. In one transaction with it, so the index
    /// always has the current vectors.
    pub(crate) fn steps_to_put<'v>(
        &self,
        vectors: impl Iterator<Item = (Uuid, &'v [f64])>,
    ) -> (String, [(String, DataValue); 2]) {
        let (mut distinct, mut places) = (BTreeMap::new(), Vec::new());
        for (node, vector) in vectors {
            let stored: Vec<f32> = vector.iter().map(|part| *part as f32).collect();
            let id = vector_id(&stored);
            places.push(DataValue::List(vec![uuid_value(node), uuid_value(id)]));
            distinct.entry(id).or_insert(vector);
        }
        let of_vector = |(id, vector): (Uuid, &[f64])| {
            let parts = vector.iter().map(|part| DataValue::from(*part)).collect();
            DataValue::List(vec![uuid_value(id), DataValue::List(parts)])
        };
        let distinct = distinct.into_iter().map(of_vector).collect();
        let table = self.table;
        let script = format!(
            r#"
{{
    new[node_id, vector_id] <- $places
    ?[node_id, vector_id] := new[node_id, _], *{table}{PLACES_SUFFIX}{{ node_id, vector_id }}
}} as _before
{{
    ?[vector_id, node_id] := *_before{{ node_id, vector_id }}
    :rm {table}{ITEMS_SUFFIX} {{ vector_id, node_id }}
}}
{{
    ?[node_id, vector_id] <- $places
    :put {table}{PLACES_SUFFIX} {{ node_id => vector_id }}
}}
{{
    ?[node_id, vector_id] <- $places
    :put {table}{ITEMS_SUFFIX} {{ vector_id, node_id }}
}}
{{
    ?[vector_id, vector] <- $distinct
    :put {table}{DISTINCT_SUFFIX} {{ vector_id => vector }}
}}
{}
"#,
            self.step_without_items()
        );
        let params = [
            ("distinct".to_string(), DataValue::List(distinct)),
            ("places".to_string(), DataValue::List(places)),
        ];
        (script, params)
    }

    /// Takes these items out of the index, and each vector that no other item has.
    pub(crate) fn leave(&self, items: &BTreeSet<Uuid>) -> Result<(), DbError> {
        let table = self.table;
        let script = format!(
            r#"
{{
    target[node_id] <- $ids
    ?[node_id, vector_id] := target[node_id], *{table}{PLACES_SUFFIX}{{ node_id, vector_id }}
}} as _before
{{
    ?[vector_id, node_id] := *_before{{ node_id, vector_id }}
    :rm {table}{ITEMS_SUFFIX} {{ vector_id, node_id }}
}}
{{
    ?[node_id] := *_before{{ node_id }}
    :rm {table}{PLACES_SUFFIX} {{ node_id }}
}}
{}
"#,
            self.step_without_items()
        );
        self.run(&script, Database::ids_param(items))?;
        Ok(())
    }

    /// Removes the vectors in `_before` that no item has now.
    fn step_without_items(&self) -> String {
        let table = self.table;
        format!(
            r#"
{{
    before[vector_id] := *_before{{ vector_id }}
    held[vector_id] := before[vector_id], *{table}{ITEMS_SUFFIX}{{ vector_id }}
    ?[vector_id] := before[vector_id], not held[vector_id]
    :rm {table}{DISTINCT_SUFFIX} {{ vector_id }}
}}"#
        )
    }

    /// The rule `rule[node_id, distance]`: the items with the `$k` vectors nearest to `$vector_query`. `more` are
    /// further settings of the search, each with a comma after it.
    pub(crate) fn rule_of_nearest(&self, rule: &str, more: &str) -> String {
        self.search_rule(rule, "query = vec($vector_query)", more)
    }

    /// The same for each vector of the index in place of `$vector_query`.
    pub(crate) fn rule_of_neighbors(&self, rule: &str, more: &str) -> String {
        let each = format!("*{}{DISTINCT_SUFFIX}{{ vector: query }}", self.table);
        self.search_rule(rule, &each, more)
    }

    /// Only the vector that an item has now counts, so nothing is found by an old one if a write went past the index.
    fn search_rule(&self, rule: &str, query: &str, more: &str) -> String {
        let table = self.table;
        format!(
            r#"
{rule}[node_id, distance] :=
    {query},
    ~{table}{DISTINCT_SUFFIX}{HNSW_SUFFIX}{{ vector_id, vector |
        query: query,
        k: $k,
        {more}
        bind_distance: distance
    }},
    *{table}{ITEMS_SUFFIX}{{ vector_id, node_id }},
    *{table}{{ node_id, vector, embedding_set_id: set_id @ 'NOW' }},
    set_id = $embedding_set_id
"#
        )
    }
}
