//! What storing one crate costs must not grow with the crates stored beside it.
//!
//! In a file of its own and with one test, since it counts all allocations of the program.

use std::alloc::{GlobalAlloc, Layout, System};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use ploke_db::Database;
use syn_parser::try_run_phases_and_merge;

struct Counting;

static CALLS: AtomicUsize = AtomicUsize::new(0);

#[global_allocator]
static ALLOCATOR: Counting = Counting;

// SAFETY: every call goes to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        CALLS.fetch_add(1, Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        unsafe { System.dealloc(block, layout) }
    }
}

const SOURCE: &str = "
/// Gives light.
#[derive(Debug)]
pub struct Lamp { pub watts: u32 }
impl Lamp { pub fn brighter(&mut self, by: u32) { self.watts += by; } }
pub fn new_lamp(watts: u32) -> Lamp { Lamp { watts } }
";

fn write_crate(root: &Path, name: &str, source: &str) {
    fs::create_dir_all(root.join("src")).expect("folder");
    let manifest =
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
    fs::write(root.join("Cargo.toml"), manifest).expect("manifest");
    fs::write(root.join("src/lib.rs"), source).expect("source");
}

/// Stores the crate and returns the allocations of that, without those of parsing.
fn store(db: &Database, root: &Path) -> usize {
    let mut parsed = try_run_phases_and_merge(root).expect("the crate parses");
    let (graph, trees) = (parsed.extract_merged_graph(), parsed.extract_module_trees());
    let before = CALLS.load(Relaxed);
    let change = db.store_crate(graph.expect("a graph"), &trees);
    let calls = CALLS.load(Relaxed) - before;
    assert!(change.expect("the crate is stored").rows > 0);
    calls
}

/// The cost of the first storing, and of one after a comment was added, beside `others` crates.
fn costs_beside(others: usize) -> [usize; 2] {
    let folder = tempfile::tempdir().expect("temporary folder");
    let db = Database::init_with_schema().expect("database");
    for index in 0..others {
        let name = format!("other_{index}");
        write_crate(&folder.path().join(&name), &name, SOURCE);
        store(&db, &folder.path().join(&name));
    }
    let root = folder.path().join("measured");
    write_crate(&root, "measured", SOURCE);
    let first = store(&db, &root);
    write_crate(&root, "measured", &format!("{SOURCE}\n// more light\n"));
    [first, store(&db, &root)]
}

#[test]
fn storing_a_crate_does_not_cost_more_beside_others() {
    let (few, many) = (costs_beside(10), costs_beside(40));
    for (index, step) in ["first storing", "after a comment"].iter().enumerate() {
        let (few, many) = (few[index], many[index]);
        println!("{step}: {few} allocations beside 10 crates, {many} beside 40");
    }
    for (few, many) in few.into_iter().zip(many) {
        // The one row that each stored crate has in `crate_context` is read, to find a crate that was renamed or moved
        let for_each = many.saturating_sub(few) / 30;
        assert!(
            for_each < 30,
            "each other crate costs {for_each} allocations"
        );
    }
}
