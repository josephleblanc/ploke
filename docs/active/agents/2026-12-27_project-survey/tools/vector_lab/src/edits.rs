//! What the vectors that edits replaced do to a search.
//!
//! An edit gives every item of its file a new row, as ploke does: one item with new code, the others with the
//! same vector as before.

use std::collections::{BTreeMap, HashSet};
use std::time::Instant;

use cozo::counts::*;
use cozo::{DataValue, Db, MemStorage};

use crate::data::{l2, make, nearest};
use crate::{create_index, id, list, put, run};

/// `keep`: what an edit replaces stays in the index. `remove`: it is taken out and put back by an import.
pub fn edits(kind: &str, items: usize, size: usize, files: usize, mode: &str) {
    println!(
        "\nedits {kind}, {items} items, files of {size}, {files} of them edited in turn, {mode}"
    );
    println!(
        "{:>5} | {:>8} {:>8} | {:>9} {:>9} {:>8} {:>8} {:>7} {:>7} | {:>9} {:>9} {:>8} | {:>12} | {:>6} {:>8} | {:>9} {:>9}",
        "edits",
        "index",
        "links",
        "dead near",
        "dead any",
        "cur near",
        "cur any",
        "@20",
        "@160",
        "ms near",
        "ms any",
        "d near",
        "lost",
        "k",
        "ms at k",
        "out ms",
        "embed ms"
    );
    let (mut all, queries) = make(kind, items, 50, 384);
    // The vectors that new code gets: the item moved by a tenth of the way to another
    let fresh_code = make(kind, 400, 0, 384).0;
    let mut left: Vec<usize> = (0..items).collect();
    let folder: Vec<Vec<usize>> = (0..files)
        .map(|_| {
            let first = all[left[0]].clone();
            left.sort_by(|a, b| l2(&all[*a], &first).total_cmp(&l2(&all[*b], &first)));
            left.drain(..size).collect()
        })
        .collect();
    let db = crate::more::fresh(384);
    create_index(&db, 384, 32, 200);
    let rows: Vec<_> = all.iter().enumerate().collect();
    rows.chunks(32).for_each(|c| put(&db, c));

    let (mut out, mut embed) = (0.0, 0.0);
    let mut since = 0;
    for edit in 0..=200usize {
        if edit > 0 {
            let file = &folder[edit % files];
            let changed = file[edit % size];
            let to = &fresh_code[edit];
            all[changed] = all[changed]
                .iter()
                .zip(to)
                .map(|(a, b)| 0.9 * a + 0.1 * b)
                .collect();
            let start = Instant::now();
            retract(&db, file, mode == "remove");
            out += start.elapsed().as_secs_f64() * 1e3;
            let start = Instant::now();
            put(
                &db,
                &file.iter().map(|i| (*i, &all[*i])).collect::<Vec<_>>(),
            );
            embed += start.elapsed().as_secs_f64() * 1e3;
            since += 1;
        }
        if ![0, 1, 5, 20, 100, 200].contains(&edit) {
            continue;
        }
        let near: Vec<_> = folder
            .iter()
            .take(5)
            .flatten()
            .take(50)
            .map(|i| all[*i].clone())
            .collect();
        let near = ask(&db, &all, &near, 160);
        let any = ask(&db, &all, &queries, 160);
        let mut k = 160;
        let mut wide = ask(
            &db,
            &all,
            &folder[0]
                .iter()
                .take(20)
                .map(|i| all[*i].clone())
                .collect::<Vec<_>>(),
            k,
        );
        while wide.current < 160.0 && k < 100_000 {
            k *= 2;
            wide = ask(
                &db,
                &all,
                &folder[0]
                    .iter()
                    .take(20)
                    .map(|i| all[*i].clone())
                    .collect::<Vec<_>>(),
                k,
            );
        }
        let lost = [10, 160].map(|k| lost(&db, &all, k));
        let reached: HashSet<_> = found(&db, &all[0], 20_000)
            .iter()
            .map(|(item, _)| *item)
            .collect();
        let count = |script: &str| {
            run(&db, script, BTreeMap::new()).rows[0][0]
                .get_int()
                .unwrap()
        };
        println!(
            "{edit:>5} | {:>8} {:>8} | {:>9.1} {:>9.1} {:>8.1} {:>8.1} {:>7.3} {:>7.3} | {:>9.2} {:>9.2} {:>8.0} | {:>12} | {k:>6} {:>8.2} | {:>9.2} {:>9.2}",
            count(
                "?[count(b)] := *v:hnsw_idx{layer: 0, fr_node_id: a, fr_at: t, to_node_id: a, to_at: t}, b = [a, t]"
            ),
            count("?[count(a)] := *v:hnsw_idx{layer, fr_node_id: a}"),
            near.dead,
            any.dead,
            near.current,
            any.current,
            (near.recall[0] + any.recall[0]) / 2.0,
            (near.recall[1] + any.recall[1]) / 2.0,
            near.ms,
            any.ms,
            near.distances,
            format!("{}/{}/{}", lost[0], lost[1], items - reached.len()),
            wide.ms,
            out / f64::max(since as f64, 1.0),
            embed / f64::max(since as f64, 1.0),
        );
        (out, embed, since) = (0.0, 0.0, 0);
    }
    // A new index of the same items, to compare with
    let db = crate::more::fresh(384);
    create_index(&db, 384, 32, 200);
    let rows: Vec<_> = all.iter().enumerate().collect();
    rows.chunks(32).for_each(|c| put(&db, c));
    println!(
        "a new index: lost {}/{}",
        lost(&db, &all, 10),
        lost(&db, &all, 160)
    );
}

fn retract(db: &Db<MemStorage>, file: &[usize], remove: bool) {
    let ids = DataValue::List(file.iter().map(|i| DataValue::List(vec![id(*i)])).collect());
    let script = "wanted[id] <- $ids
        ?[node_id, at, vector, embedding_set_id] := wanted[node_id], *v{node_id, at, vector, embedding_set_id @ 'NOW'}";
    let old = run(db, script, BTreeMap::from([("ids".to_string(), ids)]));
    assert_eq!(old.rows.len(), file.len());
    let mut gone = old.clone();
    gone.rows
        .iter_mut()
        .for_each(|row| row[1] = DataValue::from("RETRACT"));
    db.import_relations(BTreeMap::from([("v".to_string(), gone)]))
        .unwrap();
    if remove {
        let keys = old
            .rows
            .iter()
            .map(|row| DataValue::List(row[..2].to_vec()))
            .collect();
        let keys = BTreeMap::from([("keys".to_string(), DataValue::List(keys))]);
        run(db, "?[node_id, at] <- $keys :rm v { node_id, at }", keys);
        db.import_relations(BTreeMap::from([("v".to_string(), old)]))
            .unwrap();
    }
}

/// How many items are not found by the vector they have now, among the first `k`
fn lost(db: &Db<MemStorage>, all: &[Vec<f32>], k: usize) -> usize {
    let has = |v: &&Vec<f32>| !found(db, v, k).iter().any(|(_, hit)| l2(hit, v) < 1e-9);
    all.iter().filter(has).count()
}

/// The hits of one search: the number of the item, and the vector that was found.
fn found(db: &Db<MemStorage>, q: &[f32], k: usize) -> Vec<(usize, Vec<f32>)> {
    let script = format!(
        "?[node_id, at, distance, vector] := ~v:hnsw_idx{{ node_id, at, vector | query: vec($q), k: {k}, ef: {k}, bind_distance: distance }} :order distance"
    );
    let rows = run(db, &script, BTreeMap::from([("q".to_string(), list(q))])).rows;
    let read = |row: &Vec<DataValue>| match (&row[0], &row[3]) {
        (DataValue::Uuid(id), DataValue::Vec(cozo::Vector::F32(v))) => {
            (id.0.as_u128() as u64 as usize, v.to_vec())
        }
        other => panic!("{other:?}"),
    };
    rows.iter().map(read).collect()
}

struct Asked {
    /// Places taken by a vector that is not that of its item now, or that repeats an item
    dead: f64,
    current: f64,
    /// At 20 and at 160
    recall: [f64; 2],
    ms: f64,
    distances: f64,
}

fn ask(db: &Db<MemStorage>, all: &[Vec<f32>], queries: &[Vec<f32>], k: usize) -> Asked {
    let n = queries.len() as f64;
    DIST[0].reset();
    let start = Instant::now();
    let hits: Vec<_> = queries.iter().map(|q| found(db, q, k)).collect();
    let ms = start.elapsed().as_secs_f64() * 1e3 / n;
    let distances = DIST[0].get() as f64 / n;
    let mut asked = Asked {
        dead: 0.0,
        current: 0.0,
        recall: [0.0; 2],
        ms,
        distances,
    };
    for (q, hits) in queries.iter().zip(&hits) {
        let mut seen = HashSet::new();
        let current: Vec<usize> = hits
            .iter()
            .filter(|(item, vector)| l2(vector, &all[*item]) < 1e-9 && seen.insert(*item))
            .map(|(item, _)| *item)
            .collect();
        asked.dead += (hits.len() - current.len()) as f64 / n;
        asked.current += current.len() as f64 / n;
        for (at, k) in [20, 160].into_iter().enumerate() {
            let limit = nearest(all, q, k).last().unwrap().0 * (1.0 + 1e-6) + 1e-9;
            let right = current
                .iter()
                .take(k)
                .filter(|i| l2(&all[**i], q) <= limit)
                .count();
            asked.recall[at] += right as f64 / k as f64 / n;
        }
    }
    asked
}
