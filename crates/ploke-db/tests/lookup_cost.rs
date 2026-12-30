//! What finding one item costs must not grow with the crate.
//!
//! The same small module is looked at in a crate of 20 other files and in one of 80. The answers are equal, so
//! the allocations have to be equal too, but for the names of the files: a lookup reads the row of the crate, which
//! lists them. In a file of its own, since it counts all allocations of the program.

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use ploke_core::Answer;
use ploke_db::Database;
use ploke_db::helpers::{
    assoc_owner, find_item_texts, graph_resolve_edges, graph_resolve_exact, keep_modules_at,
};
use ploke_db::macro_calls::{gaps_at, gaps_in, made_by, outdated_users, uses_of};
use ploke_db::neighbors::neighbors;
use ploke_db::package_links::{users_of, uses_of as uses_of_others};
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

const WANTED: &str = "
pub struct Wanted { pub size: u32 }
impl Wanted { pub fn grow(&mut self) { self.size += 1; } }
impl Clone for Wanted { fn clone(&self) -> Self { Wanted { size: self.size } } }
pub fn find_me(wanted: &Wanted) -> u32 { wanted.size }
macro_rules! lamp { ($name:ident) => { pub struct $name; } }
lamp!(Desk);
absent!();
";

fn write_crate(root: &Path, files: usize) {
    let write = |path: &str, text: &str| fs::write(root.join(path), text).expect("write file");
    fs::create_dir_all(root.join("src")).expect("folder");
    write(
        "Cargo.toml",
        "[package]\nname = \"sized\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    // One line in the root for all other files, so that the root has as many items in both crates
    let mut others = String::new();
    for index in 0..files {
        others += &format!("pub mod m{index};\n");
        let text = format!(
            "pub struct Lamp{index} {{ pub watts: u32 }}\n\
             impl Lamp{index} {{ pub fn new(watts: u32) -> Self {{ Self {{ watts }} }} }}\n\
             impl Clone for Lamp{index} {{ fn clone(&self) -> Self {{ Self::new(self.watts) }} }}\n\
             pub fn swap(lamp: &Lamp{index}) -> u32 {{ lamp.watts }}\n\
             pub enum Mode{index} {{ On, Off }}\n\
             pub union Bits{index} {{ pub all: u32 }}\n\
             pub type Alias{index} = Lamp{index};\n\
             pub const SIZE{index}: u32 = 1;\n\
             pub static TOTAL{index}: u32 = 1;\n\
             pub trait Shine{index} {{ const WATTS: u32; type Color; fn shine(&self); }}\n\
             macro_rules! make{index} {{ () => {{}} }}\n\
             pub fn open(_: gone::Other{index}, _: made::Hidden{index}) {{}}\n\
             pub mod made {{ absent!(Hidden{index}); }}\n\
             #[derive(gone::Thing)] #[gone::wrap] pub struct Derived{index};\n\
             pub fn calls{index}(other: gone::Other{index}) {{ other.spin{index}(); gone::call{index}(); absent!(); }}\n"
        );
        fs::create_dir_all(root.join("src/others")).expect("folder");
        write(&format!("src/others/m{index}.rs"), &text);
    }
    write("src/lib.rs", "pub mod wanted;\npub mod others;\n");
    write("src/others.rs", &others);
    write("src/wanted.rs", WANTED);
}

/// Allocations of each lookup.
fn costs(files: usize) -> BTreeMap<String, usize> {
    let folder = tempfile::tempdir().expect("temporary folder");
    let root = fs::canonicalize(folder.path()).expect("folder");
    write_crate(&root, files);
    let mut parsed = try_run_phases_and_merge(&root).expect("the crate parses");
    let graph = parsed.extract_merged_graph().expect("graph");
    let db = Database::init_with_schema().expect("empty database");
    db.store_crate(graph, &parsed.extract_module_trees())
        .expect("the crate is stored");

    let file = root.join("src/wanted.rs");
    let path = ["crate", "wanted"].map(str::to_string);
    let mut costs = BTreeMap::new();
    let mut count = |what: String, work: &mut dyn FnMut()| {
        // The first run may fill caches
        work();
        let before = CALLS.load(Relaxed);
        work();
        costs.insert(what, CALLS.load(Relaxed) - before);
    };
    for (table, name) in [
        ("function", "find_me"),
        ("struct", "Wanted"),
        ("method", "grow"),
        ("module", "wanted"),
    ] {
        let find = || graph_resolve_exact(&db, table, &file, &path, name).expect("lookup");
        let found = find();
        assert_eq!(found.len(), 1, "{table} {name}");
        count(format!("lookup {name}"), &mut || drop(find()));
        count(format!("neighbors {name}"), &mut || {
            neighbors(&db, found[0].id).expect("neighbors");
        });
        count(format!("edges {name}"), &mut || {
            graph_resolve_edges(&db, table, &file, &path, name).expect("edges");
        });
        count(format!("users {name}"), &mut || {
            let Answer::AtLeast(users) = users_of(&db, found[0].id).expect("users") else {
                panic!("`absent!` can make users")
            };
            assert_eq!(users.found.len(), usize::from(name == "Wanted"));
        });
        // For a module, all calls are looked at
        if table != "module" {
            count(format!("gaps in {name}"), &mut || {
                gaps_in(&db, found[0].id).expect("gaps");
            });
        }
        count(format!("uses of others {name}"), &mut || {
            uses_of_others(&db, found[0].id).expect("uses");
        });
        match table {
            "method" => count("owner".to_string(), &mut || {
                assert_eq!(assoc_owner(&db, found[0].id).expect("owner"), "Wanted");
            }),
            "module" => count("modules at".to_string(), &mut || {
                let kept = keep_modules_at(&db, found.clone(), &path).expect("modules");
                assert_eq!(kept.len(), 1);
            }),
            _ => {}
        }
    }
    let id_of = |table: &str, name: &str| {
        let found = find_item_texts(&db, table, Some(&file), &path, name).expect("lookup");
        found[0].text().id()
    };
    let (desk, lamp) = (id_of("struct", "Desk"), id_of("macro", "lamp"));
    count("made by".to_string(), &mut || {
        assert!(made_by(&db, desk).expect("the call").is_some());
    });
    count("uses".to_string(), &mut || {
        assert_eq!(uses_of(&db, lamp).expect("uses").len(), 1);
    });
    count("gaps at".to_string(), &mut || {
        assert_eq!(gaps_at(&db, &file, &path).expect("gaps").len(), 1);
    });
    count("outdated users".to_string(), &mut || {
        assert!(outdated_users(&db).expect("users").is_empty());
    });
    costs
}

#[test]
fn finding_an_item_costs_the_same_in_a_larger_crate() {
    let small = costs(20);
    let large = costs(80);
    // `crate_context` is read twice for what packages share or use of each other. That is no search through the code: it
    // has one row for each loaded package. But the row lists the files, so each read costs a little more here.
    // The path of a file is two. Reading any table whole is more for each file, since each has a row in all of them.
    let grown = small.iter().filter(|(what, cost)| {
        let reads = match what.as_str() {
            "uses" | "outdated users" => 2,
            _ => 1,
        };
        large[*what] > **cost + 60 * 3 * reads
    });
    let grown = grown.map(|(what, cost)| format!("{what}: {cost} -> {}", large[what]));
    let grown = grown.collect::<Vec<_>>();
    assert!(grown.is_empty(), "allocations grow:\n{}", grown.join("\n"));
}
