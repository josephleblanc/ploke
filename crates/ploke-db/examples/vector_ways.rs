//! Compares ways to find the items with the nearest vectors, for vectors of any length (`vector-index-wren.md`).
//!
//! `cargo run --release -p ploke-db --example vector_ways -- <command>`:
//! - `size <vectors> <length> <items> <minutes> <folder>..`: time, memory and recall. The items are those of the packages in the
//!   folders. The index is left unfinished after so many minutes, and the searches then use the items it has.
//! - `edits <vectors> <length> <items> <searches> <seed>`: which items are lost after edits.
//! - `build <vectors> <length> <items> <m> <ef_construction> <batches | once | memory>`: what making the index costs.
//! - `queries <vectors> <length> <items>`: the queries that the app has had for the index, and what the best one reads.
//! - `split <vectors> <length> <items> <m> <ef_construction> <minutes>`: the way `split`, before and after edits.
//! - `memory <vectors> <length> <items>`: the ways `block` and `short`.
//! - `history <length>`: the space that old embeddings take in their table.
//! - `models <folder>`: two models for the items of one package, and an edit.
//! - `lengths <length>`: what a search finds if vectors do not have length 1.
//!
//! `<vectors>` is `cluster`, `random` or `real` (the fixture with a local model; length and items follow from it).
//!
//! - `exact`: every vector is compared, in Cozo, as `nearest_items` does it.
//! - `block`: every vector is compared, over a copy in memory.
//! - `index`: the HNSW index of Cozo, which a vector leaves when no item has it any more.
//! - `kept`: the same index, but old vectors stay in it and are left out of the hits.
//! - `split`: an index that does not change after it is made, and a small table of the vectors written since, all compared.
//! - `short`: every vector is compared in memory with one byte for each number, and the best of them again in Cozo.
//! - `links in memory`: the links of the index and the vectors in plain memory, to count distances and to see what Cozo adds.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::Instant;

use cozo::{DataValue, ScriptMutability, UuidWrapper, Vector};
use ploke_core::RetrievalScope;
use ploke_core::embeddings::{
    EmbeddingModelId, EmbeddingProviderSlug, EmbeddingSet, EmbeddingShape,
};
use ploke_db::multi_embedding::db_ext::{ABOVE_WANTED_RULES, COMPUTE_ONCE, EmbeddingExt};
use ploke_db::multi_embedding::hnsw_ext::{HnswExt, KindSearch};
use ploke_db::multi_embedding::schema::EmbeddingSetExt;
use ploke_db::{Database, NodeType};
use rayon::prelude::*;
use serde_json::{Value, json};
use uuid::Uuid;

// ---- memory ----

/// Counts the bytes in use while [`COUNT`] is set. It is off during searches.
struct Counting;
static COUNT: AtomicBool = AtomicBool::new(true);
static BYTES: AtomicI64 = AtomicI64::new(0);

fn count(bytes: i64) {
    if COUNT.load(Ordering::Relaxed) {
        BYTES.fetch_add(bytes, Ordering::Relaxed);
    }
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size() as i64);
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count(layout.size() as i64);
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        count(-(layout.size() as i64));
        unsafe { System.dealloc(at, layout) }
    }
    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count(size as i64 - layout.size() as i64);
        unsafe { System.realloc(at, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn megabytes() -> f64 {
    BYTES.load(Ordering::Relaxed) as f64 / 1e6
}

fn most_memory() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").expect("Linux");
    let line = status.lines().find(|line| line.starts_with("VmHWM:"));
    let kilobytes = line.and_then(|line| line.split_whitespace().nth(1)?.parse::<u64>().ok());
    kilobytes.expect("a number") / 1000
}

// ---- vectors ----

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

    fn below(&mut self, end: usize) -> usize {
        (self.next() % end as u64) as usize
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn vector(&mut self, dims: usize) -> Vec<f32> {
        let normal = |_| {
            let (size, turn) = (self.unit().max(1e-300), self.unit());
            ((-2.0 * size.ln()).sqrt() * (std::f64::consts::TAU * turn).cos()) as f32
        };
        (0..dims).map(normal).collect()
    }
}

fn add(sum: &mut [f32], weight: f32, vector: &[f32]) {
    let parts = sum.iter_mut().zip(vector);
    parts.for_each(|(sum, part)| *sum += weight * part);
}

fn to_length_one(vector: &mut [f32]) {
    let length = vector.iter().map(|part| part * part).sum::<f32>().sqrt();
    vector.iter_mut().for_each(|part| *part /= length);
}

/// Where vectors come from.
enum Source {
    /// `cluster:24:0.25` of `vector_lab`, fitted to the vectors of a real model: a shared direction, a module of about 100
    /// items, a type of about 10, the item itself, and a little noise.
    Cluster {
        random: Random,
        basis: Vec<Vec<f32>>,
        shared: Vec<f32>,
        modules: Vec<Vec<f32>>,
        types: Vec<(usize, Vec<f32>)>,
    },
    Random(Random, usize),
    /// Vectors that no item has now. One that an edit replaces is used again later.
    Real(VecDeque<Vec<f32>>),
}

fn subspace_point(random: &mut Random, basis: &[Vec<f32>]) -> Vec<f32> {
    let mut point = vec![0.0; basis[0].len()];
    for (weight, direction) in random.vector(basis.len()).iter().zip(basis) {
        add(&mut point, weight / (basis.len() as f32).sqrt(), direction);
    }
    point
}

impl Source {
    fn new(kind: &str, dims: usize, items: usize, seed: u64) -> Self {
        let mut random = Random(seed);
        match kind {
            "random" => Self::Random(random, dims),
            "cluster" => {
                let basis: Vec<_> = (0..24).map(|_| random.vector(dims)).collect();
                let shared = random.vector(dims);
                let modules: Vec<_> = (0..(items / 100).max(1))
                    .map(|_| subspace_point(&mut random, &basis))
                    .collect();
                let types = (0..(items / 10).max(1))
                    .map(|_| {
                        let module = random.below(modules.len());
                        (module, subspace_point(&mut random, &basis))
                    })
                    .collect();
                Self::Cluster {
                    random,
                    basis,
                    shared,
                    modules,
                    types,
                }
            }
            other => panic!("unknown vectors: {other}"),
        }
    }

    fn next(&mut self) -> Vec<f32> {
        match self {
            Self::Random(random, dims) => {
                let mut vector = random.vector(*dims);
                to_length_one(&mut vector);
                vector
            }
            Self::Real(free) => free.pop_front().expect("a free vector"),
            Self::Cluster {
                random,
                basis,
                shared,
                modules,
                types,
            } => {
                let (module, of_type) = &types[random.below(types.len())];
                let mut vector = vec![0.0; shared.len()];
                add(&mut vector, 0.8, shared);
                add(&mut vector, 0.6, &modules[*module]);
                add(&mut vector, 0.6, of_type);
                add(&mut vector, 0.5, &subspace_point(random, basis));
                add(&mut vector, 0.25, &random.vector(shared.len()));
                to_length_one(&mut vector);
                vector
            }
        }
    }

    fn give_back(&mut self, vector: Vec<f32>) {
        if let Self::Real(free) = self {
            free.push_back(vector);
        }
    }
}

/// The vectors of `fixture_nodes` from a real model, in a fixed random order.
fn real_vectors() -> Vec<Vec<f32>> {
    let fixture = &ploke_test_utils::FIXTURE_NODES_LOCAL_EMBEDDINGS;
    let db = ploke_test_utils::fixture_dbs::fresh_backup_fixture_db(fixture).expect("the fixture");
    let set = db.with_active_set(|set| set.clone()).expect("a set");
    let script = format!(
        "?[node_id, vector] := *{}{{ node_id, vector @ 'NOW' }}",
        set.rel_name
    );
    let rows = db.raw_query(&script).expect("vectors").rows;
    let mut vectors: Vec<Vec<f32>> = rows.iter().map(|row| parts(&row[1])).collect();
    let all = vectors.len();
    vectors.sort_by(|a, b| a.partial_cmp(b).expect("numbers"));
    vectors.dedup();
    println!("{}", json!({"real": all, "different": vectors.len()}));
    let mut random = Random(11);
    for end in (1..vectors.len()).rev() {
        vectors.swap(end, random.below(end + 1));
    }
    vectors
}

fn parts(value: &DataValue) -> Vec<f32> {
    match value {
        DataValue::Vec(Vector::F32(parts)) => parts.to_vec(),
        other => panic!("not a vector: {other:?}"),
    }
}

// ---- the copy in memory ----

#[inline(always)]
fn squared_distance(a: &[f32], b: &[f32]) -> f32 {
    let mut sums = [0f32; 32];
    let (a_parts, b_parts) = (a.chunks_exact(32), b.chunks_exact(32));
    let rest = a_parts.remainder().iter().zip(b_parts.remainder());
    let rest: f32 = rest.map(|(a, b)| (a - b) * (a - b)).sum();
    for (a, b) in a_parts.zip(b_parts) {
        for at in 0..32 {
            let apart = a[at] - b[at];
            sums[at] += apart * apart;
        }
    }
    sums.iter().sum::<f32>() + rest
}

/// For any processor.
fn scan(block: &[f32], query: &[f32], out: &mut Vec<f32>) {
    let vectors = block.chunks_exact(query.len());
    out.extend(vectors.map(|vector| squared_distance(vector, query)));
}

/// The same code, with instructions for eight numbers at once.
#[target_feature(enable = "avx2")]
fn scan_avx2(block: &[f32], query: &[f32], out: &mut Vec<f32>) {
    let vectors = block.chunks_exact(query.len());
    out.extend(vectors.map(|vector| squared_distance(vector, query)));
}

#[derive(Clone, Copy, PartialEq)]
enum How {
    Any,
    Avx2,
    Threads,
}

/// Every current vector in one piece of memory.
struct Block {
    dims: usize,
    numbers: Vec<f32>,
    ids: Vec<Uuid>,
    places: HashMap<Uuid, usize>,
}

impl Block {
    fn new(dims: usize) -> Self {
        Self {
            dims,
            numbers: Vec::new(),
            ids: Vec::new(),
            places: HashMap::new(),
        }
    }

    /// Reads the current vectors, in parts, so that they are not all in memory a third time.
    fn read(ways: &Ways, ids: &[Uuid]) -> Self {
        let mut block = Self::new(ways.set.dims() as usize);
        block.numbers.reserve_exact(ids.len() * block.dims);
        for part in ids.chunks(500) {
            let found = ways.db.current_vectors(&part.iter().copied().collect());
            for (id, vector) in found.expect("vectors") {
                block.put(id, &vector);
            }
        }
        assert_eq!(block.ids.len(), ids.len());
        block
    }

    fn put(&mut self, id: Uuid, vector: &[f32]) {
        match self.places.get(&id) {
            Some(place) => {
                self.numbers[place * self.dims..][..self.dims].copy_from_slice(vector);
            }
            None => {
                self.places.insert(id, self.ids.len());
                self.ids.push(id);
                self.numbers.extend_from_slice(vector);
            }
        }
    }

    fn remove(&mut self, id: Uuid) {
        let (place, last) = (self.places.remove(&id).expect("held"), self.ids.len() - 1);
        self.ids.swap_remove(place);
        self.numbers
            .copy_within(last * self.dims..(last + 1) * self.dims, place * self.dims);
        self.numbers.truncate(last * self.dims);
        if place < last {
            self.places.insert(self.ids[place], place);
        }
    }

    fn nearest(&self, query: &[f32], k: usize, how: How) -> Vec<(Uuid, f64)> {
        let mut distances = Vec::with_capacity(self.ids.len());
        match how {
            How::Any => scan(&self.numbers, query, &mut distances),
            // SAFETY: asked in `ways_of_block`
            How::Avx2 => unsafe { scan_avx2(&self.numbers, query, &mut distances) },
            How::Threads => {
                let of_part = |part: &[f32]| {
                    let mut distances = Vec::with_capacity(256);
                    // SAFETY: as above
                    unsafe { scan_avx2(part, query, &mut distances) };
                    distances
                };
                let parts = self.numbers.par_chunks(256 * self.dims).map(of_part);
                let parts: Vec<Vec<f32>> = parts.collect();
                parts.iter().for_each(|part| distances.extend(part));
            }
        }
        let mut order: Vec<(f32, u32)> = distances.into_iter().zip(0..).collect();
        let k = k.min(order.len());
        if k < order.len() {
            order.select_nth_unstable_by(k, |a, b| a.0.total_cmp(&b.0));
            order.truncate(k);
        }
        order.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let found = order.into_iter();
        found
            .map(|(distance, place)| (self.ids[place as usize], f64::from(distance)))
            .collect()
    }
}

fn ways_of_block() -> Vec<(&'static str, How)> {
    assert!(std::arch::is_x86_feature_detected!("avx2"));
    vec![
        ("block", How::Any),
        ("block avx2", How::Avx2),
        ("block avx2 threads", How::Threads),
    ]
}

/// Every current vector with one byte for each number, to find candidates.
struct Short {
    dims: usize,
    numbers: Vec<i8>,
    /// What one step of a number means, and the squared length, for each vector
    scales: Vec<(f32, f32)>,
    ids: Vec<Uuid>,
}

#[inline(always)]
fn product(a: &[i8], b: &[i8]) -> i32 {
    let parts = a.iter().zip(b);
    parts
        .map(|(a, b)| i32::from(i16::from(*a) * i16::from(*b)))
        .sum()
}

#[target_feature(enable = "avx2")]
fn products_avx2(block: &[i8], query: &[i8], out: &mut Vec<i32>) {
    out.extend(
        block
            .chunks_exact(query.len())
            .map(|vector| product(vector, query)),
    );
}

impl Short {
    fn shorten(vector: &[f32], out: &mut Vec<i8>) -> (f32, f32) {
        let largest = vector
            .iter()
            .fold(0f32, |largest, part| largest.max(part.abs()));
        let step = (largest / 127.0).max(f32::MIN_POSITIVE);
        out.extend(vector.iter().map(|part| (part / step).round() as i8));
        (step, vector.iter().map(|part| part * part).sum())
    }

    fn read(ways: &Ways, ids: &[Uuid]) -> Self {
        let dims = ways.set.dims() as usize;
        let mut short = Self {
            dims,
            numbers: Vec::with_capacity(ids.len() * dims),
            scales: Vec::new(),
            ids: Vec::new(),
        };
        for part in ids.chunks(500) {
            let found = ways.db.current_vectors(&part.iter().copied().collect());
            for (id, vector) in found.expect("vectors") {
                short
                    .scales
                    .push(Self::shorten(&vector, &mut short.numbers));
                short.ids.push(id);
            }
        }
        short
    }

    fn nearest(&self, query: &[f32], k: usize, threads: bool) -> Vec<Uuid> {
        let mut numbers = Vec::new();
        let (step, length) = Self::shorten(query, &mut numbers);
        let mut products = Vec::with_capacity(self.ids.len());
        assert!(std::arch::is_x86_feature_detected!("avx2"));
        if threads {
            let parts = self.numbers.par_chunks(256 * self.dims).map(|part| {
                let mut products = Vec::with_capacity(256);
                // SAFETY: asked above
                unsafe { products_avx2(part, &numbers, &mut products) };
                products
            });
            let parts: Vec<Vec<i32>> = parts.collect();
            parts.iter().for_each(|part| products.extend(part));
        } else {
            // SAFETY: asked above
            unsafe { products_avx2(&self.numbers, &numbers, &mut products) };
        }
        let distances = products.into_iter().zip(&self.scales);
        let distances = distances.map(|(product, (own_step, own_length))| {
            length + own_length - 2.0 * step * own_step * product as f32
        });
        let mut order: Vec<(f32, u32)> = distances.zip(0..).collect();
        if k < order.len() {
            order.select_nth_unstable_by(k, |a, b| a.0.total_cmp(&b.0));
            order.truncate(k);
        }
        order
            .iter()
            .map(|(_, place)| self.ids[*place as usize])
            .collect()
    }
}

// ---- the index in memory ----

#[target_feature(enable = "avx2")]
fn squared_distance_avx2(a: &[f32], b: &[f32]) -> f32 {
    squared_distance(a, b)
}

/// The order of distances.
#[derive(Clone, Copy, PartialEq)]
struct Far(f32);
impl Eq for Far {}
impl PartialOrd for Far {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Far {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

/// An HNSW index over the vectors of a block, with the steps of Cozo's `runtime/hnsw.rs`.
struct Links {
    /// `links[level][place]`, from the lowest level on
    links: Vec<Vec<Vec<u32>>>,
    entry: Option<u32>,
    /// Computed distances
    distances: std::cell::Cell<usize>,
    /// The places compared, and those whose links were read on the lowest level
    compared: std::cell::RefCell<Vec<u32>>,
    opened: std::cell::RefCell<Vec<u32>>,
    counting: bool,
}

impl Links {
    /// Those that Cozo has made.
    fn read(ways: &Ways, block: &Block) -> Self {
        let table = ways.set.rel_name.as_ref();
        // For each vector, an item that has it
        let script =
            format!("?[vector_id, node_id] := *{table}_distinct_items{{ vector_id, node_id }}");
        let items = ways.ask(&script, BTreeMap::new());
        let places: HashMap<Uuid, u32> = items
            .iter()
            .map(|row| (to_uuid(&row[0]), block.places[&to_uuid(&row[1])] as u32))
            .collect();
        let script = format!(
            "?[layer, fr_vector_id, to_vector_id] := *{table}_distinct:hnsw_idx{{ layer, fr_vector_id, to_vector_id, ignore_link: false }}, layer < 1"
        );
        let rows = ways.ask(&script, BTreeMap::new());
        let level =
            |row: &Vec<DataValue>| row[0].get_int().expect("a level").unsigned_abs() as usize;
        let top = rows.iter().map(level).max().expect("links");
        let mut links = vec![vec![Vec::new(); block.ids.len()]; top + 1];
        for row in &rows {
            let (from, to) = (places[&to_uuid(&row[1])], places[&to_uuid(&row[2])]);
            if from != to {
                links[level(row)][from as usize].push(to);
            }
        }
        // Cozo starts at the first row of the highest level
        let first = rows
            .iter()
            .filter(|row| level(row) == top)
            .min()
            .expect("a first");
        Self {
            links,
            entry: Some(places[&to_uuid(&first[1])]),
            distances: Default::default(),
            compared: Default::default(),
            opened: Default::default(),
            counting: false,
        }
    }

    fn distance(&self, block: &Block, a: &[f32], place: u32) -> Far {
        self.distances.set(self.distances.get() + 1);
        let vector = &block.numbers[place as usize * block.dims..][..block.dims];
        // SAFETY: asked in `ways_of_block`
        Far(unsafe { squared_distance_avx2(a, vector) })
    }

    fn search_level(
        &self,
        block: &Block,
        query: &[f32],
        ef: usize,
        level: usize,
        found: &mut BinaryHeap<(Far, u32)>,
        seen: &mut Vec<bool>,
    ) {
        seen.clear();
        seen.resize(block.ids.len(), false);
        found
            .iter()
            .for_each(|(_, place)| seen[*place as usize] = true);
        let mut todo: BinaryHeap<_> = found.iter().map(|near| Reverse(*near)).collect();
        while let Some(Reverse((distance, place))) = todo.pop() {
            if distance > found.peek().expect("one").0 {
                break;
            }
            if self.counting && level == 0 {
                self.opened.borrow_mut().push(place);
            }
            for next in &self.links[level][place as usize] {
                if std::mem::replace(&mut seen[*next as usize], true) {
                    continue;
                }
                if self.counting {
                    self.compared.borrow_mut().push(*next);
                }
                let distance = self.distance(block, query, *next);
                if found.len() < ef || distance < found.peek().expect("one").0 {
                    todo.push(Reverse((distance, *next)));
                    found.push((distance, *next));
                    if found.len() > ef {
                        found.pop();
                    }
                }
            }
        }
    }

    fn nearest(&self, block: &Block, query: &[f32], k: usize, ef: usize) -> Vec<(Uuid, f64)> {
        let entry = self.entry.expect("an entry");
        let mut found = BinaryHeap::from([(self.distance(block, query, entry), entry)]);
        let mut seen = Vec::new();
        for level in (1..self.links.len()).rev() {
            self.search_level(block, query, 1, level, &mut found, &mut seen);
        }
        self.search_level(block, query, ef, 0, &mut found, &mut seen);
        let found = found.into_sorted_vec().into_iter().take(k);
        found
            .map(|(distance, place)| (block.ids[place as usize], f64::from(distance.0)))
            .collect()
    }

    /// Each candidate, from the nearest on, unless it is nearer to one that was chosen.
    fn choose(&self, block: &Block, near: Vec<(Far, u32)>, most: usize) -> Vec<u32> {
        let mut chosen: Vec<u32> = Vec::new();
        for (distance, place) in near {
            if chosen.len() == most {
                break;
            }
            let vector = &block.numbers[place as usize * block.dims..][..block.dims];
            if chosen
                .iter()
                .all(|other| self.distance(block, vector, *other) >= distance)
            {
                chosen.push(place);
            }
        }
        chosen
    }

    fn make(block: &Block, m: usize, ef: usize) -> Self {
        let all = block.ids.len();
        let mut made = Self {
            links: vec![vec![Vec::new(); all]],
            entry: None,
            distances: Default::default(),
            compared: Default::default(),
            opened: Default::default(),
            counting: false,
        };
        let mut random = Random(3);
        for place in 0..all as u32 {
            made.add(block, place, m, ef, &mut random);
        }
        made
    }

    fn add(&mut self, block: &Block, place: u32, m: usize, ef: usize, random: &mut Random) {
        let level = (-random.unit().max(1e-300).ln() / (m as f64).ln()) as usize;
        let query = &block.numbers[place as usize * block.dims..][..block.dims];
        let top = self.links.len() - 1;
        let mut seen = Vec::new();
        if let Some(entry) = self.entry {
            let mut found = BinaryHeap::from([(self.distance(block, query, entry), entry)]);
            for above in (level + 1..=top).rev() {
                self.search_level(block, query, 1, above, &mut found, &mut seen);
            }
            for at in (0..=level.min(top)).rev() {
                self.search_level(block, query, ef, at, &mut found, &mut seen);
                let most = if at == 0 { 2 * m } else { m };
                let chosen = self.choose(block, found.clone().into_sorted_vec(), most);
                for other in &chosen {
                    self.links[at][*other as usize].push(place);
                    if self.links[at][*other as usize].len() > most {
                        let links = std::mem::take(&mut self.links[at][*other as usize]);
                        self.links[at][*other as usize] =
                            self.nearest_of(block, *other, links, most);
                    }
                }
                self.links[at][place as usize] = chosen;
            }
        }
        if level > top || self.entry.is_none() {
            self.links
                .resize(level.max(top) + 1, vec![Vec::new(); block.ids.len()]);
            self.entry = Some(place);
        }
    }

    /// Which of these links a vector keeps.
    fn nearest_of(&self, block: &Block, of: u32, links: Vec<u32>, most: usize) -> Vec<u32> {
        let vector = &block.numbers[of as usize * block.dims..][..block.dims];
        let links = links.into_iter();
        let mut near: Vec<_> = links
            .map(|to| (self.distance(block, vector, to), to))
            .collect();
        near.sort();
        self.choose(block, near, most)
    }
}

// ---- the ways in Cozo ----

fn uuid_value(id: Uuid) -> DataValue {
    DataValue::Uuid(UuidWrapper(id))
}

fn to_uuid(value: &DataValue) -> Uuid {
    match value {
        DataValue::Uuid(UuidWrapper(id)) => *id,
        other => panic!("not an ID: {other:?}"),
    }
}

fn list_value(vector: &[f32]) -> DataValue {
    let parts = vector.iter().map(|part| DataValue::from(f64::from(*part)));
    DataValue::List(parts.collect())
}

struct Ways {
    db: Database,
    set: EmbeddingSet,
    /// Vectors in the index for each one that an item has, for `kept`. The app would have to count them.
    points: std::cell::Cell<f64>,
    /// Vectors in the index that no item has, for `split`
    gone: std::cell::Cell<usize>,
}

impl Ways {
    fn new(db: Database, dims: usize) -> Self {
        let set = EmbeddingSet::new(
            EmbeddingProviderSlug::new_from_str("test"),
            EmbeddingModelId::new_from_str("made up"),
            EmbeddingShape::new_dims_default(dims as u32),
        );
        db.put_embedding_set(&set).expect("the set");
        db.set_active_set(set.clone()).expect("active");
        HnswExt::ensure_embedding_relation(&db, &set).expect("a table");
        let points = 1.0.into();
        Self {
            db,
            set,
            points,
            gone: Default::default(),
        }
    }

    fn run(&self, script: &str, params: BTreeMap<String, DataValue>) -> Vec<Vec<DataValue>> {
        let rows = self
            .db
            .run_script(script, params, ScriptMutability::Mutable);
        rows.unwrap_or_else(|error| panic!("{error:?}\n{script}"))
            .rows
    }

    fn ask(&self, script: &str, params: BTreeMap<String, DataValue>) -> Vec<Vec<DataValue>> {
        let rows = self
            .db
            .run_script(script, params, ScriptMutability::Immutable);
        rows.unwrap_or_else(|error| panic!("{error:?}\n{script}"))
            .rows
    }

    fn set_id(&self) -> DataValue {
        DataValue::from(self.set.hash_id().into_inner() as i64)
    }

    /// As the app writes them. If there is an index, it follows.
    fn write(&self, vectors: &[(Uuid, &[f32])]) {
        let wide = |vector: &[f32]| vector.iter().map(|part| f64::from(*part)).collect();
        let vectors = vectors.iter().map(|(id, vector)| (*id, wide(vector)));
        EmbeddingExt::update_embeddings_batch(&self.db, vectors.collect(), &self.set)
            .expect("written");
    }

    /// The same without the last step of the app, so that the old vector stays in the index.
    fn write_kept(&self, id: Uuid, vector: &[f32]) {
        let table = self.set.rel_name.as_ref();
        let script = format!(
            "{{ ?[node_id, embedding_set_id, vector, at] <- [[$node, $set_id, $vector, 'ASSERT']]
                :put {table} {{ node_id, embedding_set_id, vector, at }} }}
             {{ ?[vector_id, node_id] := *{table}_distinct_places{{ node_id, vector_id }}, node_id = $node
                :rm {table}_distinct_items {{ vector_id, node_id }} }}
             {{ ?[node_id, vector_id] <- [[$node, $new]] :put {table}_distinct_places {{ node_id => vector_id }} }}
             {{ ?[node_id, vector_id] <- [[$node, $new]] :put {table}_distinct_items {{ vector_id, node_id }} }}
             {{ ?[vector_id, vector] <- [[$new, $vector]] :put {table}_distinct {{ vector_id => vector }} }}"
        );
        let bytes: Vec<u8> = vector.iter().flat_map(|part| part.to_le_bytes()).collect();
        let new = Uuid::new_v5(&Uuid::NAMESPACE_OID, &bytes);
        let params = [
            ("node", uuid_value(id)),
            ("new", uuid_value(new)),
            ("set_id", self.set_id()),
            ("vector", list_value(vector)),
        ];
        self.run(&script, params.map(|(n, v)| (n.to_string(), v)).into());
    }

    /// Deletes an item: its embedding, and its places in the index. Its vector leaves the index unless `kept`.
    fn delete(&self, id: Uuid, kept: bool) {
        let table = self.set.rel_name.as_ref();
        let last = if kept {
            String::new()
        } else {
            format!(
                "{{ ?[vector_id] := *_old{{ vector_id }} :rm {table}_distinct {{ vector_id }} }}"
            )
        };
        let script = format!(
            "{{ ?[vector_id, node_id] := *{table}_distinct_places{{ node_id, vector_id }}, node_id = $node }} as _old
             {{ ?[node_id, embedding_set_id, vector, at] := node_id = $node,
                    *{table}{{ node_id, embedding_set_id, vector @ 'NOW' }}, at = 'RETRACT'
                :put {table} {{ node_id, embedding_set_id, vector, at }} }}
             {{ ?[vector_id, node_id] := *_old{{ vector_id, node_id }} :rm {table}_distinct_items {{ vector_id, node_id }} }}
             {{ ?[node_id] := *_old{{ node_id }} :rm {table}_distinct_places {{ node_id }} }}
             {last}"
        );
        self.run(&script, [("node".to_string(), uuid_value(id))].into());
    }

    /// What the app does if a text in a file changes: all items of the file lose their embeddings, and get them again.
    fn edit_file(&self, items: &[Uuid], changed: &[f32], kept: bool) {
        let vectors = self
            .db
            .current_vectors(&items.iter().copied().collect())
            .expect("vectors");
        items.iter().for_each(|id| self.delete(*id, kept));
        let vector = |id: &Uuid| {
            if *id == items[0] {
                changed
            } else {
                vectors[id].as_slice()
            }
        };
        if kept {
            items.iter().for_each(|id| self.write_kept(*id, vector(id)));
        } else {
            let all: Vec<_> = items.iter().map(|id| (*id, vector(id))).collect();
            self.write(&all);
        }
    }

    fn near(rows: Vec<Vec<DataValue>>) -> Vec<(Uuid, f64)> {
        let of_row = |row: &Vec<DataValue>| (to_uuid(&row[0]), row[1].get_float().unwrap());
        rows.iter().map(of_row).collect()
    }

    /// `nearest_items` of `vector_index.rs`, word for word. Also gives the milliseconds that are spent in Rust.
    fn exact(&self, query: &[f32], k: usize) -> (Vec<(Uuid, f64)>, f64) {
        let script = format!(
            "?[node_id, distance] := query = vec($query),
            *{}{{ node_id, vector, embedding_set_id: $set_id @ 'NOW' }},
            distance = l2_dist(vector, query)",
            self.set.rel_name
        );
        let rows = self.ask(&script, self.params(query));
        let start = Instant::now();
        let mut items = Self::near(rows);
        items.retain(|(_, distance)| *distance <= 100.0);
        let mut distances: Vec<f64> = items.iter().map(|(_, distance)| *distance).collect();
        distances.sort_by(f64::total_cmp);
        distances.dedup();
        distances.truncate(k);
        let farthest = distances.last().copied();
        items.retain(|(_, distance)| farthest.is_some_and(|farthest| *distance <= farthest));
        (items, start.elapsed().as_secs_f64() * 1e3)
    }

    fn params(&self, query: &[f32]) -> BTreeMap<String, DataValue> {
        [
            ("query".to_string(), list_value(query)),
            ("set_id".to_string(), self.set_id()),
        ]
        .into()
    }

    /// The rule of the app before `e32f16877`.
    fn index(&self, query: &[f32], k: usize, ef: usize) -> Vec<(Uuid, f64)> {
        self.ask_index(
            query,
            k,
            ef,
            "node_id, vector, embedding_set_id: set_id",
            "set_id = $set_id",
        )
    }

    /// The same rule, but the table of embeddings is read by its key alone, and the vector and the set are compared then.
    fn index_by_key(&self, query: &[f32], k: usize, ef: usize) -> Vec<(Uuid, f64)> {
        self.ask_index(
            query,
            k,
            ef,
            "node_id, vector: now, embedding_set_id: set_now",
            "now == vector, set_now == $set_id",
        )
    }

    fn ask_index(
        &self,
        query: &[f32],
        k: usize,
        ef: usize,
        columns: &str,
        checks: &str,
    ) -> Vec<(Uuid, f64)> {
        let table = self.set.rel_name.as_ref();
        let script = format!(
            "?[node_id, distance] := query = vec($query),
                ~{table}_distinct:hnsw_idx{{ vector_id, vector |
                    query: query, k: {k}, ef: {ef}, radius: 100.0, bind_distance: distance }},
                *{table}_distinct_items{{ vector_id, node_id }},
                *{table}{{ {columns} @ 'NOW' }},
                {checks}"
        );
        Self::near(self.ask(&script, self.params(query)))
    }

    /// Asks for as many more as there are old vectors, and for twice as many again while too few of the hits belong to an item.
    /// Also gives how many it asked for in the end.
    fn kept(&self, query: &[f32], k: usize) -> (Vec<(Uuid, f64)>, usize) {
        let table = self.set.rel_name.as_ref();
        let mut asked = (k as f64 * self.points.get()).ceil() as usize;
        loop {
            let script = format!(
                "points[count(vector_id)] := points_of[vector_id]
                 points_of[vector_id] := near[vector_id, _]
                 near[vector_id, distance] := query = vec($query), $set_id == $set_id,
                    ~{table}_distinct:hnsw_idx{{ vector_id, vector |
                        query: query, k: {asked}, ef: {asked}, radius: 100.0, bind_distance: distance }}
                 ?[node_id, distance, all] := near[vector_id, distance], points[all],
                    *{table}_distinct_items{{ vector_id, node_id }}"
            );
            let rows = self.ask(&script, self.params(query));
            let points = rows.first().map_or(0, |row| row[2].get_int().unwrap());
            let mut near = Self::near(rows);
            // With fewer points than asked for, there are no more to be reached
            if near.len() >= k || (points as usize) < asked && points > 0 {
                near.sort_by(|a, b| a.1.total_cmp(&b.1));
                near.truncate(k);
                return (near, asked);
            }
            asked *= 2;
        }
    }

    /// The first `items` of the block, in batches as in the app.
    fn write_all(&self, block: &Block, items: usize) {
        for part in block.ids[..items].chunks(32) {
            let vector = |id: &Uuid| &block.numbers[block.places[id] * block.dims..][..block.dims];
            self.write(&part.iter().map(|id| (*id, vector(id))).collect::<Vec<_>>());
        }
    }

    /// The tables of `split`: `points` has the index and does not change after it is made, `recent` has the vectors that
    /// are not in it.
    fn create_split(&self, m: usize, ef: usize) {
        let dims = self.set.dims();
        for script in [
            format!(":create points {{ vector_id: Uuid => vector: <F32; {dims}> }}"),
            format!(":create recent {{ node_id: Uuid => vector: <F32; {dims}> }}"),
            ":create items { vector_id: Uuid, node_id: Uuid }".to_string(),
            ":create places { node_id: Uuid => vector_id: Uuid }".to_string(),
            format!(
                "::hnsw create points:near {{ fields: [vector], dim: {dims}, dtype: F32, m: {m}, ef_construction: {ef}, distance: L2 }}"
            ),
        ] {
            self.run(&script, BTreeMap::new());
        }
    }

    /// Puts the current vectors of these items in the index. Their own IDs name the vectors, since these all differ.
    fn fill_split(&self, items: &[Uuid]) {
        let table = self.set.rel_name.as_ref();
        let script = format!(
            "{{ ids[vector_id] <- $ids
                ?[vector_id, vector] := ids[vector_id], *{table}{{ node_id: vector_id, vector @ 'NOW' }}
                :put points {{ vector_id => vector }} }}
             {{ ?[node_id, vector_id] := ids[node_id], vector_id = node_id
                ids[node_id] <- $ids
                :put items {{ vector_id, node_id }} }}
             {{ ?[node_id, vector_id] := ids[node_id], vector_id = node_id
                ids[node_id] <- $ids
                :put places {{ node_id => vector_id }} }}"
        );
        let ids = items
            .iter()
            .map(|id| DataValue::List(vec![uuid_value(*id)]));
        self.run(
            &script,
            [("ids".to_string(), DataValue::List(ids.collect()))].into(),
        );
    }

    /// The item is found by the small table from now on. The index stays as it is.
    fn write_split(&self, id: Uuid, vector: &[f32]) {
        let table = self.set.rel_name.as_ref();
        let script = format!(
            "{{ ?[node_id, embedding_set_id, vector, at] <- [[$node, $set_id, $vector, 'ASSERT']]
                :put {table} {{ node_id, embedding_set_id, vector, at }} }}
             {{ ?[vector_id, node_id] := *places{{ node_id, vector_id }}, node_id = $node :rm items {{ vector_id, node_id }} }}
             {{ ?[node_id] <- [[$node]] :rm places {{ node_id }} }}
             {{ ?[node_id, vector] <- [[$node, $vector]] :put recent {{ node_id => vector }} }}"
        );
        let params = [
            ("node", uuid_value(id)),
            ("set_id", self.set_id()),
            ("vector", list_value(vector)),
        ];
        self.run(&script, params.map(|(n, v)| (n.to_string(), v)).into());
    }

    fn delete_split(&self, id: Uuid) {
        let script = "{ ?[vector_id, node_id] := *places{ node_id, vector_id }, node_id = $node :rm items { vector_id, node_id } }
             { ?[node_id] <- [[$node]] :rm places { node_id } }
             { ?[node_id] <- [[$node]] :rm recent { node_id } }";
        self.run(script, [("node".to_string(), uuid_value(id))].into());
    }

    /// How many vectors of the index no item has now, and how many are in the small table. The search needs the first.
    fn count_split(&self) -> (usize, usize) {
        let count = |table: &str, key: &str| {
            let rows = self.ask(
                &format!("?[count({key})] := *{table}{{ {key} }}"),
                BTreeMap::new(),
            );
            rows[0][0].get_int().expect("a count") as usize
        };
        let points = count("points", "vector_id");
        let gone = points - count("places", "node_id");
        self.points
            .set(points as f64 / (points - gone).max(1) as f64);
        self.gone.set(gone);
        (gone, count("recent", "node_id"))
    }

    fn recent(&self, query: &[f32]) -> Vec<(Uuid, f64)> {
        let script = "?[node_id, distance] := query = vec($query), $set_id == $set_id,
            *recent{ node_id, vector }, distance = l2_dist(vector, query)";
        Self::near(self.ask(script, self.params(query)))
    }

    /// `all_gone`: asks at once for as many more as there are vectors without an item. Otherwise for as many more as
    /// there are on average, and again for twice as many while too few hits belong to an item.
    fn split(
        &self,
        query: &[f32],
        k: usize,
        ef: usize,
        all_gone: bool,
    ) -> (Vec<(Uuid, f64)>, usize) {
        let mut asked = if all_gone {
            k + self.gone.get()
        } else {
            (k as f64 * self.points.get()).ceil() as usize
        };
        let mut near = self.recent(query);
        loop {
            let script = format!(
                "points[count(vector_id)] := points_of[vector_id]
                 points_of[vector_id] := near[vector_id, _]
                 near[vector_id, distance] := query = vec($query), $set_id == $set_id,
                    ~points:near{{ vector_id, vector | query: query, k: {asked}, ef: {}, bind_distance: distance }}
                 ?[node_id, distance, all] := near[vector_id, distance], points[all], *items{{ vector_id, node_id }}",
                asked.max(ef)
            );
            let rows = self.ask(&script, self.params(query));
            let points = rows.first().map_or(0, |row| row[2].get_int().unwrap()) as usize;
            // With fewer than asked for, there are no more to be reached
            if rows.len() >= k || points > 0 && points < asked || asked >= k + self.gone.get() {
                near.extend(Self::near(rows));
                near.sort_by(|a, b| a.1.total_cmp(&b.1));
                near.truncate(k);
                return (near, asked);
            }
            // So many are always enough
            asked = (2 * asked).min(k + self.gone.get());
        }
    }

    /// The nearest of these items by their full vectors.
    fn compare_again(&self, query: &[f32], candidates: &[Uuid], k: usize) -> Vec<(Uuid, f64)> {
        let script = format!(
            "ids[node_id] <- $ids
             ?[node_id, distance] := query = vec($query), $set_id == $set_id, ids[node_id],
                *{}{{ node_id, vector @ 'NOW' }}, distance = l2_dist(vector, query)",
            self.set.rel_name
        );
        let ids = candidates
            .iter()
            .map(|id| DataValue::List(vec![uuid_value(*id)]));
        let mut params = self.params(query);
        params.insert("ids".to_string(), DataValue::List(ids.collect()));
        let mut near = Self::near(self.ask(&script, params));
        near.sort_by(|a, b| a.1.total_cmp(&b.1));
        near.truncate(k);
        near
    }

    /// The second half of `search_similar_kinds`: the kinds and files of these items.
    fn with_files(&self, near: Vec<(Uuid, f64)>) -> usize {
        let kinds = NodeType::primary_and_assoc_nodes();
        let hits = kinds.map(|kind| {
            let rel = kind.relation_str();
            format!("hit[id, distance, kind] := near[id, distance], *{rel}{{ id @ 'NOW' }}, kind = '{rel}'\n")
        });
        let script = format!(
            "near[id, distance] <- $near
{}
wanted[id] := hit[id, distance, kind]
{ABOVE_WANTED_RULES}
?[id, namespace, distance, kind] :=
    hit[id, distance, kind],
    above[id, mod_id],
    *file_mod {{ owner_id: mod_id, namespace @ 'NOW'}}
:order distance
{COMPUTE_ONCE}",
            hits.concat()
        );
        let near = near
            .into_iter()
            .map(|(id, distance)| DataValue::List(vec![uuid_value(id), DataValue::from(distance)]));
        let params = [("near".to_string(), DataValue::List(near.collect()))];
        self.ask(&script, params.into()).len()
    }

    /// The whole search of the app as it is now.
    fn app_search(&self, query: &[f32]) -> usize {
        let kinds = NodeType::primary_and_assoc_nodes().map(|ty| KindSearch {
            ty,
            ef: 10,
            max_hits: 160,
        });
        let scope = RetrievalScope::LoadedWorkspace;
        let found = self.db.search_similar_kinds(
            &self.set,
            &kinds,
            scope,
            query.to_vec(),
            160,
            Some(100.0),
        );
        found.expect("a search").iter().map(Vec::len).sum()
    }

    fn create_index(&self) {
        self.db.create_embedding_index(&self.set).expect("an index");
    }
}

// ---- measuring ----

fn middle(times: &mut [f64]) -> f64 {
    times.sort_by(f64::total_cmp);
    times[times.len() / 2]
}

/// The first question, and the middle and the worst of the others, in milliseconds.
fn time(questions: &[Vec<f32>], mut search: impl FnMut(&[f32])) -> Value {
    COUNT.store(false, Ordering::Relaxed);
    let mut times: Vec<f64> = Vec::new();
    for question in questions {
        let start = Instant::now();
        search(question);
        times.push(start.elapsed().as_secs_f64() * 1e3);
    }
    COUNT.store(true, Ordering::Relaxed);
    let first = times.remove(0);
    let middle = middle(&mut times);
    json!({"first": round(first), "middle": round(middle), "worst": round(times[times.len() - 1])})
}

fn round(number: f64) -> f64 {
    (number * 1000.0).round() / 1000.0
}

fn ids(found: &[(Uuid, f64)]) -> BTreeSet<Uuid> {
    found.iter().map(|(id, _)| *id).collect()
}

/// The mean and the worst share of the true nearest that a search finds.
fn recall(
    truth: &[BTreeSet<Uuid>],
    questions: &[Vec<f32>],
    mut search: impl FnMut(&[f32]) -> Vec<(Uuid, f64)>,
) -> Value {
    let share = |(question, truth): (&Vec<f32>, &BTreeSet<Uuid>)| {
        let found = ids(&search(question));
        found.intersection(truth).count() as f64 / truth.len() as f64
    };
    let shares: Vec<f64> = questions.iter().zip(truth).map(share).collect();
    let mean = shares.iter().sum::<f64>() / shares.len() as f64;
    let worst = shares.iter().copied().fold(1.0, f64::min);
    json!({"mean": round(mean), "worst": round(worst)})
}

/// Local dimension (Levina and Bickel, 20 neighbors) and the nearest distance over the mean one, as in `vector_lab`.
fn shape(vectors: &[Vec<f32>]) -> Value {
    let (mut dimension, mut ratio) = (0.0, 0.0);
    let some: Vec<&Vec<f32>> = vectors.iter().take(1000).collect();
    let near = 20.min(some.len() - 2);
    for vector in &some {
        let apart = |other: &&Vec<f32>| f64::from(squared_distance(vector, other)).sqrt();
        let mut distances: Vec<f64> = some.iter().map(apart).collect();
        distances.sort_by(f64::total_cmp);
        let far = distances[near];
        let logs = distances[1..near]
            .iter()
            .map(|distance| (far / distance).ln());
        dimension += logs.sum::<f64>() / (near as f64 - 1.0);
        ratio += distances[1] / (distances.iter().sum::<f64>() / distances.len() as f64);
    }
    let all = some.len() as f64;
    json!({"local dimension": round(all / dimension), "nearest/mean": round(ratio / all), "of": some.len()})
}

fn report(line: Value) {
    println!("{line}");
}

fn graph(folders: &[String]) -> Database {
    let db = Database::init_with_schema().expect("a database");
    db.setup_multi_embedding().expect("tables");
    let start = Instant::now();
    for folder in folders {
        let parsed = syn_parser::try_run_phases_and_merge(&PathBuf::from(folder));
        let mut parsed = parsed.unwrap_or_else(|error| panic!("{folder}: {error}"));
        let trees = parsed.extract_module_trees();
        let graph = parsed.extract_merged_graph().expect("a graph");
        db.store_crate(graph, &trees).expect("stored");
    }
    report(json!({"graph s": round(start.elapsed().as_secs_f64()), "MB": round(megabytes())}));
    db
}

/// Where the time of the exact search in Cozo goes: each query does a little more than the one before.
fn parts_of_exact(ways: &Ways, questions: &[Vec<f32>]) {
    let table = ways.set.rel_name.as_ref();
    // The same rows without vectors
    ways.run(
        ":create plain_rows { node_id: Uuid, at: Validity => embedding_set_id: Int }",
        BTreeMap::new(),
    );
    ways.run(
        &format!(
            "?[node_id, embedding_set_id, at] := *{table}{{ node_id, embedding_set_id @ 'NOW' }}, at = 'ASSERT'
             :put plain_rows {{ node_id, at => embedding_set_id }}"
        ),
        BTreeMap::new(),
    );
    let given = "query = vec($query), $set_id == $set_id";
    let steps = [
        (
            "the question alone",
            format!("?[d] := {given}, d = l2_dist(query, query)"),
        ),
        (
            "rows without vectors",
            format!(
                "?[count(node_id)] := {given}, l2_dist(query, query) == 0.0, *plain_rows{{ node_id, embedding_set_id: $set_id @ 'NOW' }}"
            ),
        ),
        (
            "rows with vectors",
            format!(
                "?[count(node_id)] := {given}, l2_dist(query, query) == 0.0, *{table}{{ node_id, embedding_set_id: $set_id @ 'NOW' }}"
            ),
        ),
        (
            "and distances",
            format!(
                "?[count(d)] := {given}, *{table}{{ node_id, vector, embedding_set_id: $set_id @ 'NOW' }}, d = l2_dist(vector, query)"
            ),
        ),
        (
            "and a list of all",
            format!(
                "?[node_id, d] := {given}, *{table}{{ node_id, vector, embedding_set_id: $set_id @ 'NOW' }}, d = l2_dist(vector, query)"
            ),
        ),
    ];
    for (step, script) in steps {
        let times = time(questions, |question| {
            ways.ask(&script, ways.params(question));
        });
        report(json!({"part of exact": step, "ms": times}));
    }
    let mut in_rust: Vec<f64> = questions.iter().map(|q| ways.exact(q, 160).1).collect();
    report(json!({"part of exact": "picking in Rust", "ms": round(middle(&mut in_rust))}));
    ways.run("::remove plain_rows", BTreeMap::new());
}

fn size(kind: &str, dims: usize, items: usize, minutes: f64, folders: &[String]) {
    let db = graph(folders);
    let pending = db.list_pending().expect("items");
    report(json!({"items of the graph": pending.len()}));
    assert!(pending.len() >= items, "too few items");
    let mut all: Vec<Uuid> = pending.iter().map(|item| item.id).collect();
    let mut random = Random(5);
    for end in (1..all.len()).rev() {
        all.swap(end, random.below(end + 1));
    }
    all.truncate(items);

    let mut source = Source::new(kind, dims, items, 7);
    let mut block = Block::new(dims);
    block.numbers.reserve_exact(items * dims);
    for id in &all {
        block.put(*id, &source.next());
    }
    let questions: Vec<Vec<f32>> = (0..41).map(|_| source.next()).collect();
    let edits: Vec<Vec<f32>> = (0..40).map(|_| source.next()).collect();
    let some: Vec<Vec<f32>> = block
        .numbers
        .chunks(dims)
        .take(1000)
        .map(<[f32]>::to_vec)
        .collect();
    report(json!({"shape": shape(&some)}));
    drop(some);

    let ways = Ways::new(db, dims);
    let write_all = |minutes: f64| {
        let start = Instant::now();
        let mut written = 0;
        for part in all.chunks(32) {
            if start.elapsed().as_secs_f64() > minutes * 60.0 {
                break;
            }
            let vector = |id: &Uuid| &block.numbers[block.places[id] * dims..][..dims];
            let part: Vec<_> = part.iter().map(|id| (*id, vector(id))).collect();
            ways.write(&part);
            written += part.len();
        }
        (written, start.elapsed().as_secs_f64())
    };

    // Without an index
    let before = megabytes();
    let (_, seconds) = write_all(f64::MAX);
    report(
        json!({"embeddings": {"written in s": round(seconds), "MB": round(megabytes() - before)}}),
    );
    for k in [12, 160] {
        let times = time(&questions, |question| {
            ways.exact(question, k);
        });
        report(json!({"way": "exact", "k": k, "ms": times}));
    }
    parts_of_exact(&ways, &questions);
    let hits: usize = questions.iter().map(|q| ways.app_search(q)).sum();
    let times = time(&questions, |question| {
        ways.app_search(question);
    });
    report(json!({"way": "exact", "whole search, ms": times, "hits": hits / questions.len()}));
    // Its second half alone, and what a search by the block would take
    let times = time(&questions, |question| {
        ways.with_files(block.nearest(question, 160, How::Avx2));
    });
    report(json!({"way": "block avx2", "whole search, ms": times}));

    let before = megabytes();
    let start = Instant::now();
    let read = Block::read(&ways, &all);
    report(
        json!({"way": "block", "made in s": round(start.elapsed().as_secs_f64()), "MB": round(megabytes() - before)}),
    );
    drop(read);
    for (name, how) in ways_of_block() {
        for k in [12, 160] {
            let times = time(&questions, |question| {
                std::hint::black_box(block.nearest(question, k, how));
            });
            report(json!({"way": name, "k": k, "ms": times}));
        }
    }
    let truth = |block: &Block, k: usize| -> Vec<BTreeSet<Uuid>> {
        let found = questions
            .iter()
            .map(|q| ids(&block.nearest(q, k, How::Avx2)));
        found.collect()
    };
    let same =
        |way: &dyn Fn(&[f32]) -> Vec<(Uuid, f64)>, k| recall(&truth(&block, k), &questions, way);
    let recalls = [12, 160].map(|k| same(&|q| ways.exact(q, k).0, k));
    report(json!({"way": "exact", "recall": recalls}));
    let edit = |write: &dyn Fn(Uuid, &[f32])| {
        // The first is apart here too
        let mut at = 0;
        time(&edits[..21], |vector| {
            write(all[at * 7], vector);
            at += 1;
        })
    };
    report(
        json!({"way": "exact", "one edit, ms": edit(&|id, vector| ways.write(&[(id, vector)]))}),
    );
    {
        let mut copy = Block::new(dims);
        for id in &all[..200] {
            copy.put(*id, &edits[0]);
        }
        let copy = std::cell::RefCell::new(copy);
        let times = edit(&|id, vector| copy.borrow_mut().put(id, vector));
        report(json!({"way": "block", "one edit, beside the one of exact, ms": times}));
    }
    if minutes == 0.0 {
        return report(json!({"most memory, MB": most_memory()}));
    }

    // With an index, from the start
    let table = ways.set.rel_name.as_ref();
    ways.run(
        &format!("?[node_id, at] := *{table}{{ node_id, at }} :rm {table} {{ node_id, at }}"),
        BTreeMap::new(),
    );
    let before = megabytes();
    ways.create_index();
    let (written, seconds) = write_all(minutes);
    let both = megabytes() - before;
    report(
        json!({"index": {"items": written, "of": items, "written with the embeddings in s": round(seconds), "MB with the embeddings": round(both)}}),
    );
    // Links alone, and the second copy of the vectors
    let mut held = Block::new(dims);
    for id in &all[..written] {
        held.put(*id, &block.numbers[block.places[id] * dims..][..dims]);
    }
    drop(block);
    let truths = [12, 160].map(|k| truth(&held, k));
    // What the search in the index does, counted
    let links = Links::read(&ways, &held);
    for (k, ef) in [(12, 12), (12, 160), (160, 160), (24, 24), (320, 320)] {
        let times = time(&questions, |question| {
            std::hint::black_box(links.nearest(&held, question, k, ef));
        });
        links.distances.set(0);
        let found: Vec<_> = questions
            .iter()
            .map(|q| links.nearest(&held, q, k, ef))
            .collect();
        let distances = links.distances.get() / questions.len();
        // It has to find what Cozo finds, or it does not count the same steps
        let same = questions
            .iter()
            .zip(&found)
            .filter(|(q, found)| ids(&ways.index(q, k, ef)) == ids(found));
        report(
            json!({"way": "links in memory", "k": k, "ef": ef, "ms": times, "distances": distances, "of": written, "same hits as Cozo": same.count()}),
        );
    }
    drop(links);
    drop(held);
    for (k, ef) in [(12, 12), (12, 160), (160, 160)] {
        let times = time(&questions, |question| {
            ways.index(question, k, ef);
        });
        let truth = &truths[usize::from(k == 160)];
        let recall = recall(truth, &questions, |q| ways.index(q, k, ef));
        report(json!({"way": "index", "k": k, "ef": ef, "ms": times, "recall": recall}));
        let times = time(&questions, |question| {
            ways.index_by_key(question, k, ef);
        });
        report(json!({"way": "index by key", "k": k, "ef": ef, "ms": times}));
    }
    let times = time(&questions, |question| {
        ways.with_files(ways.index(question, 160, 160));
    });
    report(json!({"way": "index", "whole search, ms": times}));
    for (k, truth) in [12, 160].into_iter().zip(&truths) {
        let times = time(&questions, |question| {
            ways.kept(question, k);
        });
        let recall = recall(truth, &questions, |q| ways.kept(q, k).0);
        report(json!({"way": "kept", "k": k, "ms": times, "recall": recall}));
    }
    let times = time(&questions, |question| {
        ways.with_files(ways.kept(question, 160).0);
    });
    report(json!({"way": "kept", "whole search, ms": times}));
    report(json!({"way": "kept", "one edit, ms": edit(&|id, vector| ways.write_kept(id, vector))}));
    let mut at = 0;
    let times = time(&edits[20..], |vector| {
        ways.write(&[(all[3 + at * 7], vector)]);
        at += 1;
    });
    report(json!({"way": "index", "one edit, ms": times}));
    // A file of 30 items is stored again and embedded again. One of them has a new text. Its first time is apart too.
    for (at, kept) in [false, true].into_iter().enumerate() {
        let mut file = 0;
        let times = time(&edits[at * 11..][..11], |vector| {
            let from = 300 + (at * 11 + file) * 30;
            file += 1;
            if from + 30 <= written {
                ways.edit_file(&all[from..from + 30], vector, kept);
            }
        });
        let way = if kept { "kept" } else { "index" };
        report(json!({"way": way, "a file of 30 items, ms": times}));
    }
    let before = megabytes();
    let start = Instant::now();
    ways.run(
        &format!("::hnsw drop {table}_distinct:hnsw_idx"),
        BTreeMap::new(),
    );
    report(
        json!({"links, MB": round(before - megabytes()), "dropped in s": round(start.elapsed().as_secs_f64())}),
    );
    report(json!({"most memory, MB": most_memory()}));
}

/// The steps of the test `every_item_is_found_after_edits`, for both ways with an index and for the two exact ones.
fn edits(kind: &str, dims: usize, items: usize, searches: usize, seed: u64) {
    for way in ["index", "kept", "split"] {
        let kept = way == "kept";
        let apart = way == "split";
        let (mut source, dims, items, questions) = if kind == "real" {
            let mut vectors = real_vectors();
            report(json!({"shape": shape(&vectors)}));
            let questions = vectors.split_off(vectors.len() - 41);
            // A third of the others is free for edits
            let items = vectors.len() * 2 / 3;
            let dims = vectors[0].len();
            (Source::Real(vectors.into()), dims, items, questions)
        } else {
            let mut source = Source::new(kind, dims, items, seed);
            let questions = (0..41).map(|_| source.next()).collect();
            (source, dims, items, questions)
        };
        let db = Database::init_with_schema().expect("a database");
        db.setup_multi_embedding().expect("tables");
        let ways = Ways::new(db, dims);
        if apart {
            ways.create_split(32, 200);
        } else {
            ways.create_index();
        }
        let ids_of_all: Vec<Uuid> = (1..=items as u128).map(Uuid::from_u128).collect();
        let mut block = Block::new(dims);
        let start = Instant::now();
        for part in ids_of_all.chunks(32) {
            let vectors: Vec<_> = part.iter().map(|id| (*id, source.next())).collect();
            let part: Vec<_> = vectors.iter().map(|(id, v)| (*id, v.as_slice())).collect();
            ways.write(&part);
            if apart {
                ways.fill_split(&part.iter().map(|(id, _)| *id).collect::<Vec<_>>());
            }
            part.iter().for_each(|(id, vector)| block.put(*id, vector));
        }
        report(
            json!({"way": way, "vectors": kind, "length": dims, "items": items, "seed": seed, "made in s": round(start.elapsed().as_secs_f64())}),
        );

        let find = |query: &[f32], k: usize| -> (Vec<(Uuid, f64)>, usize) {
            if kept {
                ways.kept(query, k)
            } else if apart {
                ways.split(query, k, k, false)
            } else {
                (ways.index(query, k, k), k)
            }
        };
        let check = |step: &str, block: &Block, seconds: f64| {
            let points = if apart {
                ways.count_split().0
            } else {
                let count = format!(
                    "?[count(vector_id)] := *{}_distinct{{ vector_id }}",
                    ways.set.rel_name
                );
                let points = ways.ask(&count, BTreeMap::new())[0][0]
                    .get_int()
                    .expect("a count") as usize;
                ways.points.set(points as f64 / block.ids.len() as f64);
                points - block.ids.len()
            };
            let every = block.ids.len().div_ceil(searches);
            let own = |place: usize| &block.numbers[place * dims..][..dims];
            let lost = |search: &dyn Fn(&[f32]) -> Vec<(Uuid, f64)>| {
                let places = (0..block.ids.len()).step_by(every);
                let lost = places.filter(|place| {
                    let found = search(own(*place));
                    !found.iter().any(|(id, _)| *id == block.ids[*place])
                });
                lost.count()
            };
            let of_way = lost(&|query| find(query, 160).0);
            // Slow, and the same by construction
            let exact = if way != "index" || block.ids.len() > 4000 {
                None
            } else {
                Some([
                    lost(&|query| ways.exact(query, 160).0),
                    lost(&|query| block.nearest(query, 160, How::Avx2)),
                ])
            };
            let truth: Vec<_> = questions
                .iter()
                .map(|q| ids(&block.nearest(q, 160, How::Avx2)))
                .collect();
            let recall = recall(&truth, &questions, |q| find(q, 160).0);
            let times = time(&questions, |q| {
                find(q, 160);
            });
            let exact_ms = time(&questions, |q| {
                ways.exact(q, 160);
            });
            let mut asked: Vec<f64> = questions.iter().map(|q| find(q, 160).1 as f64).collect();
            report(json!({
                "way": way, "step": step, "s": round(seconds), "vectors in the index without an item": points, "searched": block.ids.len().div_ceil(every),
                "lost": of_way, "lost by exact and block": exact, "recall@160": recall, "ms": times,
                "exact ms": exact_ms, "asked for": middle(&mut asked),
            }));
        };
        let write = |id: Uuid, vector: &[f32]| {
            if kept {
                ways.write_kept(id, vector);
            } else if apart {
                ways.write_split(id, vector);
            } else {
                ways.write(&[(id, vector)]);
            }
        };
        let mut edit = |ids: &[Uuid], block: &mut Block| {
            let start = Instant::now();
            for id in ids {
                let old = block.numbers[block.places[id] * dims..][..dims].to_vec();
                let vector = source.next();
                write(*id, &vector);
                block.put(*id, &vector);
                source.give_back(old);
            }
            start.elapsed().as_secs_f64()
        };
        let third = |from: usize| -> Vec<Uuid> {
            let ids = ids_of_all.iter().skip(from).step_by(3);
            ids.copied().collect()
        };
        check("as written", &block, 0.0);
        let singles: Vec<Uuid> = ids_of_all
            .iter()
            .step_by(items.div_ceil(20))
            .copied()
            .collect();
        let seconds = edit(&singles, &mut block);
        check("20 items edited", &block, seconds);
        for from in 0..3 {
            let seconds = edit(&third(from), &mut block);
            check("a third edited", &block, seconds);
        }
        let start = Instant::now();
        for id in third(1) {
            if apart {
                ways.delete_split(id);
            } else {
                ways.delete(id, kept);
            }
            block.remove(id);
        }
        check("a third deleted", &block, start.elapsed().as_secs_f64());

        let start = Instant::now();
        let files: Vec<Uuid> = block.ids.clone();
        for file in files.chunks(30).take(20) {
            let vector = source.next();
            if apart {
                // The vectors of the others are written again, and are in the small table then or already
                file[1..].iter().for_each(|id| {
                    ways.write_split(*id, &block.numbers[block.places[id] * dims..][..dims])
                });
                ways.write_split(file[0], &vector);
            } else {
                ways.edit_file(file, &vector, kept);
            }
            block.put(file[0], &vector);
        }
        check("20 files edited", &block, start.elapsed().as_secs_f64());

        // Ten items are edited a hundred times each, and change a little each time
        let mut random = Random(99);
        let hot: Vec<Uuid> = third(0).into_iter().take(10).collect();
        let near =
            |block: &Block, id: &Uuid| block.numbers[block.places[id] * dims..][..dims].to_vec();
        for _ in 0..100 {
            for id in &hot {
                let mut vector = near(&block, id);
                add(
                    &mut vector,
                    0.05 / (dims as f32).sqrt(),
                    &random.vector(dims),
                );
                to_length_one(&mut vector);
                write(*id, &vector);
                block.put(*id, &vector);
            }
        }
        check("10 items edited 100 times", &block, 0.0);
        let near: Vec<Vec<f32>> = hot.iter().map(|id| near(&block, id)).collect();
        let times = time(&near, |q| {
            find(q, 160);
        });
        let truth: Vec<_> = near
            .iter()
            .map(|q| ids(&block.nearest(q, 160, How::Avx2)))
            .collect();
        let recall = recall(&truth, &near, |q| find(q, 160).0);
        let mut asked: Vec<f64> = near.iter().map(|q| find(q, 160).1 as f64).collect();
        report(
            json!({"way": way, "step": "near those 10", "ms": times, "recall@160": recall, "asked for": middle(&mut asked)}),
        );
    }
    report(json!({"most memory, MB": most_memory()}));
}

/// Makes an index over `items` vectors, with other settings than the app if asked.
fn build(kind: &str, dims: usize, items: usize, m: usize, ef: usize, how: &str) {
    let mut source = Source::new(kind, dims, items, 7);
    let mut block = Block::new(dims);
    block.numbers.reserve_exact(items * dims);
    (0..items).for_each(|place| block.put(Uuid::from_u128(place as u128 + 1), &source.next()));
    let questions: Vec<Vec<f32>> = (0..41).map(|_| source.next()).collect();
    let truth: Vec<_> = questions
        .iter()
        .map(|q| ids(&block.nearest(q, 160, How::Avx2)))
        .collect();
    let lost = |search: &dyn Fn(&[f32]) -> Vec<(Uuid, f64)>| {
        let places = (0..items).step_by(items.div_ceil(1000));
        let lost = places.filter(|place| {
            let found = search(&block.numbers[place * dims..][..dims]);
            !found.iter().any(|(id, _)| *id == block.ids[*place])
        });
        lost.count()
    };
    if how == "memory" {
        let start = Instant::now();
        let links = Links::make(&block, m, ef);
        let seconds = start.elapsed().as_secs_f64();
        let distances = links.distances.get() / items;
        let search = |q: &[f32]| links.nearest(&block, q, 160, 160);
        let recall = recall(&truth, &questions, search);
        let times = time(&questions, |q| {
            std::hint::black_box(search(q));
        });
        return report(
            json!({"made in s": round(seconds), "distances for each": distances, "recall@160": recall, "ms": times, "lost of 1000": lost(&search)}),
        );
    }
    let db = Database::init_with_schema().expect("a database");
    db.setup_multi_embedding().expect("tables");
    let ways = Ways::new(db, dims);
    ways.create_index();
    let table = ways.set.rel_name.as_ref();
    ways.run(
        &format!("::hnsw drop {table}_distinct:hnsw_idx"),
        BTreeMap::new(),
    );
    let create = format!(
        "::hnsw create {table}_distinct:hnsw_idx {{ fields: [vector], dim: {dims}, dtype: F32, m: {m}, ef_construction: {ef}, distance: L2 }}"
    );
    let write = || {
        let start = Instant::now();
        for part in block.ids.chunks(32) {
            let vector = |id: &Uuid| &block.numbers[block.places[id] * dims..][..dims];
            let part: Vec<_> = part.iter().map(|id| (*id, vector(id))).collect();
            ways.write(&part);
        }
        start.elapsed().as_secs_f64()
    };
    if how == "batches" {
        ways.run(&create, BTreeMap::new());
        report(json!({"made with the embeddings in s": round(write())}));
    } else {
        report(json!({"embeddings alone in s": round(write())}));
        // `aside`: the index is made in another database, while this one goes on answering
        let other = (how == "aside").then(|| {
            let db = Database::init_with_schema().expect("a database");
            db.setup_multi_embedding().expect("tables");
            let other = Ways::new(db, dims);
            other.create_index();
            other.run(
                &format!("::hnsw drop {table}_distinct:hnsw_idx"),
                BTreeMap::new(),
            );
            other.write_all(&block, items);
            other
        });
        // Another thread reads one row all the while
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let db = &ways.db;
            let done = &done;
            let reader = scope.spawn(move || {
                let mut longest: f64 = 0.0;
                while !done.load(Ordering::Relaxed) {
                    let start = Instant::now();
                    let one = db.run_script(
                        "?[a] <- [[1]]",
                        BTreeMap::new(),
                        ScriptMutability::Immutable,
                    );
                    one.expect("a row");
                    longest = longest.max(start.elapsed().as_secs_f64());
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                longest
            });
            let start = Instant::now();
            other
                .as_ref()
                .unwrap_or(&ways)
                .run(&create, BTreeMap::new());
            let seconds = start.elapsed().as_secs_f64();
            done.store(true, Ordering::Relaxed);
            let longest = reader.join().expect("the reader");
            report(
                json!({"made at once in s": round(seconds), "longest wait of another query, s": round(longest)}),
            );
        });
        if other.is_some() {
            return;
        }
    }
    let search = |q: &[f32]| ways.index(q, 160, 160);
    let times = time(&questions, |q| {
        search(q);
    });
    report(
        json!({"recall@160": recall(&truth, &questions, search), "ms": times, "lost of 1000": lost(&search)}),
    );
}

/// The three queries of the index that the app has had, on the same vectors, and where the time of the best one goes.
fn queries(kind: &str, dims: usize, items: usize) {
    let mut source = Source::new(kind, dims, items, 7);
    let db = Database::init_with_schema().expect("a database");
    db.setup_multi_embedding().expect("tables");
    let ways = Ways::new(db, dims);
    let mut block = Block::new(dims);
    block.numbers.reserve_exact(items * dims);
    (0..items).for_each(|place| block.put(Uuid::from_u128(place as u128 + 1), &source.next()));
    let questions: Vec<Vec<f32>> = (0..41).map(|_| source.next()).collect();
    let truths = [12, 160].map(|k| -> Vec<_> {
        questions
            .iter()
            .map(|q| ids(&block.nearest(q, k, How::Avx2)))
            .collect()
    });
    let table = ways.set.rel_name.as_ref();
    let measure = |name: &str, search: &dyn Fn(&[f32], usize) -> Vec<(Uuid, f64)>| {
        for (k, truth) in [12, 160].into_iter().zip(&truths) {
            let times = time(&questions, |q| {
                search(q, k);
            });
            report(
                json!({"query": name, "k": k, "ms": times, "recall": recall(truth, &questions, |q| search(q, k))}),
            );
        }
    };

    // As it was until `e69c37889`: the index is over the table of embeddings itself
    ways.run(
        &format!("::hnsw create {table}:over {{ fields: [vector], dim: {dims}, dtype: F32, m: 32, ef_construction: 200, distance: L2 }}"),
        BTreeMap::new(),
    );
    let start = Instant::now();
    ways.write_all(&block, items);
    report(json!({"over the embeddings, made in s": round(start.elapsed().as_secs_f64())}));
    measure("over the embeddings", &|q, k| {
        let script = format!(
            "?[node_id, distance] := ~{table}:over{{ node_id, embedding_set_id: set_id |
                query: vec($query), k: {k}, ef: {k}, radius: 100.0, bind_distance: distance }}, set_id = $set_id"
        );
        Ways::near(ways.ask(&script, ways.params(q)))
    });
    ways.run(&format!("::hnsw drop {table}:over"), BTreeMap::new());

    // From `e69c37889` on: over a table with each vector once
    let start = Instant::now();
    ways.create_index();
    report(
        json!({"over each vector once, made at once in s": round(start.elapsed().as_secs_f64())}),
    );
    measure("each vector once, lookup with a known vector", &|q, k| {
        ways.index(q, k, k)
    });
    measure("each vector once, lookup by key", &|q, k| {
        ways.index_by_key(q, k, k)
    });
    measure("each vector once, no lookup", &|q, k| ways.kept(q, k).0);
    for (name, columns, checks) in [
        (
            "lookup with a known vector",
            "node_id, vector, embedding_set_id: set_id",
            "set_id = $set_id",
        ),
        (
            "lookup by key",
            "node_id, vector: now, embedding_set_id: set_now",
            "now == vector, set_now == $set_id",
        ),
    ] {
        let script = format!(
            "::explain {{ ?[node_id, distance] := query = vec($query),
                ~{table}_distinct:hnsw_idx{{ vector_id, vector | query: query, k: 12, ef: 12, bind_distance: distance }},
                *{table}_distinct_items{{ vector_id, node_id }}, *{table}{{ {columns} @ 'NOW' }}, {checks} }}"
        );
        let rows = ways
            .db
            .run_script(
                &script,
                ways.params(&questions[0]),
                ScriptMutability::Immutable,
            )
            .expect("explained");
        let at = |name: &str| {
            rows.headers
                .iter()
                .position(|header| header == name)
                .expect("a column")
        };
        let steps: Vec<_> = rows
            .rows
            .iter()
            .map(|row| {
                format!(
                    "{} {} {}",
                    row[at("op")],
                    row[at("ref")],
                    row[at("joins_on")]
                )
            })
            .collect();
        report(json!({"explained": name, "steps": steps}));
    }

    // What a search for 160 reads, and how long Cozo takes to read just that
    let mut links = Links::read(&ways, &block);
    links.counting = true;
    let id_of = |places: &[u32]| -> DataValue {
        let items = places
            .iter()
            .map(|place| DataValue::List(vec![uuid_value(block.ids[*place as usize])]));
        DataValue::List(items.collect())
    };
    let (mut vectors, mut rows, mut in_cozo) =
        (Vec::new(), Vec::new(), [Vec::new(), Vec::new(), Vec::new()]);
    for q in &questions {
        links.compared.borrow_mut().clear();
        links.opened.borrow_mut().clear();
        links.nearest(&block, q, 160, 160);
        let (compared, opened) = (links.compared.borrow(), links.opened.borrow());
        let of_items = format!(
            "ids[node_id] <- $ids\nof[vector_id] := ids[node_id], *{table}_distinct_places{{ node_id, vector_id }}\n"
        );
        let scripts = [
            (
                &*compared,
                format!("{of_items}?[count(vector_id)] := of[vector_id]"),
            ),
            (
                &*compared,
                format!(
                    "{of_items}?[count(vector)] := of[vector_id], *{table}_distinct{{ vector_id, vector }}"
                ),
            ),
            (
                &*opened,
                format!(
                    "{of_items}?[count(to)] := of[vector_id], layer = 0, *{table}_distinct:hnsw_idx{{ layer, fr_vector_id: vector_id, to_vector_id: to }}"
                ),
            ),
        ];
        for (at, (places, script)) in scripts.iter().enumerate() {
            let params = BTreeMap::from([("ids".to_string(), id_of(places))]);
            let start = Instant::now();
            let found = ways.ask(script, params);
            in_cozo[at].push(start.elapsed().as_secs_f64() * 1e3);
            if at == 2 {
                rows.push(found[0][0].get_int().unwrap() as f64);
            }
        }
        vectors.push(compared.len() as f64);
    }
    let [ids_ms, vectors_ms, links_ms] = &mut in_cozo;
    report(json!({
        "vectors compared": middle(&mut vectors), "link rows read": middle(&mut rows), "ms for the IDs alone": round(middle(ids_ms)),
        "ms for the vectors": round(middle(vectors_ms)), "ms for the link rows": round(middle(links_ms)),
    }));
}

/// The way `split`, by size and by how many items have changed since the index was made. The index is made in batches, and
/// given up after so many minutes.
fn split(kind: &str, dims: usize, items: usize, m: usize, ef: usize, minutes: f64) {
    let mut source = Source::new(kind, dims, items, 7);
    let db = Database::init_with_schema().expect("a database");
    db.setup_multi_embedding().expect("tables");
    let ways = Ways::new(db, dims);
    let mut block = Block::new(dims);
    block.numbers.reserve_exact(items * dims);
    (0..items).for_each(|place| block.put(Uuid::from_u128(place as u128 + 1), &source.next()));
    let questions: Vec<Vec<f32>> = (0..41).map(|_| source.next()).collect();
    let empty = megabytes();
    ways.write_all(&block, items);
    let before = megabytes();
    ways.create_split(m, ef);
    let start = Instant::now();
    let mut held = 0;
    for part in block.ids.chunks(32) {
        if start.elapsed().as_secs_f64() > minutes * 60.0 {
            break;
        }
        ways.fill_split(part);
        held += part.len();
    }
    report(json!({
        "index made in s": round(start.elapsed().as_secs_f64()), "items": held, "of": items,
        "MB": round(megabytes() - before), "embeddings MB": round(before - empty),
    }));
    if held < items {
        return report(json!({"most memory, MB": most_memory()}));
    }

    let mut random = Random(99);
    // A vector at a distance of 0.1 from another: the squared distance is 0.01
    let mut version = |vector: &[f32]| {
        let mut change = random.vector(dims);
        to_length_one(&mut change);
        let mut vector = vector.to_vec();
        add(&mut vector, 0.1, &change);
        to_length_one(&mut vector);
        vector
    };
    let check = |step: &str, block: &Block, questions: &[Vec<f32>], own: bool| {
        let (gone, recent) = ways.count_split();
        let mut lines = Vec::new();
        for (k, ef, all_gone) in [
            (12, 12, false),
            (12, 160, false),
            (160, 160, false),
            (12, 12, true),
            (160, 160, true),
        ] {
            if all_gone && gone == 0 {
                continue;
            }
            let search = |q: &[f32]| ways.split(q, k, ef, all_gone);
            let truth: Vec<_> = questions
                .iter()
                .map(|q| ids(&block.nearest(q, k, How::Avx2)))
                .collect();
            let mut asked: Vec<f64> = questions.iter().map(|q| search(q).1 as f64).collect();
            lines.push(json!({
                "k": k, "ef": ef, "k + changed": all_gone, "asked for": middle(&mut asked),
                "recall": recall(&truth, questions, |q| search(q).0), "ms": time(questions, |q| { search(q); }),
            }));
        }
        let recent_ms = time(questions, |q| {
            ways.recent(q);
        });
        let lost = own.then(|| {
            let some = (0..items).step_by(items.div_ceil(500));
            let own = |place: usize| &block.numbers[place * dims..][..dims];
            let lost = some.filter(|place| {
                let found = ways.split(own(*place), 160, 160, false).0;
                !found.iter().any(|(id, _)| *id == block.ids[*place])
            });
            lost.count()
        });
        report(json!({
            "step": step, "gone from the index": gone, "in the small table": recent, "small table alone, ms": recent_ms,
            "lost of 500": lost, "searches": lines,
        }));
    };
    check("made", &block, &questions, true);

    // A file is 30 items near each other. When it changes, all of them are embedded again. One has a new text. For the
    // others, the model gives nearly the same numbers.
    let place = block.numbers[items / 3 * dims..][..dims].to_vec();
    let file: Vec<Uuid> = block
        .nearest(&place, 30, How::Avx2)
        .iter()
        .map(|(id, _)| *id)
        .collect();
    let own = |block: &Block, id: &Uuid| block.numbers[block.places[id] * dims..][..dims].to_vec();
    let first: Vec<_> = file.iter().map(|id| own(&block, id)).collect();
    let mut noise = Random(123);
    let mut times = Vec::new();
    for edit in 1..=200 {
        for (at, id) in file.iter().enumerate() {
            let vector = if at == edit % 30 {
                version(&first[at])
            } else {
                let mut vector = own(&block, id);
                add(
                    &mut vector,
                    0.001 / (dims as f32).sqrt(),
                    &noise.vector(dims),
                );
                vector
            };
            let start = Instant::now();
            ways.write_split(*id, &vector);
            times.push(start.elapsed().as_secs_f64() * 1e3);
            block.put(*id, &vector);
        }
        if [20, 200].contains(&edit) {
            let near: Vec<_> = first
                .iter()
                .take(21)
                .map(|vector| version(vector))
                .collect();
            check(
                &format!("a file of 30 items {edit} times, questions near it"),
                &block,
                &near,
                false,
            );
            check("the same, other questions", &block, &questions, true);
        }
    }
    report(json!({"one item written, ms": round(middle(&mut times))}));

    // Spread evenly
    let mut next = 0;
    let mut steps = vec![100, 1000, 3000];
    steps.push(items / 3);
    steps.sort();
    steps.dedup();
    for changed in steps
        .into_iter()
        .filter(|changed| *changed <= items / 2 || *changed == 3000)
    {
        while next < changed.min(items) {
            let id = block.ids[next * 7919 % items];
            next += 1;
            let vector = version(&own(&block, &id));
            ways.write_split(id, &vector);
            block.put(id, &vector);
        }
        check(
            &format!("{changed} items changed"),
            &block,
            &questions,
            true,
        );
    }
    report(json!({"most memory, MB": most_memory()}));
}

/// The way `short`, and `block` beside it.
fn memory(kind: &str, dims: usize, items: usize) {
    let mut source = Source::new(kind, dims, items, 7);
    let db = Database::init_with_schema().expect("a database");
    db.setup_multi_embedding().expect("tables");
    let ways = Ways::new(db, dims);
    let all: Vec<Uuid> = (1..=items as u128).map(Uuid::from_u128).collect();
    let before = megabytes();
    for part in all.chunks(32) {
        let vectors: Vec<_> = part.iter().map(|id| (*id, source.next())).collect();
        ways.write(
            &vectors
                .iter()
                .map(|(id, v)| (*id, v.as_slice()))
                .collect::<Vec<_>>(),
        );
    }
    let questions: Vec<Vec<f32>> = (0..41).map(|_| source.next()).collect();
    report(json!({"items": items, "embeddings MB": round(megabytes() - before)}));
    let before = megabytes();
    let start = Instant::now();
    let short = Short::read(&ways, &all);
    report(
        json!({"way": "short", "made in s": round(start.elapsed().as_secs_f64()), "MB": round(megabytes() - before)}),
    );
    let before = megabytes();
    let start = Instant::now();
    let block = Block::read(&ways, &all);
    report(
        json!({"way": "block", "made in s": round(start.elapsed().as_secs_f64()), "MB": round(megabytes() - before)}),
    );
    for k in [12, 160] {
        for (name, how) in ways_of_block() {
            let times = time(&questions, |q| {
                std::hint::black_box(block.nearest(q, k, how));
            });
            report(json!({"way": name, "k": k, "ms": times}));
        }
        let truth: Vec<_> = questions
            .iter()
            .map(|q| ids(&block.nearest(q, k, How::Avx2)))
            .collect();
        for candidates in if k == 12 {
            [50, 100, 200]
        } else {
            [200, 300, 500]
        } {
            for threads in [false, true] {
                let search =
                    |q: &[f32]| ways.compare_again(q, &short.nearest(q, candidates, threads), k);
                let alone = time(&questions, |q| {
                    std::hint::black_box(short.nearest(q, candidates, threads));
                });
                let times = time(&questions, |q| {
                    search(q);
                });
                let recall = recall(&truth, &questions, search);
                report(
                    json!({"way": "short", "k": k, "candidates": candidates, "threads": if threads { 4 } else { 1 }, "ms": times, "without Cozo, ms": alone, "recall": recall}),
                );
            }
        }
    }
    report(json!({"most memory, MB": most_memory()}));
}

/// The space that old vectors take in the table of embeddings: a file of 50 items is edited 200 times, and each time all its
/// items lose their vectors and get them again, as the app does it.
fn history(dims: usize) {
    let db = Database::init_with_schema().expect("a database");
    db.setup_multi_embedding().expect("tables");
    let ways = Ways::new(db, dims);
    let mut source = Source::new("cluster", dims, 50, 7);
    let mut vectors: Vec<(Uuid, Vec<f32>)> = (1..=50)
        .map(|id| (Uuid::from_u128(id), source.next()))
        .collect();
    let table = ways.set.rel_name.as_ref();
    let write = |vectors: &[(Uuid, Vec<f32>)]| {
        ways.write(
            &vectors
                .iter()
                .map(|(id, v)| (*id, v.as_slice()))
                .collect::<Vec<_>>(),
        );
    };
    let before = megabytes();
    write(&vectors);
    let current = megabytes() - before;
    let retract = format!(
        "?[node_id, embedding_set_id, vector, at] := *{table}{{ node_id, embedding_set_id, vector @ 'NOW' }}, at = 'RETRACT'
         :put {table} {{ node_id, embedding_set_id, vector, at }}"
    );
    for edit in 0..200 {
        ways.run(&retract, BTreeMap::new());
        vectors[edit % 50].1 = source.next();
        write(&vectors);
    }
    let rows = ways.ask(
        &format!("?[count(node_id)] := *{table}{{ node_id }}"),
        BTreeMap::new(),
    );
    report(
        json!({"length": dims, "rows": rows[0][0].get_int(), "current MB": round(current), "with history MB": round(megabytes() - before)}),
    );
}

/// Two models for the same items, and an edit while the second is the active one. `folder` is a package; a copy is edited.
fn models(folder: &str) {
    let copy = tempfile::tempdir().expect("a folder");
    let copied = std::process::Command::new("cp")
        .args(["-r", &format!("{folder}/."), &copy.path().to_string_lossy()])
        .status();
    assert!(copied.expect("cp").success());
    let db = Database::init_with_schema().expect("a database");
    db.setup_multi_embedding().expect("tables");
    let store = || {
        let mut parsed =
            syn_parser::try_run_phases_and_merge(copy.path()).expect("the package parses");
        let trees = parsed.extract_module_trees();
        let graph = parsed.extract_merged_graph().expect("a graph");
        db.store_crate(graph, &trees).expect("stored");
    };
    store();
    let sets = [384, 4096].map(|dims| {
        let model = EmbeddingModelId::new_from_str(&format!("made up {dims}"));
        let provider = EmbeddingProviderSlug::new_from_str("test");
        let set = EmbeddingSet::new(provider, model, EmbeddingShape::new_dims_default(dims));
        db.put_embedding_set(&set).expect("the set");
        HnswExt::ensure_embedding_relation(&db, &set).expect("a table");
        db.create_embedding_index(&set).expect("an index");
        set
    });
    // Asks no model: the vector follows from the ID
    let embed = |set: &EmbeddingSet| {
        db.set_active_set(set.clone()).expect("active");
        let pending = db.list_pending().expect("listed");
        for part in pending.chunks(32) {
            let vector = |id: Uuid| {
                let vector = Random(id.as_u128() as u64).vector(set.dims() as usize);
                (id, vector.iter().map(|part| f64::from(*part)).collect())
            };
            let part = part.iter().map(|item| vector(item.id)).collect();
            EmbeddingExt::update_embeddings_batch(&db, part, set).expect("written");
        }
        pending.len()
    };
    let state = |step: &str| {
        let sets: Vec<Value> = sets.iter().map(|set| {
            db.set_active_set(set.clone()).expect("active");
            let count = |script: String| db.raw_query(&script).expect("counted").rows[0][0].get_int();
            let table = &set.rel_name;
            let kinds = NodeType::primary_and_assoc_nodes().map(|ty| KindSearch { ty, ef: 10, max_hits: 10 });
            let query = Random(1).vector(set.dims() as usize);
            let found = db.search_similar_kinds(set, &kinds, RetrievalScope::LoadedWorkspace, query, 10, None);
            json!({
                "length": set.dims(),
                "current vectors": count(format!("?[count(node_id)] := *{table}{{ node_id @ 'NOW' }}")),
                "in the index": count(format!("?[count(node_id)] := *{table}_distinct_places{{ node_id }}")),
                "without a vector": db.list_pending().expect("listed").len(),
                "hits of a search": found.expect("a search").iter().map(Vec::len).sum::<usize>(),
            })
        }).collect();
        report(json!({"step": step, "models": sets}));
    };
    let written = sets.each_ref().map(|set| embed(set));
    report(json!({"embedded": written}));
    state("both models");
    // A line at the end of the main file changes its items' places, not their texts, and adds one
    let file = copy.path().join("src/lib.rs");
    let text = std::fs::read_to_string(&file).expect("read");
    std::fs::write(&file, format!("{text}\npub fn added_by_an_edit() {{}}\n")).expect("written");
    store();
    state("a file edited");
    report(json!({"embedded with the active model alone": embed(&sets[1])}));
    state("embedded again");
    report(json!({"embedded when the other is active": embed(&sets[0])}));
    state("both again");
}

/// Vectors of a model that does not give them length 1.
fn lengths(dims: usize) {
    let cosine = |a: &[f32], b: &[f32]| {
        let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>();
        f64::from(1.0 - dot(a, b) / (dot(a, a) * dot(b, b)).sqrt())
    };
    for (name, least, most) in [
        ("1", 1.0, 1.0),
        ("0.9 to 1.1", 0.9, 1.1),
        ("0.5 to 2", 0.5, 2.0),
        ("8 to 12", 8.0, 12.0),
        ("20 to 30", 20.0, 30.0),
    ] {
        let db = Database::init_with_schema().expect("a database");
        db.setup_multi_embedding().expect("tables");
        let ways = Ways::new(db, dims);
        let mut source = Source::new("cluster", dims, 2000, 7);
        let mut random = Random(21);
        let mut vector = || {
            let mut vector = source.next();
            let length = (least + (most - least) * random.unit()) as f32;
            vector.iter_mut().for_each(|part| *part *= length);
            vector
        };
        let vectors: Vec<(Uuid, Vec<f32>)> = (1..=2000)
            .map(|id| (Uuid::from_u128(id), vector()))
            .collect();
        let questions: Vec<Vec<f32>> = (0..40).map(|_| vector()).collect();
        for part in vectors.chunks(200) {
            let part: Vec<_> = part
                .iter()
                .map(|(id, vector)| (*id, vector.as_slice()))
                .collect();
            ways.write(&part);
        }
        let mut lines = Vec::new();
        for k in [12, 160] {
            let (mut hits, mut shared) = (0, 0);
            for question in &questions {
                let mut by_cosine: Vec<_> = vectors
                    .iter()
                    .map(|(id, vector)| (*id, cosine(question, vector)))
                    .collect();
                by_cosine.sort_by(|a, b| a.1.total_cmp(&b.1));
                by_cosine.truncate(k);
                // With the limit of 100 of the app
                let found = ids(&ways.exact(question, k).0);
                hits += found.len();
                shared += found.intersection(&ids(&by_cosine)).count();
            }
            lines.push(json!({"k": k, "hits": hits as f64 / 40.0, "of the nearest by cosine": round(shared as f64 / 40.0 / k as f64)}));
        }
        report(json!({"lengths": name, "found": lines}));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = |at: usize| args[at].parse::<usize>().expect("a number");
    report(json!({"run": args.iter().take(7).collect::<Vec<_>>()}));
    match args.first().map(String::as_str) {
        Some("size") => {
            let minutes = args[4].parse().expect("minutes");
            size(&args[1], number(2), number(3), minutes, &args[5..]);
        }
        Some("build") => build(
            &args[1],
            number(2),
            number(3),
            number(4),
            number(5),
            &args[6],
        ),
        Some("queries") => queries(&args[1], number(2), number(3)),
        Some("split") => split(
            &args[1],
            number(2),
            number(3),
            number(4),
            number(5),
            args[6].parse().expect("minutes"),
        ),
        Some("memory") => memory(&args[1], number(2), number(3)),
        Some("history") => history(number(1)),
        Some("models") => models(&args[1]),
        Some("lengths") => lengths(number(1)),
        Some("edits") => edits(&args[1], number(2), number(3), number(4), number(5) as u64),
        _ => panic!("usage: see the head of this file"),
    }
}
