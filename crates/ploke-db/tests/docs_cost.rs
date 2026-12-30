//! What the docs of one more impl cost in the list for the keyword index. Each has a name made of types, and these are
//! read at once: a query for each of them took two thirds of the time for `ash`.
//!
//! In a file of its own, since it counts all allocations of the program.

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::BTreeSet;
use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use ploke_core::ItemText;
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

/// The types that a trait is implemented for, and how they are shown.
const TYPES: [(&str, &str); 9] = [
    ("&'static [Lamp; 2]", "&[Lamp; _]"),
    ("&'static mut [Vec<Lamp>]", "&mut [Vec]"),
    ("*const Lamp", "*const Lamp"),
    ("*mut (Lamp, &'static str)", "*mut (Lamp, &str)"),
    ("(Lamp, (u8, [Lamp; 1]))", "(Lamp, (u8, [Lamp; _]))"),
    ("Box<dyn Shine + Send>", "Box"),
    ("&'static (dyn Shine + Send)", "&dyn Shine + Send"),
    ("fn(Lamp) -> u8", "fn(_)"),
    ("()", "()"),
];

/// The names of the impls with docs, and the allocations for the list.
fn listed(lamps: usize) -> (BTreeSet<String>, usize) {
    let folder = tempfile::tempdir().expect("temporary folder");
    let root = fs::canonicalize(folder.path()).expect("folder");
    let write = |path: &str, text: &str| fs::write(root.join(path), text).expect("write file");
    fs::create_dir_all(root.join("src")).expect("folder");
    write(
        "Cargo.toml",
        "[package]\nname = \"lamps\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    let mut text = "pub struct Lamp;\npub trait Shine {}\n".to_string();
    for (written, _) in TYPES {
        text += &format!("/// Light.\nimpl Shine for {written} {{}}\n");
    }
    for index in 0..lamps {
        text += &format!("pub struct Lamp{index};\n/// Light.\nimpl Shine for Lamp{index} {{}}\n");
    }
    write("src/lib.rs", &text);
    let mut parsed = try_run_phases_and_merge(&root).expect("the crate parses");
    let graph = parsed.extract_merged_graph().expect("graph");
    let db = Database::init_with_schema().expect("empty database");
    let stored = db.store_crate(graph, &parsed.extract_module_trees());
    stored.expect("the crate is stored");

    // The first run may fill caches
    db.get_all_snippet_nodes().expect("items");
    let before = CALLS.load(Relaxed);
    let items = db.get_all_snippet_nodes().expect("items");
    let cost = CALLS.load(Relaxed) - before;
    let names = items.into_iter().filter_map(|item| match item {
        ItemText::Docs(docs) => Some(docs.name),
        ItemText::InFile(_) | ItemText::Made(_) => None,
    });
    (names.collect(), cost)
}

#[test]
fn the_types_of_all_impls_with_docs_are_read_at_once() {
    let (names, small) = listed(20);
    let (_, large) = listed(120);
    let lamps = (0..20).map(|index| format!("Shine for Lamp{index}"));
    let types = TYPES.map(|(_, shown)| format!("Shine for {shown}"));
    assert_eq!(names, lamps.chain(types).collect());
    let each = (large - small) / 100;
    eprintln!("{each} allocations for each struct and its impl");
    assert!(
        each < 3000,
        "{each} allocations for each struct and its impl"
    );
}
