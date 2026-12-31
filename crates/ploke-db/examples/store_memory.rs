use ploke_db::Database;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;
use syn_parser::parse_workspace;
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
fn mb(n: usize) -> f64 { n as f64 / 1e6 }
fn rss() { print!("{}", std::fs::read_to_string("/proc/self/status").unwrap().lines().filter(|l| l.starts_with("VmHWM") || l.starts_with("VmRSS")).map(|l| format!("{l}; ")).collect::<String>()) }
fn live() -> f64 { mb(LIVE.load(Relaxed)) }
fn main() {
    let dir = std::env::args().nth(1).unwrap();
    let root = std::path::Path::new(&dir).canonicalize().unwrap();
    let start = Instant::now();
    let parsed = parse_workspace(&root, None).unwrap();
    rss();
    println!("parsed {:.1} s live {:.0} peak {:.0}", start.elapsed().as_secs_f64(), live(), mb(PEAK.load(Relaxed)));
    PEAK.store(0, Relaxed);
    let (start, db) = (Instant::now(), Database::init_with_schema().unwrap());
    db.store_workspace(parsed).unwrap();
    rss();
    println!("stored {:.1} s live {:.0} peak {:.0}", start.elapsed().as_secs_f64(), live(), mb(PEAK.load(Relaxed)));
    for name in ["body", "body_user", "body_outside", "body_outside_user", "open_code_at", "open_code_total"] {
        let before = live();
        let n = db.raw_query_mut(&format!("::remove {name}"));
        println!("{name}: {:.0} MB {}", before - live(), n.is_ok());
    }
}
