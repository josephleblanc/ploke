//! Parsing a package again must not leave memory behind: `proc_macro2` keeps the text of every file for as long
//! as the thread lives, and the threads that parse live as long as the program.
//!
//! In a file of its own, since it counts all memory of the program.

use std::alloc::{GlobalAlloc, Layout, System};
use std::fs;
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};

use syn_parser::try_run_phases_and_merge;

struct Counting;

static IN_USE: AtomicIsize = AtomicIsize::new(0);

#[global_allocator]
static ALLOCATOR: Counting = Counting;

// SAFETY: every call goes to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        IN_USE.fetch_add(layout.size() as isize, Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        IN_USE.fetch_sub(layout.size() as isize, Relaxed);
        unsafe { System.dealloc(block, layout) }
    }
}

#[test]
fn parsing_again_leaves_no_memory_behind() {
    let folder = tempfile::tempdir().expect("temporary folder");
    let root = fs::canonicalize(folder.path()).expect("folder");
    let write = |path: &str, text: &str| fs::write(root.join(path), text).expect("write file");
    write(
        "Cargo.toml",
        "[package]\nname = \"again\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    fs::create_dir(root.join("src")).expect("folder");
    let mut lines = String::new();
    let mut size = 0;
    for file in 0..20 {
        lines += &format!("mod m{file};\n");
        let items = (0..50).map(|item| format!("/// Item {item}.\npub fn item{item}() {{}}\n"));
        let text: String = items.collect();
        size += text.len() as isize;
        write(&format!("src/m{file}.rs"), &text);
    }
    write("src/lib.rs", &lines);

    let parse = || drop(try_run_phases_and_merge(&root).expect("the package parses"));
    // Threads and tables that are made once
    for _ in 0..3 {
        parse();
    }
    let before = IN_USE.load(Relaxed);
    for _ in 0..10 {
        parse();
    }
    let left = IN_USE.load(Relaxed) - before;
    assert!(
        left < size,
        "parsing {size} bytes of source ten more times left {left} bytes in use"
    );
}
