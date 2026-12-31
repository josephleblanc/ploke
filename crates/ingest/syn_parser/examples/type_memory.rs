use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;
use syn_parser::parse_workspace;
use syn_parser::resolve::type_resolution_v2::bodies::resolve_types_and_bodies;
struct Counting;
static CALLS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
#[global_allocator]
static ALLOCATOR: Counting = Counting;
fn add(size: usize) {
    CALLS.fetch_add(1, Relaxed);
    BYTES.fetch_add(size, Relaxed);
    PEAK.fetch_max(LIVE.fetch_add(size, Relaxed) + size, Relaxed);
}
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        add(l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        unsafe { System.dealloc(p, l) }
    }
}
fn mb(n: usize) -> f64 {
    n as f64 / 1e6
}
fn main() {
    let dir = std::env::args().nth(1).unwrap();
    let root = std::path::Path::new(&dir).canonicalize().unwrap();
    let start = Instant::now();
    let parsed = parse_workspace(&root, None).unwrap();
    println!(
        "parsed {:.1} s, live {:.0} MB, peak {:.0}",
        start.elapsed().as_secs_f64(),
        mb(LIVE.load(Relaxed)),
        mb(PEAK.load(Relaxed))
    );
    println!("package | s | allocs k | bytes MB | work peak MB | left MB | types | uses | rest");
    let mut sum = [0.0f64; 8];
    for package in &parsed.crates {
        let output = &package.parser_output;
        let graph = output.merged_graph.as_ref().unwrap();
        let before = LIVE.load(Relaxed);
        PEAK.store(before, Relaxed);
        let (calls, bytes, start) = (CALLS.load(Relaxed), BYTES.load(Relaxed), Instant::now());
        let (types, mut code) = resolve_types_and_bodies(graph, &output.module_trees).unwrap();
        let time = start.elapsed().as_secs_f64();
        let (calls, bytes) = (CALLS.load(Relaxed) - calls, BYTES.load(Relaxed) - bytes);
        let (peak, left) = (PEAK.load(Relaxed) - before, LIVE.load(Relaxed) - before);
        for body in &mut code.bodies {
            body.types = Default::default();
        }
        let a = LIVE.load(Relaxed);
        for body in &mut code.bodies {
            body.uses = Vec::new();
        }
        let b = LIVE.load(Relaxed);
        let row = [
            time,
            calls as f64 / 1e3,
            mb(bytes),
            mb(peak),
            mb(left),
            mb(left + before - a),
            mb(a - b),
            mb(b - before),
        ];
        for (s, r) in sum.iter_mut().zip(row) {
            *s += r;
        }
        println!(
            "{} | {}",
            package.crate_context.name,
            row.map(|n| format!("{n:.1}")).join(" | ")
        );
        drop((types, code));
    }
    println!("all | {}", sum.map(|n| format!("{n:.1}")).join(" | "));
}
