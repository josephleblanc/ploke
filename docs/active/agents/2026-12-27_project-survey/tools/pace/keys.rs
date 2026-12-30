//! Scratch driver of lane pace: the keyword index of a workspace.
//! keys time|alloc|prof <workspace> <rounds> [samples out]
//! DUMP=<out> writes all items with their texts, and what a search for each word of each name finds, with the scores.
use ploke_core::{ItemText, RetrievalScope};
use ploke_db::{Database, bm25_index::Bm25Indexer};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::time::Instant;
use uuid::Uuid;

struct A;
static COUNT: AtomicBool = AtomicBool::new(false);
static SAMPLE: AtomicBool = AtomicBool::new(false);
static CALLS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static TOP: AtomicUsize = AtomicUsize::new(0);
static EVERY: AtomicUsize = AtomicUsize::new(64);
#[global_allocator]
static GLOBAL: A = A;
thread_local! { static FRAME: Cell<usize> = const { Cell::new(0) }; }
#[inline(always)]
fn rbp() -> usize {
    let r: usize;
    unsafe { std::arch::asm!("mov {}, rbp", out(reg) r, options(nomem, nostack)) };
    r
}
#[inline(always)]
fn add(size: usize, frame: usize) {
    if COUNT.load(Relaxed) {
        let n = CALLS.fetch_add(1, Relaxed);
        BYTES.fetch_add(size, Relaxed);
        let live = LIVE.fetch_add(size, Relaxed) + size;
        PEAK.fetch_max(live, Relaxed);
        if n % EVERY.load(Relaxed) == 0 && SAMPLE.load(Relaxed) {
            unsafe { record(0, frame) }
        }
    }
}
// Heap mode: a sample for each STEP bytes, which stays while the memory is in use. All stops when PEAK_AT bytes are live.
const STEP: usize = 16 << 10;
const CAP: usize = 1 << 19;
static HEAP: AtomicBool = AtomicBool::new(false);
static LIMIT: AtomicUsize = AtomicUsize::new(usize::MAX);
static LOCK: AtomicBool = AtomicBool::new(false);
static mut KEYS: [usize; CAP] = [0; CAP];
static mut INFO: [(u32, u32); CAP] = [(0, 0); CAP];
static mut FREE: [u32; MAX] = [0; MAX];
static mut FREES: usize = 0;
fn home(p: usize) -> usize {
    ((p >> 4).wrapping_mul(0x9E3779B97F4A7C15) >> 40) & (CAP - 1)
}
#[inline(always)]
fn heap_add(p: *mut u8, size: usize, frame: usize) {
    if !HEAP.load(Relaxed) {
        return;
    }
    let after = BYTES.load(Relaxed);
    let weight = after / STEP - (after - size) / STEP;
    if weight > 0 {
        unsafe { heap_put(p as usize, weight as u32, frame) }
    }
    if LIVE.load(Relaxed) >= LIMIT.load(Relaxed) {
        HEAP.store(false, Relaxed);
    }
}
#[inline(never)]
unsafe fn heap_put(p: usize, weight: u32, frame: usize) {
    unsafe {
        while LOCK.swap(true, std::sync::atomic::Ordering::Acquire) {}
        let slot = if FREES > 0 {
            FREES -= 1;
            FREE[FREES] as usize
        } else {
            NEXT.fetch_add(1, Relaxed)
        };
        if slot < MAX {
            record_at(slot, 0, frame);
            let mut i = home(p);
            while KEYS[i] != 0 {
                i = (i + 1) & (CAP - 1);
            }
            KEYS[i] = p;
            INFO[i] = (slot as u32, weight);
        }
        LOCK.store(false, std::sync::atomic::Ordering::Release);
    }
}
#[inline(always)]
fn heap_sub(p: *mut u8) {
    if HEAP.load(Relaxed) {
        unsafe { heap_del(p as usize) }
    }
}
unsafe fn heap_del(p: usize) {
    unsafe {
        while LOCK.swap(true, std::sync::atomic::Ordering::Acquire) {}
        let mut i = home(p);
        while KEYS[i] != 0 && KEYS[i] != p {
            i = (i + 1) & (CAP - 1);
        }
        if KEYS[i] == p {
            FREE[FREES] = INFO[i].0;
            FREES += 1;
            let mut j = i;
            loop {
                j = (j + 1) & (CAP - 1);
                if KEYS[j] == 0 {
                    break;
                }
                let k = home(KEYS[j]);
                let stays = if i <= j {
                    i < k && k <= j
                } else {
                    i < k || k <= j
                };
                if !stays {
                    KEYS[i] = KEYS[j];
                    INFO[i] = INFO[j];
                    i = j;
                }
            }
            KEYS[i] = 0;
        }
        LOCK.store(false, std::sync::atomic::Ordering::Release);
    }
}
#[inline(always)]
fn sub(size: usize) {
    if COUNT.load(Relaxed) {
        LIVE.fetch_sub(size, Relaxed);
    }
}
#[inline(always)]
fn hold(frame: usize) {
    let _ = FRAME.try_with(|f| f.set(frame));
}
unsafe impl GlobalAlloc for A {
    #[inline(never)]
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let frame = rbp();
        hold(frame);
        add(l.size(), frame);
        let p = unsafe { System.alloc(l) };
        heap_add(p, l.size(), frame);
        hold(0);
        p
    }
    #[inline(never)]
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        hold(rbp());
        sub(l.size());
        heap_sub(p);
        unsafe { System.dealloc(p, l) };
        hold(0);
    }
    #[inline(never)]
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let frame = rbp();
        hold(frame);
        sub(l.size());
        add(n, frame);
        heap_sub(p);
        let p = unsafe { System.realloc(p, l, n) };
        heap_add(p, n, frame);
        hold(0);
        p
    }
}
const MAX: usize = 1 << 17;
const DEEP: usize = 160;
static mut STACKS: [[usize; DEEP]; MAX] = [[0; DEEP]; MAX];
static NEXT: AtomicUsize = AtomicUsize::new(0);
#[repr(C)]
struct IoVec {
    base: usize,
    len: usize,
}
#[repr(C)]
struct Timer {
    a: [i64; 4],
}
#[repr(C)]
struct Action {
    handler: usize,
    mask: [u64; 16],
    flags: i32,
    restorer: usize,
}
unsafe extern "C" {
    fn process_vm_readv(
        pid: i32,
        l: *const IoVec,
        ln: usize,
        r: *const IoVec,
        rn: usize,
        f: usize,
    ) -> isize;
    fn getpid() -> i32;
    fn setitimer(which: i32, new: *const Timer, old: *mut Timer) -> i32;
    fn sigaction(sig: i32, new: *const Action, old: *mut Action) -> i32;
}
unsafe fn record(ip: usize, fp: usize) {
    let i = NEXT.fetch_add(1, Relaxed);
    if i < MAX {
        unsafe { record_at(i, ip, fp) }
    }
}
unsafe fn record_at(i: usize, ip: usize, mut fp: usize) {
    let s = unsafe { &mut (*(&raw mut STACKS))[i] };
    s[0] = 0;
    let mut n = 0;
    if ip != 0 {
        s[0] = ip;
        n = 1;
    }
    while n < DEEP {
        let mut two = [0usize; 2];
        let l = IoVec {
            base: two.as_mut_ptr() as usize,
            len: 16,
        };
        let r = IoVec { base: fp, len: 16 };
        if unsafe { process_vm_readv(getpid(), &l, 1, &r, 1, 0) } != 16 || two[1] < 4096 {
            break;
        }
        s[n] = two[1];
        n += 1;
        if two[0] <= fp {
            break;
        }
        fp = two[0];
    }
    if n < DEEP {
        s[n] = 0;
    }
}
extern "C" fn on_prof(_: i32, _: usize, ctx: usize) {
    // ucontext: flags, link, stack (24 bytes), then the registers
    let g = (ctx + 40) as *const usize;
    let (fp, ip) = unsafe { (*g.add(10), *g.add(16)) };
    let saved = FRAME.try_with(|f| f.get()).unwrap_or(0);
    unsafe { record(ip, if saved != 0 { saved } else { fp }) }
}
fn timer(us: i64) {
    unsafe {
        let act = Action {
            handler: on_prof as *const () as usize,
            mask: [0; 16],
            flags: 4 | 0x10000000,
            restorer: 0,
        };
        sigaction(27, &act, std::ptr::null_mut());
        setitimer(2, &Timer { a: [0, us, 0, us] }, std::ptr::null_mut());
    }
}
fn base() -> usize {
    let m = std::fs::read_to_string("/proc/self/maps").unwrap();
    usize::from_str_radix(m.split('-').next().unwrap(), 16).unwrap()
}
type Mark = (Instant, usize, usize);
fn mark() -> Mark {
    (Instant::now(), CALLS.load(Relaxed), BYTES.load(Relaxed))
}
fn step(line: &mut String, name: &str, from: Mark) {
    let ms = from.0.elapsed().as_secs_f64() * 1e3;
    if COUNT.load(Relaxed) {
        let live = LIVE.load(Relaxed);
        let (calls, bytes) = (
            CALLS.load(Relaxed) - from.1,
            (BYTES.load(Relaxed) - from.2) >> 10,
        );
        let peak = PEAK.swap(live, Relaxed);
        TOP.fetch_max(peak, Relaxed);
        *line += &format!(
            "{name}: {calls} calls {bytes} KB, live {} peak {} KB | ",
            live >> 10,
            peak >> 10
        );
    } else {
        *line += &format!("{name} {ms:.1} ");
    }
}
/// The resident size and its peak, in MB; the peak starts again.
fn resident() -> String {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let of = |name| {
        let line = status.lines().find(|l| l.starts_with(name)).unwrap();
        let kb = line.split_whitespace().nth(1).unwrap();
        kb.parse::<usize>().unwrap() >> 10
    };
    std::fs::write("/proc/self/clear_refs", "5").unwrap();
    format!("rss {} peak {} MB", of("VmRSS"), of("VmHWM"))
}
pub fn save(out: &str) {
    unsafe { setitimer(2, &Timer { a: [0; 4] }, std::ptr::null_mut()) };
    let b = base();
    let n = NEXT.swap(0, Relaxed).min(MAX);
    let mut text = String::new();
    for s in unsafe { &(&(*(&raw const STACKS)))[..n] } {
        for a in s.iter().take_while(|a| **a != 0) {
            text += &format!("{:x} ", a.wrapping_sub(b));
        }
        text.push('\n');
    }
    std::fs::write(out, text).unwrap();
    eprintln!("{n} samples");
}
fn texts<'a>(nodes: &'a [ItemText]) -> HashMap<Uuid, String> {
    let mut files: HashMap<&'a Path, String> = HashMap::new();
    let text = |node: &'a ItemText| match node {
        ItemText::InFile(item) => {
            let file = files.entry(&item.file_path);
            let file = file.or_insert_with(|| std::fs::read_to_string(&item.file_path).unwrap());
            (item.id, file[item.start_byte..item.end_byte].to_string())
        }
        ItemText::Made(item) => (item.id, item.text.clone()),
        ItemText::Docs(item) => (item.id, item.text.clone()),
    };
    nodes.iter().map(text).collect()
}
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = args[0].as_str();
    if mode == "alloc" {
        COUNT.store(true, Relaxed);
    }
    if mode == "parse" {
        timer(1000);
        for _ in 0..args[2].parse().unwrap() {
            let mut line = String::new();
            let t = mark();
            let ws = syn_parser::parse_workspace(Path::new(&args[1]), None).unwrap();
            step(&mut line, "parse", t);
            drop(ws);
            println!("{line}");
        }
        return save(&args[3]);
    }
    let db = Database::init_with_schema().unwrap();
    let mut line = String::new();
    let t = mark();
    let ws = syn_parser::parse_workspace(Path::new(&args[1]), None).unwrap();
    drop(db.store_workspace(ws).unwrap());
    step(&mut line, "store", t);
    println!("{line} {}", resident());
    // Writes a vector for each item, with the check whether it changed or (`plain`) without
    if mode == "put" {
        use ploke_db::multi_embedding::hnsw_ext::HnswExt;
        let plain = std::env::var("PLAIN").is_ok();
        let set = db.with_active_set(|set| set.clone()).unwrap();
        db.ensure_embedding_relation(&set).unwrap();
        if std::env::var("INDEX").is_ok() {
            db.create_embedding_index(&set).unwrap();
        }
        let pending = db.list_pending().unwrap();
        let (mut took, mut n, mut last) = (0.0, 0, 0);
        for batch in pending.chunks(32) {
            let read = db.read_pending(batch).unwrap();
            let vectors: Vec<_> = read
                .into_iter()
                .flat_map(|part| {
                    let ty = part.ty;
                    part.into_items().map(move |item| (ty, item))
                })
                .map(|(ty, item)| {
                    n += 1;
                    let vector =
                        (0..set.dims()).map(|i| ((n * 7 + i as usize * 13) % 1009) as f32 / 1009.0);
                    ploke_db::multi_embedding::db_ext::VectorOfText::new(
                        ty,
                        &item,
                        vector.collect(),
                    )
                })
                .collect();
            let start = std::time::Instant::now();
            if plain {
                let vectors = vectors.into_iter().map(|one| (one.id, one.vector));
                db.update_embeddings_batch(vectors.collect()).unwrap();
            } else {
                last += db.embed_unchanged(vectors).unwrap().len();
            }
            took += start.elapsed().as_secs_f64() * 1e3;
        }
        println!(
            "plain {plain} dims {} {n} items, written {last}, left {}: {took:.0} ms {}",
            set.dims(),
            db.list_pending().unwrap().len(),
            resident()
        );
        return;
    }
    if mode.starts_with("pend") {
        ploke_db::create_index_primary(&db).unwrap();
        println!("before {}", resident());
        if mode == "pendprof" {
            timer(1000);
        }
        for _ in 0..args[2].parse().unwrap() {
            let mut line = String::new();
            let t = mark();
            let pending = db.list_pending().unwrap();
            step(&mut line, "list", t);
            let (mut with, mut without, mut n, mut size) = (0.0, 0.0, [0, 0], 0);
            let t = mark();
            for batch in pending.chunks(32) {
                let start = std::time::Instant::now();
                let read = db.read_pending(batch).unwrap();
                let took = start.elapsed().as_secs_f64() * 1e3;
                let made = read.iter().any(|part| !part.made.is_empty());
                *(if made { &mut with } else { &mut without }) += took;
                n[made as usize] += 1;
                size += read
                    .iter()
                    .flat_map(|part| &part.made)
                    .map(|item| item.text.len())
                    .sum::<usize>();
            }
            step(&mut line, "batches", t);
            if let Ok(out) = std::env::var("READ") {
                let mut all: Vec<_> = pending.iter().map(|item| format!("{item:?}")).collect();
                for batch in pending.chunks(32) {
                    for part in db.read_pending(batch).unwrap() {
                        let ty = part.ty;
                        all.extend(part.into_items().map(|item| format!("{ty:?} {item:?}")));
                    }
                }
                all.sort();
                std::fs::write(out, all.join("\n")).unwrap();
            }
            println!(
                "{line} | {} items, made batches {} {with:.0} ms, others {} {without:.0} ms, made texts {size} B {}",
                pending.len(),
                n[1],
                n[0],
                resident()
            );
        }
        return save(&args[3]);
    }
    if mode == "ask" {
        return ask(&db, args[2].parse().unwrap(), &args[3]);
    }
    if mode == "prof" {
        timer(1000);
    }
    for _ in 0..args[2].parse().unwrap() {
        let mut line = String::new();
        let whole = mark();
        let t = mark();
        let nodes = db.get_all_snippet_nodes().unwrap();
        step(&mut line, "nodes", t);
        let t = mark();
        let texts = texts(&nodes);
        step(&mut line, "read", t);
        let t = mark();
        let index = Bm25Indexer::rebuild_from_db(&db, &texts).unwrap();
        step(&mut line, "index", t);
        step(&mut line, "all", whole);
        println!("{line} items {} {}", index.doc_count(), resident());
    }
    if let Some(out) = args.get(3) {
        save(out);
    }
    if let Ok(out) = std::env::var("DUMP") {
        let nodes = db.get_all_snippet_nodes().unwrap();
        let index = Bm25Indexer::rebuild_from_db(&db, &texts(&nodes)).unwrap();
        let mut lines: Vec<String> = nodes.iter().map(|node| format!("{node:?}")).collect();
        let names = nodes.iter().map(|node| node.name());
        let words = names.flat_map(|name| name.split(|c: char| !c.is_alphanumeric()));
        for word in words.collect::<BTreeSet<_>>() {
            let scope = RetrievalScope::LoadedWorkspace;
            let found = index.search(word, usize::MAX, scope).into_iter();
            let mut found: Vec<_> = found.map(|doc| (doc.id, doc.score.to_bits())).collect();
            found.sort();
            lines.push(format!("{word}: {found:?}"));
        }
        lines.push(format!(
            "avgdl {}",
            index.compute_avgdl_from_staged().to_bits()
        ));
        std::fs::write(out, lines.join("\n")).unwrap();
    }
}
/// ask <workspace> <rounds> <file with scripts, a line `----` between them>
fn ask(db: &Database, rounds: usize, file: &str) {
    for script in std::fs::read_to_string(file).unwrap().split("----\n") {
        let mut line = String::new();
        let mut rows = 0;
        for _ in 0..rounds {
            let t = mark();
            rows = db.raw_query(script).unwrap().rows.len();
            step(&mut line, "", t);
        }
        println!("{rows} rows {line} {}", script.lines().next().unwrap());
    }
}
