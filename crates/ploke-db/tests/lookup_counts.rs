//! What the lookups of one item cost, in bytes allocated: a count that grows with every row that is read, and with
//! the size of the row. Unlike time it does not depend on the machine.
#![cfg(feature = "typed_type_graph")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard};

use ploke_db::helpers::{
    assoc_owner, graph_resolve_edges, graph_resolve_exact, resolve_nodes_by_canon,
};
use ploke_db::{Database, neighbors::neighbors};
use uuid::Uuid;

struct Counting;

static ALLOCATED: AtomicU64 = AtomicU64::new(0);

// SAFETY: every call is passed on to `System` unchanged. `realloc` keeps its default, which calls `alloc`.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATED.fetch_add(layout.size() as u64, Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        unsafe { System.dealloc(block, layout) }
    }
}

#[global_allocator]
static HEAP: Counting = Counting;

/// The count is of the whole process, so only one test may run at a time.
fn alone() -> MutexGuard<'static, ()> {
    static ALONE: Mutex<()> = Mutex::new(());
    ALONE.lock().unwrap_or_else(|failed| failed.into_inner())
}

/// A stored package with these files in `src`.
struct Stored {
    folder: tempfile::TempDir,
    db: Database,
}

impl Stored {
    fn new(files: &[(String, String)]) -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        let write = |path: &str, text: &str| {
            let path = folder.path().join(path);
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("made");
            std::fs::write(path, text).expect("written");
        };
        let manifest = "[package]\nname = \"part\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
        write("Cargo.toml", manifest);
        for (name, text) in files {
            write(&format!("src/{name}"), text);
        }
        let output = syn_parser::try_run_phases_and_merge(folder.path());
        let mut output = output.expect("the package parses");
        let trees = output.extract_module_trees();
        let graph = output.extract_merged_graph().expect("a graph");
        let db = Database::init_with_schema().expect("a database");
        db.store_crate(graph, &trees).expect("stored");
        Self { folder, db }
    }

    fn bytes<T>(&self, lookup: impl Fn(&Database, &Path) -> T) -> u64 {
        // The first run also fills what is kept, such as compiled patterns.
        lookup(&self.db, self.folder.path());
        let before = ALLOCATED.load(Relaxed);
        lookup(&self.db, self.folder.path());
        ALLOCATED.load(Relaxed) - before
    }
}

/// The function `wanted` in `lib.rs`.
fn wanted(db: &Database, folder: &Path) -> Uuid {
    let module = ["crate".to_string()];
    let file = folder.join("src/lib.rs");
    let found = graph_resolve_exact(db, "function", &file, &module, "wanted");
    match found.expect("the lookup runs").as_slice() {
        [item] => item.id,
        other => panic!("{} items", other.len()),
    }
}

/// `lib.rs` with `count` functions beside the wanted one.
fn one_file(count: usize) -> Stored {
    let others = (0..count).map(|at| format!("pub fn other{at}() {{}}\n"));
    let text = format!("pub fn wanted() {{}}\n{}", others.collect::<String>());
    Stored::new(&[("lib.rs".to_string(), text)])
}

/// The row of a file lists all that is in it. When it was read again for each neighbour, four times the functions
/// cost up to sixteen times as much.
#[test]
fn neighbours_cost_no_more_each_in_a_larger_file() {
    let _alone = alone();
    let cost = |count: usize| {
        let stored = one_file(count);
        let id = wanted(&stored.db, stored.folder.path());
        let found = neighbors(&stored.db, id).expect("found");
        assert_eq!(found.siblings.len(), count);
        stored.bytes(|db, _| neighbors(db, id).expect("found"))
    };
    let (small, large) = (cost(500), cost(2000));
    assert!(large < small * 5, "{small} bytes, and then {large}");
}

/// The same for the edges of a module, one to each item in it.
#[test]
fn edges_cost_no_more_each_in_a_larger_file() {
    let _alone = alone();
    let cost = |count: usize| {
        let stored = one_file(count);
        let edges = |db: &Database, folder: &Path| {
            let (file, module) = (folder.join("src/lib.rs"), ["crate".to_string()]);
            graph_resolve_edges(db, "module", &file, &module, "crate").expect("found")
        };
        assert_eq!(edges(&stored.db, stored.folder.path()).len(), count + 1);
        stored.bytes(edges)
    };
    let (small, large) = (cost(500), cost(2000));
    assert!(large < small * 5, "{small} bytes, and then {large}");
}

/// The same for reading many items by ID, as a search does with its hits.
#[test]
fn items_by_id_cost_no_more_each_in_a_larger_file() {
    let _alone = alone();
    let cost = |count: usize| {
        let stored = one_file(count);
        let rows = stored.db.raw_query("?[id] := *function{id @ 'NOW'}");
        let rows = rows.expect("functions").rows;
        let ids: Vec<_> = rows
            .iter()
            .map(|row| ploke_db::to_uuid(&row[0]).expect("an ID"))
            .collect();
        assert_eq!(ids.len(), count + 1);
        stored.bytes(|db, _| {
            db.get_snippet_context_nodes_ordered(ids.clone())
                .expect("found")
        })
    };
    let (small, large) = (cost(500), cost(2000));
    assert!(large < small * 5, "{small} bytes, and then {large}");
}

/// `inner.rs` with the wanted function, a method and `count` other files. The wanted item has a file of its own, since
/// the root grows by a `mod` line for each file.
fn many_files(count: usize) -> Stored {
    let others = (0..count).map(|at| {
        let text = "pub struct Lamp;\nimpl Lamp { pub fn glow(&self, _: &mut Lamp) {} }\n";
        (format!("other{at}.rs"), text.to_string())
    });
    let lines = (0..count).map(|at| format!("pub mod other{at};\n"));
    let lib = format!("pub mod inner;\n{}", lines.collect::<String>());
    let inner = "pub fn wanted() {}\npub struct Own;\nimpl Own { pub fn only(&self) {} }\n";
    let own = [
        ("lib.rs".to_string(), lib),
        ("inner.rs".to_string(), inner.to_string()),
    ];
    Stored::new(&own.into_iter().chain(others).collect::<Vec<_>>())
}

/// By ID nothing has to be searched for, so the size of the crate does not matter.
#[test]
fn the_type_of_a_method_costs_the_same_in_a_larger_crate() {
    let _alone = alone();
    let cost = |files: usize| {
        let stored = many_files(files);
        let rows = stored
            .db
            .raw_query("?[id] := *method{id, name @ 'NOW'}, name == 'only'");
        let id = ploke_db::to_uuid(&rows.expect("the method").rows[0][0]).expect("an ID");
        assert_eq!(assoc_owner(&stored.db, id).expect("an owner"), "Own");
        stored.bytes(|db, _| assoc_owner(db, id).expect("an owner"))
    };
    let (small, large) = (cost(20), cost(80));
    assert!(
        large < small + small / 10,
        "{small} bytes, and then {large}"
    );
}

/// A gap: a link can be found only by its source, so to find what is around an item every link of all crates is read.
/// An exact lookup is given the file and walks down from it, but it still reads the row of every file.
#[test]
#[ignore = "needs a table of the links by their target, which waits for a decision"]
fn a_lookup_costs_the_same_in_a_larger_crate() {
    let _alone = alone();
    let (small, large) = (many_files(20), many_files(80));
    let module = ["crate".to_string(), "inner".to_string()];
    let exact = |db: &Database, folder: &Path| {
        let file = folder.join("src/inner.rs");
        let found = graph_resolve_exact(db, "function", &file, &module, "wanted");
        let found = found.expect("the lookup runs");
        assert_eq!(found.len(), 1);
        found[0].id
    };
    let mut grown = Vec::new();
    let mut check = |name: &str, lookup: &dyn Fn(&Database, &Path)| {
        let (before, after) = (small.bytes(lookup), large.bytes(lookup));
        if after > before + before / 10 {
            grown.push(format!("{name}: {before} bytes, and then {after}"));
        }
    };
    check("exact", &|db, folder| {
        exact(db, folder);
    });
    check("without a file", &|db, _| {
        let found = resolve_nodes_by_canon(db, "function", &module, "wanted");
        assert_eq!(found.expect("the lookup runs").len(), 1);
    });
    check("edges", &|db, folder| {
        let file = folder.join("src/inner.rs");
        let found = graph_resolve_edges(db, "function", &file, &module, "wanted");
        assert_eq!(found.expect("the lookup runs").len(), 1);
    });
    let id = exact(&small.db, small.folder.path());
    let other = exact(&large.db, large.folder.path());
    let of = |db: &Database| {
        if std::ptr::eq(db, &small.db) {
            id
        } else {
            other
        }
    };
    check("neighbours", &|db, _| {
        assert_eq!(neighbors(db, of(db)).expect("found").siblings.len(), 1);
    });
    check("by ID", &|db, _| {
        let found = db.get_snippet_context_nodes_ordered(vec![of(db)]);
        assert_eq!(found.expect("found").len(), 1);
    });
    assert!(grown.is_empty(), "{grown:#?}");
}
