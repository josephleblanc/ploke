//! Scratch driver of lane pace: one package of a workspace is stored again after an edit, as the app does it.
//! edit time|alloc|prof|aprof|heap <workspace> <package folder> <file in it> <rounds> [samples out]
//! The workspace is copied. Peaks are those of the scan alone. PEAK_AT (heap mode) counts from the first edit on.
use ploke_db::Database;
use ploke_transform::transform::CrateChange;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::time::Instant;
use syn_parser::KnownPackages;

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
fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
        let (path, to) = (entry.path(), to.join(entry.file_name()));
        if path.is_dir() {
            copy(&path, &to)
        } else {
            std::fs::copy(&path, &to).unwrap();
        }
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
fn scan(db: &Database, known: &KnownPackages, root: &Path, line: &mut String) -> CrateChange {
    let t = mark();
    let mut out = syn_parser::parse_crate_with_packages(root, known).unwrap();
    step(line, "parse", t);
    let t = mark();
    let graph = out.extract_merged_graph().unwrap();
    let trees = out.extract_module_trees();
    let change = db.store_crate(graph, &trees).unwrap();
    drop((trees, out));
    step(line, "store", t);
    change
}
/// All rows of all crates, one per line.
fn dump(db: &Database, to: &mut String) {
    let ids = "?[id] := *crate_context { id @ 'NOW' }";
    let ids = db.run_script(ids, Default::default(), cozo::ScriptMutability::Immutable);
    for id in ids.unwrap().rows {
        let cozo::DataValue::Uuid(id) = &id[0] else {
            panic!()
        };
        for table in ploke_transform::transform::rows_of_crate(db, id.0).unwrap() {
            for row in table.rows {
                *to += &format!("{} {row:?}\n", table.table);
            }
        }
    }
}
/// Edits that remove, add, move and bring back items, and all rows after each.
fn edits(db: &Database, known: &KnownPackages, root: &Path, file: &Path, out: &str) {
    let text = std::fs::read_to_string(file).unwrap();
    let ends: Vec<_> = text
        .match_indices("\n}\n")
        .map(|(at, end)| at + end.len())
        .collect();
    let half = ends[ends.len() / 2];
    let moved = format!(
        "//! Moved.\n{}pub fn pace_probe() {{}}\n{}",
        &text[half..],
        &text[..half]
    );
    let mut all = String::new();
    for (name, now) in [
        ("added", format!("{text}\npub fn pace_probe() {{}}\n")),
        ("half", text[..half].to_string()),
        ("moved", moved),
        ("back", text.clone()),
        ("nothing", text.clone()),
    ] {
        std::fs::write(file, now).unwrap();
        let change = scan(db, known, root, &mut String::new());
        let line = format!(
            "== {name}: rows {} removed {:?} items {:?} files {} crates {:?} seen {}\n",
            change.rows,
            change.removed,
            change.items,
            change.files.len(),
            change.crates,
            change.is_seen_by_others
        );
        println!(
            "{name} rows {} removed {} items {}",
            change.rows,
            change.removed.len(),
            change.items.len()
        );
        all += &line;
        dump(db, &mut all);
    }
    std::fs::write(out, all).unwrap();
}
/// One edit after the other, each undone before the next: how many files, item hashes and rows it changes.
/// `CASES` has lines of `name | file | old text | new text`; no old text puts the new one in front.
fn cases(db: &Database, known: &KnownPackages, root: &Path, list: &str) {
    let rows = || {
        let mut all: std::collections::BTreeMap<String, std::collections::HashSet<String>> =
            Default::default();
        let ids = "?[id, root_path] := *crate_context { id, root_path @ 'NOW' }";
        let ids = db.run_script(ids, Default::default(), cozo::ScriptMutability::Immutable);
        for id in ids.unwrap().rows {
            let cozo::DataValue::Uuid(key) = &id[0] else {
                panic!()
            };
            if Path::new(id[1].get_str().unwrap()) != root {
                continue;
            }
            for table in ploke_transform::transform::rows_of_crate(db, key.0).unwrap() {
                let of_table = all.entry(table.table.clone()).or_default();
                of_table.extend(table.rows.iter().map(|row| format!("{row:?}")));
            }
        }
        all
    };
    scan(db, known, root, &mut String::new());
    let first = rows();
    println!(
        "rows of the package {}",
        first.values().map(|rows| rows.len()).sum::<usize>()
    );
    for case in std::fs::read_to_string(list).unwrap().lines() {
        let [name, file, old, new] = case.split(" | ").collect::<Vec<_>>()[..] else {
            panic!("{case}")
        };
        let (old, new) = (old.replace("\\n", "\n"), new.replace("\\n", "\n"));
        let path = root.join(file);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(&old), "{name}");
        std::fs::write(&path, text.replacen(&old, &new, 1)).unwrap();
        let mut line = String::new();
        let change = scan(db, known, root, &mut line);
        let after = rows();
        let mut tables = Vec::new();
        for (table, now) in &after {
            let new = now.difference(&first[table]).count();
            let gone = first[table].difference(now).count();
            if new + gone > 0 {
                tables.push((new.max(gone), table.as_str(), new, gone));
            }
        }
        tables.sort_by(|a, b| b.cmp(a));
        let all: usize = tables.iter().map(|table| table.0).sum();
        let tables: Vec<_> = tables
            .iter()
            .map(|(_, table, new, gone)| format!("{table} +{new} -{gone}"))
            .collect();
        println!(
            "== {name}: files {}, hashes of items {}, items removed {}, written {}, rows that differ {all}\n   {}\n   {line}",
            change.files.len(),
            change.items.len(),
            change.removed.len(),
            change.rows,
            tables.join(", ")
        );
        std::fs::write(&path, text).unwrap();
        scan(db, known, root, &mut String::new());
        assert!(rows() == first, "{name}: undone");
    }
}
/// What each table takes: its rows are written into another database.
fn tables(db: &Database) {
    let rows = db.run_script(
        "::relations",
        Default::default(),
        cozo::ScriptMutability::Immutable,
    );
    for row in rows.unwrap().rows {
        let name = row[0].get_str().unwrap().to_string();
        if name.contains(':') {
            continue;
        }
        let one = Database::init_with_schema().unwrap();
        let rows = db.export_relations([name.as_str()].into_iter()).unwrap();
        let count = rows[&name].rows.len();
        let before = LIVE.load(Relaxed);
        one.import_relations(rows.clone()).unwrap();
        let kb = (LIVE.load(Relaxed) - before) >> 10;
        println!("{kb:7} KB {count:7} rows {name}");
    }
}
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = args[0].as_str();
    let dir: PathBuf = std::env::temp_dir()
        .join(std::env::var("NAME").unwrap_or(format!("pace-edit-{}", std::process::id())));
    copy(Path::new(&args[1]), &dir);
    let root = dir.join(&args[2]);
    let file = root.join(&args[3]);
    let rounds: usize = args[4].parse().unwrap();
    if matches!(mode, "alloc" | "aprof" | "heap") {
        COUNT.store(true, Relaxed);
    }
    if mode == "heap" {
        HEAP.store(true, Relaxed);
    }
    let db = Database::init_with_schema().unwrap();
    let known = KnownPackages::default();
    let mut line = String::new();
    let t = mark();
    let ws = syn_parser::parse_workspace(&dir, None).unwrap();
    step(&mut line, "first parse", t);
    let t = mark();
    drop(db.store_workspace(ws).unwrap());
    step(&mut line, "first store", t);
    println!("{line} {}", resident());
    if std::env::var("TABLES").is_ok() {
        return tables(&db);
    }
    if let Ok(list) = std::env::var("CASES") {
        return cases(&db, &known, &root, &list);
    }
    if let Ok(out) = std::env::var("EDITS") {
        return edits(&db, &known, &root, &file, &out);
    }
    let trim = || {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        if std::env::var("TRIM").is_ok() {
            let t = Instant::now();
            unsafe { malloc_trim(0) };
            println!("trimmed in {} ms: {}", t.elapsed().as_millis(), resident());
        }
    };
    trim();
    match mode {
        "heap" => LIMIT.store(std::env::var("PEAK_AT").unwrap().parse().unwrap(), Relaxed),
        "aprof" => {
            EVERY.store(
                std::env::var("EVERY").map_or(64, |n| n.parse().unwrap()),
                Relaxed,
            );
            SAMPLE.store(true, Relaxed)
        }
        "prof" => timer(1000),
        _ => {}
    }
    for round in 0..rounds {
        TOP.store(0, Relaxed);
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, format!("{text}\npub fn pace_probe_{round}() {{}}\n")).unwrap();
        let mut line = String::new();
        let whole = mark();
        let change = scan(&db, &known, &root, &mut line);
        step(&mut line, "all", whole);
        if COUNT.load(Relaxed) {
            line += &format!("TOP {} ", TOP.load(Relaxed));
        }
        println!(
            "{line}rows {} items {} {}",
            change.rows,
            change.items.len(),
            resident()
        );
        trim();
    }
    if let Some(out) = args.get(5) {
        unsafe { setitimer(2, &Timer { a: [0; 4] }, std::ptr::null_mut()) };
        COUNT.store(false, Relaxed);
        let was_open = HEAP.swap(false, Relaxed);
        let b = base();
        let mut text = String::new();
        if mode == "heap" {
            println!("peak reached: {}", !was_open);
            let mut n = 0;
            for i in 0..CAP {
                let (key, (slot, weight)) = unsafe { (KEYS[i], INFO[i]) };
                if key == 0 {
                    continue;
                }
                let s = unsafe { &(&(*(&raw const STACKS)))[slot as usize] };
                let one: String = s
                    .iter()
                    .take_while(|a| **a != 0)
                    .map(|a| format!("{:x} ", a.wrapping_sub(b)))
                    .collect();
                for _ in 0..weight {
                    text += &one;
                    text.push('\n');
                    n += 1;
                }
            }
            std::fs::write(out, text).unwrap();
            println!("{} KB sampled", n * STEP >> 10);
            return;
        }
        let n = NEXT.load(Relaxed).min(MAX);
        for s in unsafe { &(&(*(&raw const STACKS)))[..n] } {
            for a in s.iter().take_while(|a| **a != 0) {
                text += &format!("{:x} ", a.wrapping_sub(b));
            }
            text.push('\n');
        }
        std::fs::write(out, text).unwrap();
        println!("{n} samples");
    }
}
