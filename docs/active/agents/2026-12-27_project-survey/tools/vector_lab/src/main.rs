mod data;
mod edits;
mod more;
mod plain;

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use cozo::counts::*;
use cozo::{DataValue, Db, MemStorage, Num, ScriptMutability, UuidWrapper, Vector};
use data::{describe, make, nearest};

fn run(db: &Db<MemStorage>, script: &str, params: BTreeMap<String, DataValue>) -> cozo::NamedRows {
    db.run_script(script, params, ScriptMutability::Mutable)
        .unwrap_or_else(|e| panic!("{e:?}\n{script}"))
}

fn id(i: usize) -> DataValue {
    // spread like real IDs, which are hashes
    let mut rng = data::Rng(i as u64);
    let hi = (rng.next() as u128) << 64;
    DataValue::Uuid(UuidWrapper(uuid_of(hi | i as u128)))
}
fn uuid_of(x: u128) -> uuid::Uuid {
    uuid::Uuid::from_u128(x)
}
fn list(v: &[f32]) -> DataValue {
    DataValue::List(
        v.iter()
            .map(|x| DataValue::Num(Num::Float(*x as f64)))
            .collect(),
    )
}

fn create_index(db: &Db<MemStorage>, dim: usize, m: usize, ef: usize) {
    run(
        db,
        &format!(
            "::hnsw create v:hnsw_idx {{ fields: [vector], dim: {dim}, dtype: F32, m: {m}, ef_construction: {ef}, distance: L2 }}"
        ),
        BTreeMap::new(),
    );
}

fn put(db: &Db<MemStorage>, items: &[(usize, &Vec<f32>)]) {
    let rows = items
        .iter()
        .map(|(i, v)| DataValue::List(vec![id(*i), DataValue::from(1i64), list(v)]))
        .collect();
    let script = "{ input[node_id, embedding_set_id, vector] <- $updates
        ?[node_id, embedding_set_id, vector, at] := input[node_id, embedding_set_id, vector], at = 'ASSERT'
        :put v { node_id, embedding_set_id, vector, at } }";
    run(
        db,
        script,
        BTreeMap::from([("updates".to_string(), DataValue::List(rows))]),
    );
}

fn search(db: &Db<MemStorage>, q: &[f32], k: usize, ef: usize) -> Vec<usize> {
    let script = format!(
        "?[node_id, distance] := ~v:hnsw_idx{{ node_id, embedding_set_id: s | query: vec($q), k: {k}, ef: {ef}, bind_distance: distance }}, s = 1 :order distance"
    );
    let out = db
        .run_script(
            &script,
            BTreeMap::from([("q".to_string(), list(q))]),
            ScriptMutability::Immutable,
        )
        .unwrap();
    out.rows
        .iter()
        .map(|r| match &r[0] {
            DataValue::Uuid(u) => u.0.as_u128() as u64 as usize,
            other => panic!("{other:?}"),
        })
        .collect()
}

/// Share of the nearest found, judged by distance, so that equal vectors count as each other.
fn recall(all: &[Vec<f32>], q: &[f32], found: &[usize], k: usize) -> f64 {
    let truth = nearest(all, q, k);
    let limit = truth.last().unwrap().0 * (1.0 + 1e-6) + 1e-9;
    let found: HashSet<_> = found.iter().take(k).collect();
    found
        .iter()
        .filter(|i| data::l2(&all[***i], q) <= limit)
        .count() as f64
        / truth.len() as f64
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let num = |i: usize, or: usize| args.get(i).map_or(or, |a| a.parse().unwrap());
    match args[0].as_str() {
        // describe <n> <kind>..
        "describe" => {
            for kind in &args[2..] {
                describe(kind, &make(kind, num(1, 1000), 0, 384).0);
            }
        }
        // real <backup>
        "real" => {
            let all = real(&args[1]);
            describe("stored by a model", &all);
        }
        // growth <kind> <max> <dim> <m> <ef> <delete> <batch, 0 = index last>
        "growth" => growth(
            &args[1],
            num(2, 4000),
            num(3, 384),
            num(4, 32),
            num(5, 200),
            num(6, 0),
            num(7, 32),
        ),
        // plain <kind> <max> <dim> <m> <ef> <fresh>
        "scan" => more::scan(&args[1], num(2, 4000), num(3, 384)),
        "memory" => more::memory(&args[1], num(2, 4000), num(3, 384)),
        "stale" => more::stale(),
        "reach" => more::reach(&args[1], num(2, 4000), num(3, 160)),
        // edits <kind> <items> <items of a file> <files> <keep or remove>
        "edits" => edits::edits(&args[1], num(2, 2000), num(3, 30), num(4, 1), &args[5]),
        "grid" => more::grid(&args[1], num(2, 4000)),
        "plain" => plain(
            &args[1],
            num(2, 4000),
            num(3, 384),
            num(4, 32),
            num(5, 200),
            num(6, 32),
        ),
        other => panic!("{other}"),
    }
}

fn real(path: &str) -> Vec<Vec<f32>> {
    let db = Db::new(MemStorage::default()).unwrap();
    db.initialize().unwrap();
    db.restore_backup(path).unwrap();
    let names = run(&db, "::relations", BTreeMap::new());
    let mut out = vec![];
    for row in names.rows {
        let name = row[0].get_str().unwrap().to_string();
        if name.contains(':') {
            continue;
        }
        let columns = run(&db, &format!("::columns {name}"), BTreeMap::new());
        if !columns
            .rows
            .iter()
            .any(|c| c[0].get_str() == Some("vector"))
        {
            continue;
        }
        let rows = run(
            &db,
            &format!("?[node_id, vector] := *{name}{{node_id, vector @ 'NOW'}}"),
            BTreeMap::new(),
        );
        println!("{name}: {} rows", rows.rows.len());
        for r in rows.rows {
            if let DataValue::Vec(Vector::F32(v)) = &r[1] {
                out.push(v.to_vec());
            }
        }
    }
    out
}

fn sizes(max: usize) -> Vec<usize> {
    let mut at: Vec<usize> = (0..).map(|p| 250 << p).take_while(|s| *s < max).collect();
    at.push(max);
    at
}

fn growth(kind: &str, max: usize, dim: usize, m: usize, ef: usize, delete: usize, batch: usize) {
    DELETE.store(delete as u64, Relaxed);
    println!("\ncozo {kind} dim {dim} m {m} ef_construction {ef} delete {delete} batch {batch}");
    println!(
        "{:>6} | {:>9} {:>8} {:>8} | {:>8} {:>8} {:>9} {:>9} {:>7} | {:>8} {:>8} | {:>7} {:>7} {:>8} {:>7}",
        "items",
        "d.search",
        "d.choose",
        "d.shrink",
        "expanded",
        "vectors",
        "links",
        "dead",
        "shrunk",
        "ms/item",
        "total s",
        "rec@20",
        "rec@160",
        "d/query",
        "ms/q"
    );
    let (all, queries) = make(kind, max, 50, dim);
    let db = Db::new(MemStorage::default()).unwrap();
    db.initialize().unwrap();
    run(
        &db,
        &format!(
            ":create v {{ node_id: Uuid, at: Validity => vector: <F32; {dim}>, embedding_set_id: Int }}"
        ),
        BTreeMap::new(),
    );
    if batch > 0 {
        create_index(&db, dim, m, ef);
    }
    let counts = [
        &DIST[0], &DIST[1], &DIST[2], &EXPANDED, &LOADS, &LINKS, &DEAD, &SHRUNK,
    ];
    let (mut done, mut total) = (0, Duration::ZERO);
    for size in sizes(max) {
        counts.iter().for_each(|c| c.reset());
        let window = size - done;
        let start = Instant::now();
        while done < size {
            let end = if batch == 0 {
                size
            } else {
                (done + batch).min(size)
            };
            let items: Vec<_> = (done..end).map(|i| (i, &all[i])).collect();
            put(&db, &items);
            done = end;
        }
        let fresh = batch == 0;
        if fresh {
            create_index(&db, dim, m, ef);
        }
        let took = start.elapsed();
        total = if fresh { took } else { total + took };
        // with the index made last, every size builds all of it
        let per = if fresh { size } else { window } as f64;
        let c: Vec<f64> = counts.iter().map(|c| c.get() as f64 / per).collect();
        counts.iter().for_each(|c| c.reset());
        let start = Instant::now();
        let found: Vec<_> = queries.iter().map(|q| search(&db, q, 160, 160)).collect();
        let query_ms = start.elapsed().as_secs_f64() * 1e3 / queries.len() as f64;
        let per_query = DIST[0].get() as f64 / queries.len() as f64;
        let rec = |k| {
            queries
                .iter()
                .zip(&found)
                .map(|(q, f)| recall(&all[..size], q, f, k))
                .sum::<f64>()
                / queries.len() as f64
        };
        println!(
            "{size:>6} | {:>9.0} {:>8.0} {:>8.0} | {:>8.0} {:>8.0} {:>9.0} {:>9.0} {:>7.1} | {:>8.2} {:>8.1} | {:>7.3} {:>7.3} {per_query:>8.0} {query_ms:>7.2}",
            c[0],
            c[1],
            c[2],
            c[3],
            c[4],
            c[5],
            c[6],
            c[7],
            took.as_secs_f64() * 1e3 / per,
            total.as_secs_f64(),
            rec(20),
            rec(160)
        );
        if fresh && size != max {
            run(&db, "::hnsw drop v:hnsw_idx", BTreeMap::new());
        }
    }
}

fn plain(kind: &str, max: usize, dim: usize, m: usize, ef: usize, fresh: usize) {
    println!(
        "\nplain HNSW {kind} dim {dim} m {m} ef_construction {ef}, links of a new item {fresh}"
    );
    println!(
        "{:>6} | {:>9} {:>9} | {:>8} {:>8} | {:>7} {:>7} {:>8}",
        "items", "d.search", "d.choose", "ms/item", "total s", "rec@20", "rec@160", "d/query"
    );
    let (all, queries) = make(kind, max, 50, dim);
    let mut index = plain::Plain::new(&all, m, fresh, ef);
    let (mut done, mut total) = (0, Duration::ZERO);
    for size in sizes(max) {
        index.dists = [0; 2];
        let (window, start) = ((size - done) as f64, Instant::now());
        (done..size).for_each(|i| index.add(i));
        done = size;
        let took = start.elapsed();
        total += took;
        let [search, choose] = index.dists.map(|d| d as f64 / window);
        index.dists = [0; 2];
        let found: Vec<_> = queries.iter().map(|q| index.find(q, 160, 160)).collect();
        let per_query = index.dists[0] as f64 / queries.len() as f64;
        let rec = |k| {
            queries
                .iter()
                .zip(&found)
                .map(|(q, f)| recall(&all[..size], q, f, k))
                .sum::<f64>()
                / queries.len() as f64
        };
        println!(
            "{size:>6} | {search:>9.0} {choose:>9.0} | {:>8.2} {:>8.1} | {:>7.3} {:>7.3} {per_query:>8.0}",
            took.as_secs_f64() * 1e3 / window,
            total.as_secs_f64(),
            rec(20),
            rec(160)
        );
    }
}
