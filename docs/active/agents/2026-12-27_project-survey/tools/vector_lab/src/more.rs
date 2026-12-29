use std::collections::BTreeMap;
use std::time::Instant;

use cozo::counts::*;
use cozo::{DataValue, Db, MemStorage, ScriptMutability};

use crate::data::{make, nearest};
use crate::{create_index, id, list, put, recall, run, search, sizes};

const CREATE: &str =
    ":create v { node_id: Uuid, at: Validity => vector: <F32; 384>, embedding_set_id: Int }";

pub fn fresh(dim: usize) -> Db<MemStorage> {
    let db = Db::new(MemStorage::default()).unwrap();
    db.initialize().unwrap();
    run(
        &db,
        &CREATE.replace("384", &dim.to_string()),
        BTreeMap::new(),
    );
    db
}

fn ids(out: &cozo::NamedRows) -> Vec<usize> {
    let number = |v: &DataValue| match v {
        DataValue::Uuid(u) => u.0.as_u128() as u64 as usize,
        other => panic!("{other:?}"),
    };
    out.rows.iter().map(|r| number(&r[0])).collect()
}

/// The nearest by reading every vector: in a query, and from vectors kept in memory.
pub fn scan(kind: &str, max: usize, dim: usize) {
    println!("\nscan {kind} dim {dim}");
    let (all, queries) = make(kind, max, 50, dim);
    let db = fresh(dim);
    let mut done = 0;
    let script = "?[node_id, distance] := *v{node_id, vector, embedding_set_id: 1 @ 'NOW'}, distance = l2_dist(vector, vec($q)) :order distance :limit 160";
    for size in sizes(max) {
        let items: Vec<_> = (done..size).map(|i| (i, &all[i])).collect();
        put(&db, &items);
        done = size;
        let start = Instant::now();
        let ask = |q: &Vec<f32>| {
            db.run_script(
                script,
                BTreeMap::from([("q".to_string(), list(q))]),
                ScriptMutability::Immutable,
            )
            .unwrap()
        };
        let found: Vec<_> = queries.iter().map(|q| ids(&ask(q))).collect();
        let took = start.elapsed().as_secs_f64() * 1e3 / queries.len() as f64;
        let right: f64 = queries
            .iter()
            .zip(&found)
            .map(|(q, f)| recall(&all[..size], q, f, 160))
            .sum::<f64>()
            / queries.len() as f64;
        let start = Instant::now();
        let near: f64 = queries
            .iter()
            .map(|q| nearest(&all[..size], q, 160)[0].0)
            .sum();
        let memory = start.elapsed().as_secs_f64() * 1e3 / queries.len() as f64;
        println!(
            "{size:>6} | query {took:>7.2} ms, rec@160 {right:.3} | in memory {memory:>6.2} ms ({near:.0})"
        );
    }
}

/// Is an item found by a vector that it no longer has?
pub fn stale() {
    let (all, _) = make("cluster:24:0.25", 300, 0, 384);
    let db = fresh(384);
    create_index(&db, 384, 32, 200);
    let items: Vec<_> = (0..200).map(|i| (i, &all[i])).collect();
    put(&db, &items);
    let old = "?[node_id, at, vector, embedding_set_id] := *v{node_id, vector, embedding_set_id @ 'NOW'}, node_id = $id, at = 'RETRACT'";
    let old = run(&db, old, BTreeMap::from([("id".to_string(), id(0))]));
    db.import_relations(BTreeMap::from([("v".to_string(), old)]))
        .unwrap();
    println!(
        "item 0 retracted by an import, searched by its vector: {:?}",
        search(&db, &all[0], 3, 160)
    );
    put(&db, &[(0, &all[250])]);
    println!(
        "item 0 with a new vector, searched by its old one: {:?}",
        search(&db, &all[0], 3, 160)
    );
    let edit = |_| {
        put(&db, &[(1, &all[251])]);
        let rows = run(
            &db,
            "?[count(a)] := *v:hnsw_idx{layer: 0, fr_at: a}",
            BTreeMap::new(),
        );
        rows.rows[0][0].get_int().unwrap()
    };
    println!(
        "rows of the index after each of 20 edits of item 1: {:?}",
        (0..20).map(edit).collect::<Vec<_>>()
    );
}

/// Whether each item is found by its own vector, or one equal to it, among the first `k`.
pub fn reach(kind: &str, max: usize, k: usize) {
    let (all, _) = make(kind, max, 0, 384);
    let db = fresh(384);
    create_index(&db, 384, 32, 200);
    let items: Vec<_> = (0..max).map(|i| (i, &all[i])).collect();
    items.chunks(32).for_each(|c| put(&db, c));
    let mut lost: BTreeMap<Vec<u32>, usize> = BTreeMap::new();
    for v in &all {
        let best = search(&db, v, k, k.max(10));
        if crate::data::l2(&all[best[0]], v) > 1e-9 {
            *lost
                .entry(v.iter().map(|x| x.to_bits()).collect())
                .or_default() += 1;
        }
    }
    let mut groups: Vec<_> = lost.values().copied().collect();
    groups.sort_by(|a, b| b.cmp(a));
    println!(
        "{kind} {max} items, k {k}: not found by their own vector {} items, {} vectors, of groups {:?}",
        groups.iter().sum::<usize>(),
        groups.len(),
        &groups[..groups.len().min(12)]
    );
}

/// Parameters of the index: cost of building, and what a search finds.
pub fn grid(kind: &str, max: usize) {
    println!(
        "\n{kind} {max} items\n{:>3} {:>4} | {:>7} {:>9} | {:>7} {:>7} {:>7}",
        "m", "ef", "build s", "distances", "rec@20", "rec@160", "ms/q"
    );
    let (all, queries) = make(kind, max, 200, 384);
    for (m, ef) in [
        (32, 200),
        (32, 100),
        (16, 200),
        (16, 100),
        (16, 64),
        (8, 100),
        (8, 20),
    ] {
        let db = fresh(384);
        create_index(&db, 384, m, ef);
        DIST.iter().for_each(|d| d.reset());
        let start = Instant::now();
        let items: Vec<_> = (0..max).map(|i| (i, &all[i])).collect();
        items.chunks(32).for_each(|c| put(&db, c));
        let build = start.elapsed().as_secs_f64();
        let distances = DIST.iter().map(|d| d.get()).sum::<u64>() / max as u64;
        let start = Instant::now();
        let found: Vec<_> = queries.iter().map(|q| search(&db, q, 160, 160)).collect();
        let ms = start.elapsed().as_secs_f64() * 1e3 / queries.len() as f64;
        let rec = |k| {
            queries
                .iter()
                .zip(&found)
                .map(|(q, f)| recall(&all, q, f, k))
                .sum::<f64>()
                / queries.len() as f64
        };
        println!(
            "{m:>3} {ef:>4} | {build:>7.1} {distances:>9} | {:>7.3} {:>7.3} {ms:>7.2}",
            rec(20),
            rec(160)
        );
    }
}

/// Memory in use with the vectors, and with the index beside them.
pub fn memory(kind: &str, max: usize, dim: usize) {
    let used = || {
        let text = std::fs::read_to_string("/proc/self/status").unwrap();
        let line = text.lines().find(|l| l.starts_with("VmRSS")).unwrap();
        line.split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<f64>()
            .unwrap()
            / 1024.0
    };
    let (all, _) = make(kind, max, 0, dim);
    let before = used();
    let db = fresh(dim);
    let items: Vec<_> = (0..max).map(|i| (i, &all[i])).collect();
    items.chunks(32).for_each(|c| put(&db, c));
    let vectors = used();
    create_index(&db, dim, 32, 200);
    let index = used();
    let rows = run(
        &db,
        "?[count(a)] := *v:hnsw_idx{layer, fr_node_id: a}",
        BTreeMap::new(),
    );
    println!(
        "{kind} {max} items dim {dim}: vectors {:.0} MiB, index {:.0} MiB more, {:?} rows",
        vectors - before,
        index - vectors,
        rows.rows[0][0]
    );
}
