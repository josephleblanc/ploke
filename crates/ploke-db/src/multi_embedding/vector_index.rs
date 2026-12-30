//! The vector index of an embedding set. Each different vector is in it once, with all items that have it.
//!
//! Cozo links equal vectors only to each other, 64 at most for each. If every item had a place of its own, more than 64
//! items with the same text would be an island, and items added near it could not be found (`vector-index-wren.md`).
//!
//! No search of the app uses the index: see [`nearest_items`].
//!
//! The index and its three tables follow from the current rows of the table of embeddings, which has the history. They
//! have none. From the moment that the tables are there, each write of an embedding is in them, since it asks for them in
//! its own transaction. So the index can be made while others write: first the tables, then what was written before.
//!
//! These steps read `@ 'END'`, the newest row. A script takes its time before it waits for its turn, so with `@ 'NOW'` it
//! does not see what was written while it waited, and would put an older vector back.

use std::collections::{BTreeMap, BTreeSet};

use cozo::{DataValue, Db, MemStorage, NamedRows, ScriptMutability, UuidWrapper, Vector};
use ploke_core::embeddings::EmbeddingSet;
use uuid::Uuid;

use crate::database::{HNSW_SUFFIX, to_uuid};
use crate::multi_embedding::schema::EmbeddingSetExt;
use crate::{Database, DbError};

/// The items with the `k` vectors nearest to `query`, and their distances. All items of equal vectors are among them.
///
/// Every current vector is compared, and the index is not used. A link of Cozo's index leads one way only, and when a vector is
/// removed, those that hung on it are not joined. So a search may never reach a part of it (`vector-index-wren.md`).
pub(crate) fn nearest_items(
    db: &Db<MemStorage>,
    set: &EmbeddingSet,
    query: DataValue,
    k: usize,
    radius: Option<f64>,
) -> Result<Vec<(Uuid, f64)>, DbError> {
    let script = format!(
        "?[node_id, distance] := query = vec($query),
            *{}{{ node_id, vector, embedding_set_id: $set_id @ 'NOW' }},
            distance = l2_dist(vector, query)",
        set.rel_name
    );
    let set_id = DataValue::from(set.hash_id().into_inner() as i64);
    let params = [("query".to_string(), query), ("set_id".to_string(), set_id)];
    let rows = db.run_script(&script, params.into(), ScriptMutability::Immutable)?;
    let of_row = |row: &Vec<DataValue>| {
        let distance = row[1].get_float();
        let distance = distance.ok_or_else(|| DbError::Cozo(format!("no distance: {row:?}")))?;
        Ok((to_uuid(&row[0])?, distance))
    };
    let items = rows.rows.iter().map(of_row);
    let mut items = items.collect::<Result<Vec<_>, DbError>>()?;
    items.retain(|(_, distance)| radius.is_none_or(|radius| *distance <= radius));

    let mut distances: Vec<f64> = items.iter().map(|(_, distance)| *distance).collect();
    distances.sort_by(f64::total_cmp);
    distances.dedup();
    distances.truncate(k);
    let farthest = distances.last().copied();
    items.retain(|(_, distance)| farthest.is_some_and(|farthest| *distance <= farthest));
    Ok(items)
}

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

    fn run(&self, script: &str, params: BTreeMap<String, DataValue>) -> Result<NamedRows, DbError> {
        self.db
            .run_script(script, params, ScriptMutability::Mutable)
            .map_err(DbError::from)
    }

    /// `script` if the table `name` is there or, with `%if_not`, if it is not. Asked in the transaction of the script.
    fn script_when(condition: &str, name: &str, script: &str) -> String {
        format!(
            r#"
{{ ::relations }} as _tables
{condition} {{ ?[name] := *_tables{{ name }}, name == "{name}" }} %then
{script}
%end
"#
        )
    }

    /// `script` if the index has its tables.
    fn script_if_kept(&self, script: &str) -> String {
        Self::script_when("%if", &format!("{}{PLACES_SUFFIX}", self.table), script)
    }

    /// Makes the index from the current embeddings, or completes one.
    pub(crate) fn create(&self, dims: u32) -> Result<(), DbError> {
        self.create_tables(dims)?;
        let missing = self.missing()?;
        self.fill(&missing)?;
        self.create_hnsw(dims)
    }

    /// From here on, new embeddings are written to the tables too.
    fn create_tables(&self, dims: u32) -> Result<(), DbError> {
        let table = self.table;
        let script = format!(
            "{{ :create {table}{DISTINCT_SUFFIX} {{ vector_id: Uuid => vector: <F32; {dims}> }} }}
             {{ :create {table}{ITEMS_SUFFIX} {{ vector_id: Uuid, node_id: Uuid }} }}
             {{ :create {table}{PLACES_SUFFIX} {{ node_id: Uuid => vector_id: Uuid }} }}"
        );
        let places = format!("{table}{PLACES_SUFFIX}");
        let script = Self::script_when("%if_not", &places, &script);
        self.run(&script, BTreeMap::new())?;
        Ok(())
    }

    /// The items whose current vector is not in the tables, with that vector.
    fn missing(&self) -> Result<Vec<(Uuid, Vec<f64>)>, DbError> {
        let table = self.table;
        let script = format!(
            "{}
             ?[node_id, vector] := *{table}{{ node_id, vector @ 'END' }}, not held[node_id]",
            self.rule_of_held(&format!("*{table}{PLACES_SUFFIX}{{ node_id }}"))
        );
        let rows = self.run(&script, BTreeMap::new())?.rows;
        let of_row = |row: Vec<DataValue>| match &row[1] {
            DataValue::Vec(Vector::F32(parts)) => {
                let parts = parts.iter().map(|part| f64::from(*part));
                Ok((to_uuid(&row[0])?, parts.collect()))
            }
            other => Err(DbError::QueryExecution(format!(
                "expected a vector of `F32`, found {other:?}"
            ))),
        };
        rows.into_iter().map(of_row).collect()
    }

    /// Puts these vectors in the tables. An item that got another one or none in the meantime is left as it is.
    fn fill(&self, vectors: &[(Uuid, Vec<f64>)]) -> Result<(), DbError> {
        for part in vectors.chunks(1000) {
            let part = part.iter().map(|(id, vector)| (*id, vector.as_slice()));
            let (script, params) = self.steps_to_put(part);
            self.run(&script, params.into())?;
        }
        Ok(())
    }

    /// Cozo reads all vectors for it in one transaction, and keeps the index in step with their table from then on.
    fn create_hnsw(&self, dims: u32) -> Result<(), DbError> {
        let index = format!("{}{DISTINCT_SUFFIX}{HNSW_SUFFIX}", self.table);
        let script = format!(
            r#"
{{
    ::hnsw create {index} {{
        fields: [vector],
        dim: {dims},
        dtype: F32,
        m: 32,
        ef_construction: 200,
        distance: L2
    }}
}}
"#
        );
        self.run(
            &Self::script_when("%if_not", &index, &script),
            BTreeMap::new(),
        )?;
        Ok(())
    }

    /// Removes the index and its tables. Embeddings stay.
    pub(crate) fn remove(&self) -> Result<(), DbError> {
        let table = self.table;
        let index = format!("{table}{DISTINCT_SUFFIX}{HNSW_SUFFIX}");
        let drop = Self::script_when("%if", &index, &format!("{{ ::hnsw drop {index} }}"));
        let tables = format!(
            "{{ ::remove {table}{DISTINCT_SUFFIX}, {table}{ITEMS_SUFFIX}, {table}{PLACES_SUFFIX} }}"
        );
        let tables = self.script_if_kept(&tables);
        self.run(&format!("{drop}{tables}"), BTreeMap::new())?;
        Ok(())
    }

    /// The rule `held[node_id]`: the items of `from` whose current vector is the one in the tables.
    fn rule_of_held(&self, from: &str) -> String {
        let table = self.table;
        format!(
            "held[node_id] := {from}, *{table}{PLACES_SUFFIX}{{ node_id, vector_id }},
                 *{table}{DISTINCT_SUFFIX}{{ vector_id, vector: placed }},
                 *{table}{{ node_id, vector: current @ 'END' }}, current == placed"
        )
    }

    /// Steps for the script that writes new embeddings, and their parameters. In one transaction with it, so an index
    /// always has the current vectors. They do nothing if there is no index, or if an item has another vector by then.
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
    given[node_id, vector_id] <- $places
    given_vector[vector_id, vector] <- $distinct
    ?[node_id, vector_id] := given[node_id, vector_id], given_vector[vector_id, parts],
        *{table}{{ node_id, vector @ 'END' }}, vector == vec(parts)
}} as _new
{{
    ?[node_id, vector_id] := *_new{{ node_id }}, *{table}{PLACES_SUFFIX}{{ node_id, vector_id }}
}} as _before
{{
    ?[vector_id, node_id] := *_before{{ node_id, vector_id }}
    :rm {table}{ITEMS_SUFFIX} {{ vector_id, node_id }}
}}
{{
    ?[node_id, vector_id] := *_new{{ node_id, vector_id }}
    :put {table}{PLACES_SUFFIX} {{ node_id => vector_id }}
}}
{{
    ?[node_id, vector_id] := *_new{{ node_id, vector_id }}
    :put {table}{ITEMS_SUFFIX} {{ vector_id, node_id }}
}}
{{
    given_vector[vector_id, vector] <- $distinct
    ?[vector_id, vector] := *_new{{ vector_id }}, given_vector[vector_id, vector]
    :put {table}{DISTINCT_SUFFIX} {{ vector_id => vector }}
}}
{}
"#,
            self.step_without_items()
        );
        let script = self.script_if_kept(&script);
        let params = [
            ("distinct".to_string(), DataValue::List(distinct)),
            ("places".to_string(), DataValue::List(places)),
        ];
        (script, params)
    }

    /// Takes those of these items out of the index that do not have their vector any more, and each vector that
    /// no other item has. An item that was embedded again in the meantime stays.
    pub(crate) fn leave(&self, items: &BTreeSet<Uuid>) -> Result<(), DbError> {
        let table = self.table;
        let script = format!(
            r#"
{{
    target[node_id] <- $ids
    {held}
    ?[node_id, vector_id] := target[node_id], *{table}{PLACES_SUFFIX}{{ node_id, vector_id }}, not held[node_id]
}} as _before
{{
    ?[vector_id, node_id] := *_before{{ node_id, vector_id }}
    :rm {table}{ITEMS_SUFFIX} {{ vector_id, node_id }}
}}
{{
    ?[node_id] := *_before{{ node_id }}
    :rm {table}{PLACES_SUFFIX} {{ node_id }}
}}
{without_items}
"#,
            held = self.rule_of_held("target[node_id]"),
            without_items = self.step_without_items()
        );
        self.run(&self.script_if_kept(&script), Database::ids_param(items))?;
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

    /// The rule `rule[node_id, distance]`: for each vector of the index, the items with the `$k` vectors that the index gives
    /// for it. `more` are further settings of the search, each with a comma after it.
    pub(crate) fn rule_of_neighbors(&self, rule: &str, more: &str) -> String {
        let table = self.table;
        format!(
            r#"
{rule}[node_id, distance] :=
    *{table}{DISTINCT_SUFFIX}{{ vector: query }},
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

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::multi_embedding::{db_ext::EmbeddingExt, hnsw_ext::HnswExt};

    /// The index holds what the current embeddings give, whichever way it came about.
    pub(crate) fn assert_index_follows(db: &Database, set: &EmbeddingSet, step: &str) {
        let table = set.rel_name.as_ref();
        let read = |script: String| -> BTreeSet<Vec<DataValue>> {
            let rows = db.raw_query(&script).expect("rows").rows;
            rows.into_iter().collect()
        };
        let current = read(format!(
            "?[node_id, vector] := *{table}{{ node_id, vector @ 'NOW' }}"
        ));
        for by in ["items", "places"] {
            let held = read(format!(
                "?[node_id, vector] := *{table}_distinct_{by}{{ node_id, vector_id }}, *{table}_distinct{{ vector_id, vector }}"
            ));
            assert_eq!(held, current, "{step}, {by}");
        }
        let vectors = read(format!("?[vector] := *{table}{{ vector @ 'NOW' }}"));
        let distinct = read(format!("?[vector] := *{table}_distinct{{ vector }}"));
        assert_eq!(distinct, vectors, "{step}");
        let ids = read(format!("?[id] := *{table}_distinct{{ vector_id: id }}"));
        assert_eq!(ids.len(), vectors.len(), "{step}");
        let indexed = read(format!(
            "?[id] := *{table}_distinct:hnsw_idx{{ layer: 0, fr_vector_id: id }}"
        ));
        assert_eq!(indexed, ids, "{step}");
    }

    /// Between any two steps, items get a first and another vector, and one is deleted.
    #[test]
    fn writes_between_the_steps_are_in_the_index() -> Result<(), ploke_error::Error> {
        let db = Database::init_with_schema()?;
        db.setup_multi_embedding()?;
        let set = db.with_active_set(|set| set.clone())?;
        db.ensure_embedding_relation(&set)?;
        let vector = |value: f32| vec![value; set.dims() as usize];
        let old: Vec<_> = (1..40)
            .map(|id| (Uuid::from_u128(id), vector(0.5)))
            .collect();
        db.update_embeddings_batch(old)?;

        let mut step = 0;
        let mut write = || -> Result<(), DbError> {
            step += 1;
            let [changed, deleted, again] = [1, 2, 3].map(|at| Uuid::from_u128(step * 5 + at));
            let first = Uuid::from_u128(100 + step);
            db.update_embeddings_batch(vec![(changed, vector(step as f32)), (first, vector(0.5))])?;
            let gone = [deleted, again].into();
            db.import_relations(db.retracted_search_rows(&gone)?)?;
            // Embedded again before the removal gets to the index
            db.update_embeddings_batch(vec![(again, vector(0.7))])?;
            db.leave_index(&gone)
        };
        let index = VectorIndex::of(&db, set.rel_name.as_ref());
        write()?;
        index.create_tables(set.dims())?;
        write()?;
        let missing = index.missing()?;
        write()?;
        index.fill(&missing)?;
        write()?;
        index.create_hnsw(set.dims())?;
        write()?;
        assert_index_follows(&db, &set, "writes between the steps");

        // Another call finds nothing to do
        assert!(index.missing()?.is_empty());
        index.create(set.dims())?;
        assert_index_follows(&db, &set, "made twice");
        index.remove()?;
        index.remove()?;
        assert!(db.relations_vec()?.iter().all(|name| !is_index_table(name)));
        write()?;
        index.create(set.dims())?;
        assert_index_follows(&db, &set, "made again");
        Ok(())
    }
}
