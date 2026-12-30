//! How many items of a package share their text with others, and what the vector index then finds.
//!
//! `cargo run --release -p ploke-db --example equal_texts -- <folder>..`
//!
//! Compares an index with a place for every item, as it was until 2026-12-30, with one that has each different vector
//! once. The vectors are made up (`clustered`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::Instant;

use cozo::{DataValue, ScriptMutability, UuidWrapper};
use ploke_core::ItemText;
use ploke_core::embeddings::EmbeddingSet;
use ploke_db::Database;
use ploke_db::multi_embedding::{db_ext::EmbeddingExt, hnsw_ext::HnswExt, schema::EmbeddingSetExt};
use uuid::Uuid;

/// Random numbers (SplitMix64).
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut bits = self.0;
        bits = (bits ^ (bits >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        bits ^ (bits >> 31)
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn vector(&mut self, dims: usize) -> Vec<f64> {
        let normal = |_| {
            let (size, turn) = (self.unit().max(1e-300), self.unit());
            (-2.0 * size.ln()).sqrt() * (std::f64::consts::TAU * turn).cos()
        };
        (0..dims).map(normal).collect()
    }
}

fn add(sum: &mut [f64], weight: f64, vector: &[f64]) {
    let parts = sum.iter_mut().zip(vector);
    parts.for_each(|(sum, part)| *sum += weight * part);
}

/// `count` vectors like those of `cluster:24:0.25` in `vector_lab`, fitted to the vectors of a real model: a shared
/// direction, a module of about 100 texts, a type of about 10, the text itself, and a little noise.
fn clustered(count: usize, dims: usize) -> Vec<Vec<f64>> {
    let mut random = Random(7);
    let basis: Vec<_> = (0..24).map(|_| random.vector(dims)).collect();
    let shared = random.vector(dims);
    let point = |random: &mut Random| {
        let mut point = vec![0.0; dims];
        for (weight, direction) in random.vector(24).iter().zip(&basis) {
            add(&mut point, weight / 24f64.sqrt(), direction);
        }
        point
    };
    let modules: Vec<_> = (0..(count / 100).max(1))
        .map(|_| point(&mut random))
        .collect();
    let types: Vec<_> = (0..(count / 10).max(1))
        .map(|_| (random.next() as usize % modules.len(), point(&mut random)))
        .collect();
    let text = |_| {
        let (module, of_type) = &types[random.next() as usize % types.len()];
        let mut vector = vec![0.0; dims];
        add(&mut vector, 0.8, &shared);
        add(&mut vector, 0.6, &modules[*module]);
        add(&mut vector, 0.6, of_type);
        add(&mut vector, 0.5, &point(&mut random));
        add(&mut vector, 0.25, &random.vector(dims));
        let length = vector.iter().map(|part| part * part).sum::<f64>().sqrt();
        vector.iter_mut().for_each(|part| *part /= length);
        vector
    };
    (0..count).map(text).collect()
}

struct Item {
    id: Uuid,
    text: String,
    made: bool,
}

fn items(db: &Database) -> Vec<Item> {
    let mut files: HashMap<PathBuf, Vec<u8>> = HashMap::new();
    let nodes = db.get_all_snippet_nodes().expect("items");
    nodes
        .into_iter()
        .filter_map(|node| match node {
            // These have no vector
            ItemText::Docs(_) => None,
            ItemText::Made(item) => Some(Item {
                id: item.id,
                text: item.text,
                made: true,
            }),
            ItemText::InFile(item) => {
                let read = || std::fs::read(&item.file_path).expect("a source file");
                let file = files.entry(item.file_path.clone()).or_insert_with(read);
                let text = &file[item.start_byte..item.end_byte];
                Some(Item {
                    id: item.id,
                    text: String::from_utf8(text.to_vec()).expect("text"),
                    made: false,
                })
            }
        })
        .collect()
}

/// Which items a search with 160 places does not find by their own vector.
fn lost(db: &Database, items: &[Item], vectors: &HashMap<Uuid, Vec<f64>>, rule: &str) -> usize {
    let not_found = items.iter().filter(|item| {
        let parts = vectors[&item.id].iter().map(|part| DataValue::from(*part));
        let query = DataValue::List(parts.collect());
        let params = BTreeMap::from([("query".to_string(), query)]);
        let rows = db.run_script(rule, params, ScriptMutability::Immutable);
        let rows = rows.expect("a search").rows;
        !rows
            .iter()
            .any(|row| row[0] == DataValue::Uuid(UuidWrapper(item.id)))
    });
    not_found.count()
}

fn report(folder: &Path) {
    let mut parsed = syn_parser::try_run_phases_and_merge(folder).expect("the package parses");
    let trees = parsed.extract_module_trees();
    let graph = parsed.extract_merged_graph().expect("a graph");
    let db = Database::init_with_schema().expect("a database");
    db.setup_multi_embedding().expect("tables");
    db.store_crate(graph, &trees).expect("stored");

    let start = Instant::now();
    let pending = db.list_pending().expect("listed");
    let listed = start.elapsed().as_secs_f64();
    for batch in pending.chunks(32) {
        db.read_pending(batch).expect("read");
    }
    let batches = start.elapsed().as_secs_f64();
    let start = Instant::now();
    let searched = db.get_all_snippet_nodes().expect("items").len();
    let all = start.elapsed().as_secs_f64();
    let items = items(&db);
    let mut groups: BTreeMap<&str, Vec<&Item>> = BTreeMap::new();
    for item in &items {
        groups.entry(&item.text).or_default().push(item);
    }
    let count = |keep: &dyn Fn(&Item, usize) -> bool| {
        let of_group = |group: &Vec<&Item>| {
            let kept = group.iter().filter(|item| keep(item, group.len()));
            kept.count()
        };
        groups.values().map(of_group).sum::<usize>()
    };
    let largest = groups.values().map(Vec::len).max().unwrap_or(0);
    println!("{}", folder.file_name().unwrap().to_string_lossy());
    println!(
        "  {} to embed: listed in {listed:.2} s, with batches of 32 {batches:.2} s; {searched} for keywords: {all:.2} s",
        pending.len()
    );
    println!(
        "  items {} (made {}), different texts {}, largest group {largest}",
        items.len(),
        count(&|item, _| item.made),
        groups.len(),
    );
    println!(
        "  share a text: {} (made {}); in groups over 64: {} (made {})",
        count(&|_, size| size > 1),
        count(&|item, size| size > 1 && item.made),
        count(&|_, size| size > 64),
        count(&|item, size| size > 64 && item.made),
    );

    let set: EmbeddingSet = db.with_active_set(|set| set.clone()).expect("the set");
    let dims = set.dims() as usize;
    let made_up = clustered(groups.len(), dims);
    let mut vectors: HashMap<Uuid, Vec<f64>> = HashMap::new();
    for (group, vector) in groups.values().zip(made_up) {
        let ids = group.iter().map(|item| (item.id, vector.clone()));
        vectors.extend(ids);
    }
    let write = || {
        for batch in items.chunks(32) {
            let batch = batch
                .iter()
                .map(|item| (item.id, vectors[&item.id].clone()));
            EmbeddingExt::update_embeddings_batch(&db, batch.collect(), &set).expect("written");
        }
    };
    let table = set.rel_name().as_ref();
    let search = "query: vec($query), k: 160, ef: 160";

    let start = Instant::now();
    let create = format!(
        "::hnsw create {table}:every {{ fields: [vector], dim: {dims}, dtype: F32, m: 32, ef_construction: 200, distance: L2 }}"
    );
    db.raw_query_mut(&create).expect("an index of every item");
    write();
    let time = start.elapsed().as_secs_f64();
    let rule = format!("?[id] := ~{table}:every{{ node_id: id | {search} }}");
    let every = lost(&db, &items, &vectors, &rule);
    println!("  a place for every item: written in {time:.1} s, not found {every}");
    db.raw_query_mut(&format!("::hnsw drop {table}:every"))
        .expect("dropped");
    let all: BTreeSet<Uuid> = items.iter().map(|item| item.id).collect();
    let pasts =
        format!("?[node_id, at] := *{table}{{ node_id, at }} :rm {table} {{ node_id, at }}");
    db.raw_query_mut(&pasts).expect("emptied");
    assert_eq!(db.current_vectors(&all).expect("vectors").len(), 0);

    let start = Instant::now();
    db.create_embedding_index(&set).expect("an index");
    write();
    let time = start.elapsed().as_secs_f64();
    let rule = format!(
        "?[id] := ~{table}_distinct:hnsw_idx{{ vector_id | {search} }}, *{table}_distinct_items{{ vector_id, node_id: id }}"
    );
    let once = lost(&db, &items, &vectors, &rule);
    println!("  each vector once: written in {time:.1} s, not found {once}");
}

fn main() {
    let folders: Vec<_> = std::env::args().skip(1).map(PathBuf::from).collect();
    assert!(!folders.is_empty(), "usage: equal_texts <folder>..");
    folders.iter().for_each(|folder| report(folder));
}
