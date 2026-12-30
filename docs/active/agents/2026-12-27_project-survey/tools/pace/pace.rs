//! Scratch driver of lane pace: times, allocations and samples of parse, merge, link, drop.
//! pace time|alloc|prof|aprof <dir> <rounds> [samples out]
use cozo::{Db, MemStorage};
use ploke_transform::schema::create_schema_all;
use ploke_transform::transform::{transform_parsed_graph, transform_parsed_workspace};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::time::Instant;
use syn_parser::resolve::type_resolution_v2::resolve_types_of_trees;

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
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = Path::new(&args[1]).to_path_buf();
    let rounds: usize = args[2].parse().unwrap();
    let mode = args[0].as_str();
    let manifest = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
    let workspace = !manifest.contains("[package]");
    match mode {
        "alloc" => COUNT.store(true, Relaxed),
        "aprof" => {
            if let Ok(n) = std::env::var("EVERY") {
                EVERY.store(n.parse().unwrap(), Relaxed);
            }
            COUNT.store(true, Relaxed);
            SAMPLE.store(true, Relaxed)
        }
        "heap" => {
            COUNT.store(true, Relaxed);
            LIMIT.store(std::env::var("PEAK_AT").unwrap().parse().unwrap(), Relaxed);
            HEAP.store(true, Relaxed)
        }
        "prof" => timer(1000),
        _ => {}
    }
    // Samples of allocations while storing, and not before.
    let only_store = std::env::var("ONLYSTORE").is_ok();
    let no_types = std::env::var("NOTYPES").is_ok();
    let no_store = std::env::var("NOSTORE").is_ok();
    // The schema takes long, and is made once per process.
    let new_db = || {
        let db = Db::new(MemStorage::default()).unwrap();
        db.initialize().unwrap();
        create_schema_all(&db).unwrap();
        db
    };
    drop(new_db());
    for _ in 0..rounds {
        let db = (!no_store).then(new_db);
        let mut line = String::new();
        let whole = mark();
        if workspace {
            let t = mark();
            let ws = syn_parser::parse_workspace(&dir, None).unwrap();
            step(&mut line, "parse+merge", t);
            let t = mark();
            let types = |c: &syn_parser::ParsedCrate| {
                let out = &c.parser_output;
                resolve_types_of_trees(out.merged_graph.as_ref().unwrap(), &out.module_trees)
                    .unwrap()
            };
            if !no_types {
                let r: Vec<_> = ws.crates.iter().map(types).collect();
                step(&mut line, "types", t);
                drop(r);
            }
            let t = mark();
            if only_store {
                NEXT.store(0, Relaxed);
            }
            match &db {
                Some(db) => drop(transform_parsed_workspace(db, ws).unwrap()),
                None => drop(ws),
            }
            step(&mut line, if no_store { "drop" } else { "store" }, t);
            // The whole workspace once more, with nothing changed: only comparing.
            if let (Some(db), true) = (&db, std::env::var("AGAIN").is_ok()) {
                let ws = syn_parser::parse_workspace(&dir, None).unwrap();
                if only_store {
                    NEXT.store(0, Relaxed);
                }
                let t = mark();
                let changes = transform_parsed_workspace(db, ws).unwrap();
                step(&mut line, "again", t);
                line += &format!(
                    "({} rows changed) ",
                    changes.iter().map(|c| c.rows).sum::<usize>()
                );
            }
        } else {
            let t = mark();
            let files = syn_parser::try_run_phases_and_resolve(&dir).unwrap();
            step(&mut line, "parse", t);
            let t = mark();
            let out = syn_parser::merge_parsed_files(files).unwrap();
            step(&mut line, "merge", t);
            let t = mark();
            if !no_types {
                let graph = out.merged_graph.as_ref().unwrap();
                let r = resolve_types_of_trees(graph, &out.module_trees).unwrap();
                step(&mut line, "types", t);
                drop(r);
            }
            let t = mark();
            let mut out = out;
            match &db {
                Some(db) => {
                    let (graph, trees) = (
                        out.extract_merged_graph().unwrap(),
                        out.extract_module_trees(),
                    );
                    drop(transform_parsed_graph(db, graph, &trees).unwrap())
                }
                None => drop(out),
            }
            step(&mut line, if no_store { "drop" } else { "store" }, t);
        }
        step(&mut line, "all", whole);
        if COUNT.load(Relaxed) {
            line += &format!("TOP {}", TOP.load(Relaxed));
        }
        println!("{line}");
    }
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    println!(
        "{}",
        status.lines().find(|l| l.starts_with("VmHWM")).unwrap()
    );
    if let Some(out) = args.get(3) {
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
