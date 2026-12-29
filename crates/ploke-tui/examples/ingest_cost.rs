//! What indexing, rescanning and looking things up costs for one package, or for one member of a workspace.
//!
//! `cargo xtask measure` builds this file at two commits and compares the output, so it may use only
//! functions that exist at both. Usage: `ingest_cost counts|time <folder>`. The folder is copied.
//! In a workspace, `member0` is the crate that is edited, and the steps for a single package are left out.

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::HashMap;
use std::fs;
use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use ploke_core::RetrievalScope;
use ploke_db::bm25_index::bm25_service::{self, Bm25Status};
use ploke_db::helpers::graph_resolve_exact;
use ploke_db::multi_embedding::hnsw_ext::HnswExt;
use ploke_db::neighbors::neighbors;
use ploke_db::{Database, NodeType};
use ploke_embed::indexer::EmbeddingProcessor;
use ploke_embed::runtime::EmbeddingRuntime;
use ploke_io::IoManagerHandle;
use ploke_rag::{RagConfig, RagService, TokenBudget};
use ploke_tui::app_state::handlers::indexing::index_workspace;
use ploke_tui::app_state::{
    AppState, ChatState, ConfigState, IndexTargetDir, RuntimeConfig, SystemState,
    scan_paths_for_change_for_test,
};
use ploke_tui::chat_history::ChatHistory;
use ploke_tui::event_bus::{EventBus, EventBusCaps};
use syn_parser::{merge_parsed_files, try_run_phases_and_resolve};
use tokio::sync::{Mutex, RwLock, oneshot};
use uuid::Uuid;

/// Counts what is allocated, unless times are measured.
struct Counting;

static COUNT: AtomicBool = AtomicBool::new(false);
static CALLS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn allocated(size: usize) {
    if COUNT.load(Relaxed) {
        CALLS.fetch_add(1, Relaxed);
        BYTES.fetch_add(size, Relaxed);
        PEAK.fetch_max(LIVE.fetch_add(size, Relaxed) + size, Relaxed);
    }
}

fn freed(size: usize) {
    if COUNT.load(Relaxed) {
        LIVE.fetch_sub(size, Relaxed);
    }
}

// SAFETY: every call goes to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        allocated(layout.size());
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        allocated(layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        freed(layout.size());
        unsafe { System.dealloc(block, layout) }
    }
    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        freed(layout.size());
        allocated(size);
        unsafe { System.realloc(block, layout, size) }
    }
}

/// Runs one step and prints its cost, one figure on a line.
async fn step<T>(name: &str, work: impl Future<Output = T>) -> T {
    let (calls, bytes) = (CALLS.load(Relaxed), BYTES.load(Relaxed));
    let before = LIVE.load(Relaxed);
    PEAK.store(before, Relaxed);
    let start = Instant::now();
    let made = work.await;
    let elapsed = start.elapsed();
    if COUNT.load(Relaxed) {
        println!("{name} allocations {}", CALLS.load(Relaxed) - calls);
        println!("{name} allocated_bytes {}", BYTES.load(Relaxed) - bytes);
        println!("{name} peak_bytes {}", PEAK.load(Relaxed) - before);
        println!("{name} resting_bytes {}", LIVE.load(Relaxed));
    } else {
        println!("{name} time_us {}", elapsed.as_micros());
    }
    made
}

/// Prints how many rows the tables have now, without history. A step that loses items shows here.
fn print_rows(step: &str, db: &Database) {
    if !COUNT.load(Relaxed) {
        return;
    }
    let mut rows = 0;
    for table in db.iter_relations().expect("tables") {
        let columns = db
            .raw_query(&format!("::columns {table}"))
            .expect("columns");
        let rows_of_keys = columns.rows.iter();
        let keys = rows_of_keys.filter(|row| row[1].get_bool() == Some(true));
        let mut keys: Vec<_> = keys.filter_map(|row| row[0].get_str()).collect();
        let now = if keys.contains(&"at") { "@ 'NOW'" } else { "" };
        keys.retain(|key| *key != "at");
        let (first, keys) = (keys[0], keys.join(", "));
        let count = format!("?[count({first})] := *{table}{{{keys} {now}}}");
        let count = db.raw_query(&count).expect("count");
        rows += count.rows[0][0].get_int().expect("a number");
    }
    println!("{step} rows {rows}");
}

/// The app without an indexer, so that nothing is embedded and no work goes on in the background.
fn app() -> Arc<AppState> {
    let db = Arc::new(Database::init_with_schema().expect("empty database"));
    let embedder = Arc::new(EmbeddingRuntime::from_shared_set(
        Arc::clone(&db.active_embedding_set),
        EmbeddingProcessor::new_mock(),
    ));
    let io_handle = IoManagerHandle::new();
    let bm25 = bm25_service::start(Arc::clone(&db), 0.0).expect("keyword index");
    let rag = RagService::new_full(
        Arc::clone(&db),
        Arc::clone(&embedder),
        io_handle.clone(),
        RagConfig::default(),
        bm25,
    )
    .expect("search service");
    Arc::new(AppState {
        chat: ChatState::new(ChatHistory::new()),
        config: ConfigState::new(RuntimeConfig::default()),
        system: SystemState::default(),
        indexing_state: RwLock::new(None),
        indexer_task: None,
        indexing_control: Arc::new(Mutex::new(None)),
        db,
        embedder,
        io_handle,
        proposals: RwLock::new(HashMap::new()),
        create_proposals: RwLock::new(HashMap::new()),
        rag: Some(Arc::new(rag)),
        budget: TokenBudget::default(),
    })
}

/// In a module of its own, so that `neighbors` has the same answer in a package of any size.
const ADDED: &str = "pub mod measured { pub fn measured_here() {} }";

/// Rescans after `file` changed, and returns how many files the app reports as changed.
async fn rescan(state: &Arc<AppState>, bus: &Arc<EventBus>, file: &Path) -> usize {
    let (sender, receiver) = oneshot::channel();
    scan_paths_for_change_for_test(state, bus, vec![file.to_path_buf()], sender)
        .await
        .expect("rescan");
    receiver.await.expect("scan result").map_or(0, |f| f.len())
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("new folder");
    for entry in fs::read_dir(from).expect("folder") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("copied file");
        }
    }
}

async fn steps_of_package(root: &Path) {
    let files = step("parse", async { try_run_phases_and_resolve(root) }).await;
    let files = files.expect("package parses");
    let mut parsed = step("link", async { merge_parsed_files(files) })
        .await
        .expect("package links");
    let graph = parsed.extract_merged_graph().expect("graph");
    let trees = parsed.extract_module_trees();
    let scratch = Database::init_with_schema().expect("empty database");
    let stored = step("store", async { scratch.store_crate(graph, &trees) }).await;
    stored.expect("package is stored");
    print_rows("store", &scratch);
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, mode, package] = args.as_slice() else {
        panic!("usage: ingest_cost counts|time <folder>");
    };
    let folder = tempfile::tempdir().expect("temporary folder");
    let root = fs::canonicalize(folder.path()).expect("folder").join("pkg");
    copy(Path::new(package), &root);
    match mode.as_str() {
        "counts" => COUNT.store(true, Relaxed),
        "time" => {}
        other => panic!("unknown mode {other}"),
    }

    let is_package = root.join("src/lib.rs").exists();
    if is_package {
        steps_of_package(&root).await;
    }

    let state = app();
    let bus = Arc::new(EventBus::new(EventBusCaps::default()));
    let target = Some(IndexTargetDir::new(root.clone()));
    step("index", index_workspace(&state, &bus, target, true)).await;
    print_rows("index", &state.db);

    let edited = if is_package {
        root
    } else {
        root.join("member0")
    };
    let lib = edited.join("src/lib.rs");
    let source = fs::read_to_string(&lib).expect("src/lib.rs");
    let changed = step("rescan_unchanged", rescan(&state, &bus, &lib)).await;
    assert_eq!(changed, 0, "nothing was edited");
    fs::write(&lib, format!("{source}\n// measured\n")).expect("edit");
    let changed = step("rescan_comment", rescan(&state, &bus, &lib)).await;
    assert_eq!(changed, 1, "a comment changes its file");
    print_rows("rescan_comment", &state.db);
    fs::write(&lib, format!("{source}\n{ADDED}\n")).expect("edit");
    let changed = step("rescan_function", rescan(&state, &bus, &lib)).await;
    assert_eq!(changed, 1, "a function changes its file");
    print_rows("rescan_function", &state.db);

    let db = &state.db;
    let module = ["crate", "measured"].map(str::to_string);
    let find = || graph_resolve_exact(db, "function", &lib, &module, "measured_here");
    let found = step("lookup", async { find() }).await.expect("lookup");
    assert_eq!(found.len(), 1, "the new function is found");
    let near = step("neighbors", async { neighbors(db, found[0].id) }).await;
    near.expect("neighbors");
    let set = db
        .with_active_set(|set| set.clone())
        .expect("embedding set");
    db.ensure_embedding_relation(&set).expect("embedding table");
    // What the indexer reads to embed every item, in pages as it does
    step("embedding_pages", async {
        for kind in NodeType::primary_and_assoc_nodes() {
            let mut cursor = Uuid::nil();
            let page = |cursor| db.get_rel_with_cursor(kind, 100, cursor).expect("a page");
            while let Some(last) = page(cursor).last() {
                cursor = last.id;
            }
        }
    })
    .await;
    let rag = state.rag.as_ref().expect("search service");
    // The rebuild is only queued. The service answers about its status once the index is there.
    let build = async {
        rag.bm25_rebuild().await?;
        rag.bm25_status_with_timeout(Duration::from_secs(60)).await
    };
    let status = step("keywords_index", build).await.expect("keyword index");
    assert!(matches!(status, Bm25Status::Ready { .. }), "{status:?}");
    let hits = step(
        "keywords_search",
        rag.search_bm25_strict("measured_here", 10, RetrievalScope::LoadedWorkspace),
    )
    .await;
    assert!(
        !hits.expect("keyword search").is_empty(),
        "the new function is found"
    );
}
