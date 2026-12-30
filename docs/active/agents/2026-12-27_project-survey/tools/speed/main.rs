//! One driver for several versions of ploke. Only functions that exist in all of them, except `related`.
//! cmp-X stages|actions|store|space|history|growth|leak|causes time|counts <plan> <source folder>   -> one JSON line on stdout
use std::alloc::{GlobalAlloc, Layout, System};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use cozo::{DataValue, ScriptMutability};
use ploke_core::{ArcStr, RetrievalScope};
use ploke_db::bm25_index::bm25_service;
use ploke_db::helpers::graph_resolve_exact;
use ploke_db::neighbors::neighbors;
use ploke_db::{Database, NodeType, TypeContextSeed};
use ploke_embed::cancel_token::CancellationToken;
use ploke_embed::indexer::{EmbeddingProcessor, IndexStatus, IndexerTask};
use ploke_embed::runtime::EmbeddingRuntime;
use ploke_io::IoManagerHandle;
use ploke_rag::{RagConfig, RagService, TokenBudget};
use ploke_tui::app_state::events::SystemEvent;
use ploke_tui::app_state::handlers::indexing::{index_target, index_workspace};
use ploke_tui::app_state::{
    AppState, ChatState, ConfigState, IndexTarget, IndexTargetDir, RuntimeConfig, SystemState,
    scan_paths_for_change_for_test,
};
use ploke_tui::chat_history::ChatHistory;
use ploke_tui::event_bus::{EventBus, EventBusCaps};
use ploke_tui::tools::code_item_lookup::{CodeItemLookup, LookupParams};
use ploke_tui::tools::get_code_edges::{CodeItemEdges, EdgesParams};
use ploke_tui::tools::request_code_context::{RequestCodeContextGat, RequestCodeContextParams};
use ploke_tui::tools::{Ctx, Tool};
use ploke_tui::{AppEvent, EventPriority};
use serde_json::{Value, json};
use tokio::sync::broadcast::error::TryRecvError;
use tokio::sync::{Mutex, RwLock, broadcast, oneshot};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;
use uuid::Uuid;

// ---- allocations ---------------------------------------------------------------------------
struct Counting;
static COUNT: AtomicBool = AtomicBool::new(false);
static CALLS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static LIVE: AtomicU64 = AtomicU64::new(0);
static PEAK: AtomicU64 = AtomicU64::new(0);
#[global_allocator]
static ALLOCATOR: Counting = Counting;
fn got(size: usize) {
    if COUNT.load(Relaxed) {
        CALLS.fetch_add(1, Relaxed);
        BYTES.fetch_add(size as u64, Relaxed);
        PEAK.fetch_max(LIVE.fetch_add(size as u64, Relaxed).wrapping_add(size as u64), Relaxed);
    }
}
fn gave(size: usize) {
    if COUNT.load(Relaxed) {
        LIVE.fetch_sub(size as u64, Relaxed);
    }
}
// SAFETY: every call goes to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 { got(l.size()); unsafe { System.alloc(l) } }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 { got(l.size()); unsafe { System.alloc_zeroed(l) } }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) { gave(l.size()); unsafe { System.dealloc(p, l) } }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        gave(l.size()); got(n); unsafe { System.realloc(p, l, n) }
    }
}

// ---- spans ---------------------------------------------------------------------------------
/// name -> (count, total ns from opening to closing, first opened, last closed)
static SPANS: StdMutex<BTreeMap<&'static str, (u64, u64, u64, u64)>> = StdMutex::new(BTreeMap::new());
const NAMES: [&str; 15] = [
    "Indexer::run", "process_batch", "embed_batch", "try_run_phases_and_merge_with_target", "run_discovery_phase_with_target",
    "analyze_files_parallel", "merge_targets", "resolve_types_of_trees", "transform_parsed_graph",
    "transform_parsed_workspace", "run_parse_resolved", "partition_by_selected_roots",
    "build_tree_and_prune_for_root_path", "try_run_phases_and_resolve_with_target", "next_batch",
];
struct Opened(u64);
struct Spans;
fn now() -> u64 {
    static START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
    START.elapsed().as_nanos() as u64
}
impl<S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>> Layer<S> for Spans {
    fn register_callsite(&self, m: &'static tracing::Metadata<'static>) -> tracing::subscriber::Interest {
        if m.is_span() && NAMES.contains(&m.name()) { tracing::subscriber::Interest::always() }
        else { tracing::subscriber::Interest::never() }
    }
    fn enabled(&self, m: &tracing::Metadata<'_>, _: Context<'_, S>) -> bool { m.is_span() && NAMES.contains(&m.name()) }
    fn on_new_span(&self, _: &tracing::span::Attributes<'_>, id: &tracing::span::Id, c: Context<'_, S>) {
        c.span(id).unwrap().extensions_mut().insert(Opened(now()));
    }
    fn on_close(&self, id: tracing::span::Id, c: Context<'_, S>) {
        let span = c.span(&id).unwrap();
        let from = span.extensions().get::<Opened>().unwrap().0;
        let to = now();
        let mut spans = SPANS.lock().unwrap();
        let entry = spans.entry(span.name()).or_insert((0, 0, from, to));
        entry.0 += 1;
        entry.1 += to - from;
        entry.2 = entry.2.min(from);
        entry.3 = to;
    }
}

// ---- meter ---------------------------------------------------------------------------------
fn held(name: &str) -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find_map(|l| l.strip_prefix(name)).unwrap();
    line.trim().strip_suffix(" kB").unwrap().parse::<u64>().unwrap() * 1024
}
fn cpu() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut t) };
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}
struct Meter { wall: u64, cpu: u64, calls: u64, bytes: u64 }
impl Meter {
    fn start() -> Self {
        SPANS.lock().unwrap().clear();
        std::fs::write("/proc/self/clear_refs", "5").unwrap();
        PEAK.store(LIVE.load(Relaxed), Relaxed);
        Self { calls: CALLS.load(Relaxed), bytes: BYTES.load(Relaxed), cpu: cpu(), wall: now() }
    }
    fn stop(self) -> Value {
        let (wall, cpu) = (now() - self.wall, cpu() - self.cpu);
        let mut out = json!({"ms": wall as f64 / 1e6, "cpu_ms": cpu as f64 / 1e6, "peak_mb": held("VmHWM:") as f64 / 1e6});
        unsafe { libc::malloc_trim(0) };
        out["rest_mb"] = json!(held("VmRSS:") as f64 / 1e6);
        if COUNT.load(Relaxed) {
            out["allocs"] = json!(CALLS.load(Relaxed) - self.calls);
            out["alloc_mb"] = json!((BYTES.load(Relaxed) - self.bytes) as f64 / 1e6);
            out["live_peak_mb"] = json!(PEAK.load(Relaxed) as f64 / 1e6);
            out["live_mb"] = json!(LIVE.load(Relaxed) as f64 / 1e6);
        }
        let start = self.wall;
        let spans: BTreeMap<_, _> = SPANS.lock().unwrap().iter()
            .map(|(name, (n, total, first, last))| (*name, json!({"n": n, "ms": *total as f64 / 1e6,
                "from": first.saturating_sub(start) as f64 / 1e6, "to": last.saturating_sub(start) as f64 / 1e6})))
            .collect();
        if !spans.is_empty() { out["spans"] = json!(spans); }
        out
    }
}
/// What the process holds now.
fn rest() -> Value {
    unsafe { libc::malloc_trim(0) };
    json!({"rss_mb": held("VmRSS:") as f64 / 1e6, "live_mb": LIVE.load(Relaxed) as f64 / 1e6})
}
/// Asks `REPEATS` times: the first answer's time, and the median of all.
async fn ask<T>(repeats: usize, f: impl AsyncFn() -> T) -> (Value, T) {
    let (mut ms, mut last) = (Vec::new(), None);
    let calls = CALLS.load(Relaxed);
    let began = Instant::now();
    for n in 0..repeats {
        // Slow answers are asked for less often.
        if n >= 1 && began.elapsed().as_secs() >= 6 { break; }
        let from = Instant::now();
        let answer = f().await;
        ms.push(from.elapsed().as_secs_f64() * 1e3);
        last = Some(answer);
    }
    let first = ms[0];
    ms.sort_by(f64::total_cmp);
    let mut out = json!({"first_ms": first, "ms": ms[ms.len() / 2], "min_ms": ms[0], "max_ms": ms[ms.len() - 1], "times": ms.len()});
    if COUNT.load(Relaxed) { out["allocs"] = json!((CALLS.load(Relaxed) - calls) / ms.len() as u64); }
    (out, last.unwrap())
}

/// `prepare.sh` lets the made-up embeddings of each version follow this too, and leaves out the vector index if CMP_NO_INDEX is set.
fn vector_size() -> u32 { std::env::var("CMP_DIMS").map_or(384, |n| n.parse().expect("a number")) }
fn made_up_set() -> ploke_core::embeddings::EmbeddingSet {
    use ploke_core::embeddings::*;
    EmbeddingSet::new(EmbeddingProviderSlug::new_from_str("local"), EmbeddingModelId::new_from_str("made-up"), EmbeddingShape::new_dims_default(vector_size()))
}

// ---- plans ---------------------------------------------------------------------------------
type Item = (&'static str, &'static str, &'static str, &'static str); // name, kind, module, file
type Edit = (&'static str, &'static str, &'static str); // file, text that it holds once, function found by the new word
struct Plan { edits: &'static [Edit], lookup: Item, small: Item, large: Item, terms: &'static str }
fn plan(name: &str) -> Plan {
    match name {
        "semver" => Plan {
            edits: &[("src/eval.rs", "    for cmp in &req.comparators {\n        if !matches_impl(cmp, ver) {", "matches_req")],
            lookup: ("matches_req", "function", "crate::eval", "src/eval.rs"),
            small: ("matches_req", "function", "crate::eval", "src/eval.rs"),
            large: ("Version", "struct", "crate", "src/lib.rs"),
            terms: "version comparator matches identifier" },
        "petgraph" => Plan {
            edits: &[("src/algo/mod.rs", "    let mut edge_sets = UnionFind::new(g.node_bound());\n    for edge in g.edge_references() {", "is_cyclic_undirected")],
            lookup: ("is_cyclic_undirected", "function", "crate::algo", "src/algo/mod.rs"),
            small: ("page_rank", "function", "crate::algo::page_rank", "src/algo/page_rank.rs"),
            large: ("Graph", "struct", "crate::graph_impl", "src/graph_impl/mod.rs"),
            terms: "graph node edge neighbors iterator" },
        "syn" => Plan {
            edits: &[("src/verbatim.rs", "    let mut cursor = begin.cursor();", "between")],
            lookup: ("between", "function", "crate::verbatim", "src/verbatim.rs"),
            small: ("between", "function", "crate::verbatim", "src/verbatim.rs"),
            large: ("ParseBuffer", "struct", "crate::parse", "src/parse.rs"),
            terms: "parse token stream cursor lookahead" },
        "ash" => Plan {
            edits: &[("src/util.rs", "    let size = x.seek(io::SeekFrom::End(0))?;", "read_spv")],
            lookup: ("read_spv", "function", "crate::util", "src/util.rs"),
            small: ("read_spv", "function", "crate::util", "src/util.rs"),
            large: ("Extent2D", "struct", "crate::vk::definitions", "src/vk/definitions.rs"),
            terms: "device memory image swapchain extension" },
        "tokio" => Plan {
            edits: &[("src/io/read_buf.rs", "    // SAFETY: `MaybeUninit<u8>` has the same memory layout as u8, and the caller\n    // promises to not write uninitialized bytes to the returned slice.\n    unsafe { &mut *(slice as *mut [u8] as *mut [MaybeUninit<u8>]) }", "slice_to_uninit_mut")],
            lookup: ("slice_to_uninit_mut", "function", "crate::io::read_buf", "src/io/read_buf.rs"),
            small: ("slice_to_uninit_mut", "function", "crate::io::read_buf", "src/io/read_buf.rs"),
            large: ("ReadBuf", "struct", "crate::io::read_buf", "src/io/read_buf.rs"),
            terms: "async read write buffer poll" },
        "ploke" => Plan {
            edits: &[("crates/common/src/lib.rs", "    workspace_root().join(\"tests/fixtures\")", "fixtures_dir"),
                     ("crates/ploke-eval/src/spec.rs", "    let git_dir = repo_root.join(\".git\");\n    let head = if git_dir.is_file() {", "resolve_head_sha")],
            lookup: ("graph_resolve_exact", "function", "crate::helpers", "crates/ploke-db/src/helpers.rs"),
            small: ("fixtures_dir", "function", "crate", "crates/common/src/lib.rs"),
            large: ("project_setup", "function", "crate::cli::prototype1_state::cli_facing", "crates/ploke-eval/src/cli/prototype1_state/cli_facing.rs"),
            terms: "database query embedding snippet search" },
        // In `serde` a macro makes the module of the edited file, so only a version that expands macros sees the edit.
        "serde" => Plan {
            edits: &[("src/private/de.rs", "    struct MissingFieldDeserializer<E>(&'static str, PhantomData<E>);", "missing_field")],
            lookup: ("missing_field", "function", "crate::private::de", "src/private/de.rs"),
            small: ("missing_field", "function", "crate::private::de", "src/private/de.rs"),
            large: ("missing_field", "function", "crate::private::de", "src/private/de.rs"),
            terms: "deserialize content field visitor" },
        "anstream" => Plan {
            edits: &[("src/auto.rs", "    let choice = ColorChoice::global();", "choice")],
            lookup: ("choice", "function", "crate::auto", "src/auto.rs"),
            small: ("choice", "function", "crate::auto", "src/auto.rs"),
            large: ("AutoStream", "struct", "crate::auto", "src/auto.rs"),
            terms: "stream color choice terminal" },
        "objc2-quartz-core" => Plan {
            edits: &[("src/lib.rs", "    1 + 1 // probe", "speed_probe")],
            lookup: ("speed_probe", "function", "crate", "src/lib.rs"),
            small: ("speed_probe", "function", "crate", "src/lib.rs"),
            large: ("CALayer", "struct", "crate::generated::CALayer", "src/generated/CALayer.rs"),
            terms: "layer animation context transform" },
        "toml_edit" => Plan {
            edits: &[("src/encode.rs", "    if !table.is_dotted() {", "visit_nested_tables")],
            lookup: ("visit_nested_tables", "function", "crate::encode", "src/encode.rs"),
            small: ("visit_nested_tables", "function", "crate::encode", "src/encode.rs"),
            large: ("Table", "struct", "crate::table", "src/table.rs"),
            terms: "table key value decor" },
        // Measured without edits and questions.
        "serde_core" => Plan { edits: &[], lookup: ("", "", "", ""), small: ("", "", "", ""), large: ("", "", "", ""), terms: "" },
        other => panic!("no plan {other}"),
    }
}

// ---- the app ------------------------------------------------------------------------------
struct App { bm25: tokio::sync::mpsc::Sender<bm25_service::Bm25Cmd>, state: Arc<AppState>, bus: Arc<EventBus>, folder: PathBuf, notes: StdMutex<Vec<String>> }
fn drain<T: Clone>(r: &mut broadcast::Receiver<T>) -> Vec<T> {
    let mut all = Vec::new();
    loop {
        match r.try_recv() {
            Ok(e) => all.push(e),
            Err(TryRecvError::Lagged(_)) => {}
            Err(_) => return all,
        }
    }
}
impl App {
    fn new(folder: &Path, search_index: bool) -> Self {
        let db = Arc::new(Database::init_with_schema().expect("schema"));
        if vector_size() != 384 { db.set_active_set(made_up_set()).expect("a set"); }
        let embedder = Arc::new(EmbeddingRuntime::from_shared_set(Arc::clone(&db.active_embedding_set), EmbeddingProcessor::new_mock()));
        let io_handle = IoManagerHandle::new();
        let bm25 = bm25_service::start(Arc::clone(&db), 0.0).expect("bm25");
        let (token, handle) = CancellationToken::new();
        let indexer = IndexerTask::new(Arc::clone(&db), io_handle.clone(), Arc::clone(&embedder), token, handle, None).with_bm25_tx(bm25.clone());
        let rag = RagService::new_full(Arc::clone(&db), Arc::clone(&embedder), io_handle.clone(), RagConfig::default(), bm25.clone()).expect("rag");
        let state = AppState {
            chat: ChatState::new(ChatHistory::new()),
            config: ConfigState::new(RuntimeConfig::default()),
            system: SystemState::default(),
            indexing_state: RwLock::new(None),
            indexer_task: search_index.then(|| Arc::new(indexer)),
            indexing_control: Arc::new(Mutex::new(None)),
            db, embedder, io_handle,
            proposals: RwLock::new(HashMap::new()),
            create_proposals: RwLock::new(HashMap::new()),
            rag: Some(Arc::new(rag)),
            budget: TokenBudget::default(),
        };
        Self { bm25, state: Arc::new(state), bus: Arc::new(EventBus::new(EventBusCaps::default())), folder: folder.into(), notes: StdMutex::default() }
    }
    fn note_events(&self, events: &mut broadcast::Receiver<AppEvent>) {
        for event in drain(events) {
            if let AppEvent::Error(e) = event {
                self.notes.lock().unwrap().push(format!("{:?}: {}", e.severity, e.message.chars().take(300).collect::<String>()));
            }
        }
    }
    fn check_done(&self, progress: &mut broadcast::Receiver<ploke_embed::indexer::IndexingStatus>) {
        if self.state.indexer_task.is_none() { return; }
        let last = drain(progress).pop().map(|p| (p.status, p.recent_processed, p.num_not_proc));
        assert!(matches!(last, Some((IndexStatus::Completed, ..))), "indexing ended as {last:?}; {:?}", self.notes.lock().unwrap());
    }
    async fn index(&self) -> Value {
        let mut progress = self.bus.index_subscriber();
        let mut events = self.bus.subscribe(EventPriority::Background);
        let meter = Meter::start();
        index_workspace(&self.state, &self.bus, Some(IndexTargetDir::new(self.folder.clone())), true).await;
        let cost = meter.stop();
        self.note_events(&mut events);
        self.check_done(&mut progress);
        cost
    }
    /// What the app does after a file changed: scan, then act on the `ReIndex` event that the scan sends.
    async fn update(&self, file: &Path) -> Value {
        let mut progress = self.bus.index_subscriber();
        let mut errors = self.bus.subscribe(EventPriority::Background);
        let mut events = self.bus.subscribe(EventPriority::Realtime);
        let meter = Meter::start();
        let (tx, rx) = oneshot::channel();
        scan_paths_for_change_for_test(&self.state, &self.bus, vec![file.into()], tx).await.expect("scan");
        let found = rx.await.expect("scan");
        let scan = meter.stop();
        self.note_events(&mut errors);
        // A version that does not have the file in its graph cannot see the edit; the table says so.
        if found.is_none() { return json!({"unseen": true, "scan": scan}); }
        assert_eq!(found.as_deref(), Some(&[file.to_path_buf()][..]), "the scan finds the edited file");
        let mut targets: Vec<IndexTarget> = drain(&mut events).into_iter().filter_map(|e| match e {
            AppEvent::System(SystemEvent::ReIndex { target }) => Some(target), _ => None }).collect();
        assert_eq!(targets.len(), 1, "one ReIndex");
        let meter = Meter::start();
        index_target(&self.state, &self.bus, targets.pop(), false).await;
        let refresh = meter.stop();
        self.note_events(&mut errors);
        self.check_done(&mut progress);
        json!({"ms": scan["ms"].as_f64().unwrap() + refresh["ms"].as_f64().unwrap(),
               "cpu_ms": scan["cpu_ms"].as_f64().unwrap() + refresh["cpu_ms"].as_f64().unwrap(), "scan": scan, "refresh": refresh})
    }
    async fn hits(&self, term: &str, k: usize) -> Vec<(Uuid, f32)> {
        self.state.rag.as_ref().unwrap().search_bm25_strict(term, k, RetrievalScope::LoadedWorkspace).await.expect("keyword search")
    }
    fn names(&self, hits: &[(Uuid, f32)]) -> Vec<String> {
        // An item that a macro made has no place in a file, which is an error here.
        let name = |id| self.state.db.get_snippet_nodes_ordered(vec![id]).map_or("(made)".to_string(), |n| n[0].name.clone());
        hits.iter().map(|h| name(h.0)).collect()
    }
    fn find(&self, (name, kind, module, file): Item) -> Result<Uuid, String> {
        let module: Vec<String> = module.split("::").map(str::to_string).collect();
        let found = graph_resolve_exact(&self.state.db, kind, &self.folder.join(file), &module, name).map_err(|e| e.to_string())?;
        match &found[..] { [one] => Ok(one.id), more => Err(format!("{name}: {} found", more.len())) }
    }
    fn context(&self) -> Ctx {
        Ctx { state: Arc::clone(&self.state), event_bus: Arc::clone(&self.bus), request_id: Uuid::nil(), parent_id: Uuid::nil(), call_id: ArcStr::from("cmp") }
    }
    /// The database part of `expand_hits_with_type_context`, as each version has it there.
    fn related(&self, seeds: &[Uuid]) -> (usize, usize) {
        let db = &self.state.db;
        let options = RagConfig::default().type_context.options;
        #[cfg(feature = "batch")]
        {
            let targets = db.type_targets_reachable_from_owners(seeds).expect("targets").len();
            let all: Vec<_> = seeds.iter().flat_map(|id| [TypeContextSeed::Owner(*id), TypeContextSeed::Target(*id)]).collect();
            (targets, db.expand_type_contexts(&all, options).expect("related").iter().map(|f| f.len()).sum())
        }
        #[cfg(not(feature = "batch"))]
        {
            let (mut targets, mut found) = (0, 0);
            for id in seeds {
                targets += db.type_targets_reachable_from_owner(*id).expect("targets").len();
                for seed in [TypeContextSeed::Owner(*id), TypeContextSeed::Target(*id)] {
                    found += db.expand_type_context(seed, options).expect("related").len();
                }
            }
            (targets, found)
        }
    }
    async fn questions(&self, plan: &Plan, repeats: usize) -> Value {
        let mut out = json!({});
        let id = self.find(plan.lookup);
        let (name, kind, module, file) = plan.lookup;
        let path = self.folder.join(file);
        let (cost, answer) = ask(repeats, async || {
            let params = LookupParams { item_name: Cow::from(name), file_path: path.to_string_lossy(), node_kind: Cow::from(kind), module_path: Cow::from(module) };
            CodeItemLookup::execute(params, self.context()).await.map(|a| a.content).map_err(|e| e.to_string())
        }).await;
        out["lookup"] = cost; out["lookup"]["answer"] = json!(answer.map(|a| a.len()).map_err(|e| e.chars().take(200).collect::<String>()));
        let (cost, answer) = ask(repeats, async || {
            let params = LookupParams { item_name: Cow::from("no_such_item"), file_path: path.to_string_lossy(), node_kind: Cow::from(kind), module_path: Cow::from(module) };
            CodeItemLookup::execute(params, self.context()).await.map(|a| a.content).map_err(|e| e.to_string())
        }).await;
        out["lookup_nothing"] = cost; out["lookup_nothing"]["answer"] = json!(answer.map(|a| a.len()).map_err(|e| e.chars().take(200).collect::<String>()));
        let (cost, answer) = ask(repeats, async || {
            let params = EdgesParams { item_name: Cow::from(name), file_path: path.to_string_lossy(), node_kind: Cow::from(kind), module_path: Cow::from(module) };
            CodeItemEdges::execute(params, self.context()).await.map(|a| a.content).map_err(|e| e.to_string())
        }).await;
        out["edges_tool"] = cost; out["edges_tool"]["answer"] = json!(answer.map(|a| a.len()).map_err(|e| e.chars().take(200).collect::<String>()));
        let _ = id;
        for (label, item) in [("near_small", plan.small), ("near_large", plan.large)] {
            match self.find(item) {
                Ok(id) => {
                    let (cost, n) = ask(repeats, async || neighbors(&self.state.db, id).expect("neighbors")).await;
                    out[label] = cost;
                    out[label]["found"] = json!([n.parents.len(), n.siblings.len(), n.children.len()]);
                }
                Err(e) => out[label] = json!({"error": e}),
            }
        }
        // Edges and scans read these, whichever item they are about.
        #[cfg(feature = "gaps")]
        {
            let (cost, all) = ask(repeats, async || ploke_db::macro_calls::gaps(&self.state.db).map(|g| g.len()).map_err(|e| e.to_string())).await;
            out["all_gaps"] = cost; out["all_gaps"]["n"] = json!(all);
        }
        let (cost, hits) = ask(repeats, async || self.hits(plan.terms, 12).await).await;
        out["keyword"] = cost; out["keyword"]["hits"] = json!(self.names(&hits));
        let seeds: Vec<Uuid> = hits.iter().map(|h| h.0).collect();
        // By meaning. Each text is another one, so each has another vector.
        if self.state.indexer_task.is_some() {
            let asked = std::cell::Cell::new(0);
            let rag = self.state.rag.as_ref().unwrap();
            let (cost, found) = ask(40, async || {
                asked.set(asked.get() + 1);
                rag.search(&format!("what glows {}", asked.get()), 12, RetrievalScope::LoadedWorkspace).await.map(|h| h.len()).map_err(|e| e.to_string())
            }).await;
            out["meaning"] = cost; out["meaning"]["found"] = json!(found);
        }
        let (cost, found) = ask(repeats, async || self.related(&seeds)).await;
        out["related"] = cost; out["related"]["seeds"] = json!(seeds.len()); out["related"]["found"] = json!([found.0, found.1]);
        if self.state.indexer_task.is_some() {
            // The app makes its service while the database is empty, which turns related types off. This one has them.
            let state = &self.state;
            let rag = RagService::new_full(Arc::clone(&state.db), Arc::clone(&state.embedder), state.io_handle.clone(), RagConfig::default(), self.bm25.clone()).expect("rag");
            let budget = TokenBudget { max_total: 100_000, per_part_max: 2_000, ..Default::default() };
            let strategy = ploke_rag::RetrievalStrategy::Sparse { strict: Some(true) };
            let (cost, answer) = ask(repeats, async || rag.get_context(plan.terms, 12, &budget, &strategy, RetrievalScope::LoadedWorkspace).await.map(|c| c.parts.len()).map_err(|e| e.to_string())).await;
            out["context_with_types"] = cost;
            out["context_with_types"]["answer"] = json!(answer);
        }
        if self.state.indexer_task.is_some() {
            let (cost, answer) = ask(repeats, async || {
                let params = RequestCodeContextParams { token_budget_per_result: None, token_budget_total: None, search_term: Some(Cow::from(plan.terms)) };
                RequestCodeContextGat::execute(params, self.context()).await.map(|a| a.content).map_err(|e| e.to_string())
            }).await;
            out["search_tool"] = cost;
            out["search_tool"]["answer"] = json!(answer.map(|a| [a.len(), a.matches("\"snippet\"").count()]).map_err(|e| e.chars().take(200).collect::<String>()));
        }
        out
    }
    /// Rows of each table: those that hold now, and all that are kept.
    fn rows(&self) -> Value {
        let db = &self.state.db;
        let mut out = BTreeMap::new();
        for table in db.iter_relations().expect("tables") {
            if table.contains(':') { continue; }
            let columns = db.raw_query(&format!("::columns {table}")).expect("columns");
            let mut keys: Vec<String> = columns.rows.iter().filter(|r| r[1].get_bool() == Some(true)).filter_map(|r| r[0].get_str().map(str::to_string)).collect();
            let versioned = keys.iter().any(|k| k == "at");
            let all = db.raw_query(&format!("?[count({0})] := *{table}{{{0}}}", keys[0]));
            keys.retain(|k| k != "at");
            let now = if versioned { "@ 'NOW'" } else { "" };
            let held = db.raw_query(&format!("?[count({})] := *{table}{{{} {now}}}", keys[0], keys.join(", ")));
            let number = |r: Result<ploke_db::QueryResult, ploke_db::DbError>| r.ok().and_then(|r| r.rows[0][0].get_int());
            let (held, all) = (number(held), number(all));
            if all != Some(0) { out.insert(table, json!([held, all])); }
        }
        json!(out)
    }
    /// How much of what macros made is the same text again: whole calls, then single items.
    fn repeats(&self) -> Value {
        let Ok(calls) = self.state.db.raw_query("?[id, made_text] := *macro_call{id, made_text @ 'NOW'}, !is_null(made_text)") else { return Value::Null };
        let texts: HashMap<String, String> = calls.rows.iter().map(|r| (format!("{:?}", r[0]), r[1].get_str().unwrap().to_string())).collect();
        let count = |all: Vec<&str>| {
            let mut groups: HashMap<&str, usize> = HashMap::new();
            all.iter().for_each(|t| *groups.entry(t).or_default() += 1);
            json!({"n": all.len(), "bytes": all.iter().map(|t| t.len()).sum::<usize>(), "distinct": groups.len(),
                   "distinct_bytes": groups.keys().map(|t| t.len()).sum::<usize>(), "largest": groups.values().max()})
        };
        let items = self.state.db.raw_query("?[item_id, call_id, made_span] := *item_of_call{item_id, call_id, made_span @ 'NOW'}, !is_null(made_span)").expect("items");
        let mut parts = Vec::new();
        let mut spans: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
        for row in &items.rows {
            let span = row[2].get_slice().unwrap();
            let place = span[0].get_int().unwrap() as usize..span[1].get_int().unwrap() as usize;
            spans.entry(format!("{:?}", row[1])).or_default().push((place.start, place.end));
            parts.push(&texts[&format!("{:?}", row[1])][place]);
        }
        // How much of the text belongs to an item. Nothing reads the rest.
        let (mut without_items, mut in_items) = (0, 0);
        for (call, text) in &texts {
            let Some(places) = spans.get_mut(call) else { without_items += text.len(); continue };
            places.sort();
            let mut end = 0;
            for (from, to) in places { in_items += (*to).max(end) - (*from).max(end); end = end.max(*to); }
        }
        // What the texts take now, and with each text once in a table of its own.
        let live = || LIVE.load(Relaxed);
        let fresh = || Database::init_with_schema().expect("schema");
        let fill = |db: &Database, script: &str, rows: Vec<Vec<DataValue>>| {
            db.run_script(script, BTreeMap::from([("rows".to_string(), DataValue::List(rows.into_iter().map(DataValue::List).collect()))]), ScriptMutability::Mutable).expect("rows");
        };
        let mut numbers: HashMap<&str, i64> = HashMap::new();
        for text in texts.values() { let next = numbers.len() as i64; numbers.entry(text).or_insert(next); }
        let (now, once) = (fresh(), fresh());
        now.run_script(":create made_now {id: Uuid => made_text: String}", BTreeMap::new(), ScriptMutability::Mutable).expect("table");
        once.run_script(":create made_once {id: Uuid => text_id: Int}", BTreeMap::new(), ScriptMutability::Mutable).expect("table");
        once.run_script(":create text_once {text_id: Int => made_text: String}", BTreeMap::new(), ScriptMutability::Mutable).expect("table");
        let before = live();
        fill(&now, "?[id, made_text] <- $rows :put made_now {id => made_text}", calls.rows.clone());
        let now_bytes = live().wrapping_sub(before) as i64;
        let before = live();
        let links = calls.rows.iter().map(|r| vec![r[0].clone(), DataValue::from(numbers[r[1].get_str().unwrap()])]).collect();
        fill(&once, "?[id, text_id] <- $rows :put made_once {id => text_id}", links);
        fill(&once, "?[text_id, made_text] <- $rows :put text_once {text_id => made_text}", numbers.iter().map(|(t, n)| vec![DataValue::from(*n), DataValue::from(*t)]).collect());
        let once_bytes = live().wrapping_sub(before) as i64;
        json!({"bytes_of_calls_without_items": without_items, "bytes_in_items": in_items, "stored_bytes": now_bytes, "stored_once_bytes": once_bytes, "calls": count(texts.values().map(String::as_str).collect()), "items": count(parts)})
    }
    /// Items with equal vectors, which with the local hash are those with equal text.
    fn groups(&self) -> Value {
        let db = &self.state.db;
        let table = db.iter_relations().expect("tables").into_iter().find(|t| t.starts_with("emb_") && !t.contains(':')).expect("vectors");
        let rows = db.export_relations([table.as_str()].into_iter()).expect("vectors");
        let rows = &rows[&table];
        let column = rows.headers.iter().position(|h| h == "vector").expect("vector");
        let mut groups: HashMap<String, usize> = HashMap::new();
        rows.rows.iter().for_each(|r| *groups.entry(format!("{:?}", r[column])).or_default() += 1);
        json!({"n": rows.rows.len(), "distinct": groups.len(), "largest": groups.values().max(),
               "over_64": groups.values().filter(|n| **n > 64).sum::<usize>()})
    }
    fn saved(&self) -> f64 {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("backup.db");
        self.state.db.write_backup_to_path(&path).expect("backup");
        std::fs::metadata(&path).unwrap().len() as f64 / 1e6
    }
    fn history(&self, edits: usize) -> Value {
        let held = rest();
        json!({"edits": edits, "held": held, "backup_mb": self.saved(), "rows": self.rows(), "kept": db_kept_rows(&self.state.db)})
    }
    /// Bytes that each table takes in memory with its history: what a database with only this table holds more.
    fn table_bytes(&self) -> Value {
        use ploke_db::multi_embedding::db_ext::EmbeddingExt;
        let db = &self.state.db;
        let mut out = BTreeMap::new();
        for table in db.iter_relations().expect("tables") {
            if table.contains(':') { continue; }
            let fresh = Database::init_with_schema().expect("schema");
            let set = db.with_active_set(|set| set.clone()).expect("set");
            let _ = fresh.ensure_vector_embedding_relation(&set);
            let before = LIVE.load(Relaxed);
            let Ok(rows) = db.export_relations([table.as_str()].into_iter()) else { continue };
            let count = rows[&table].rows.len();
            if count == 0 { continue; }
            let done = fresh.import_relations(rows).map_err(|e| e.to_string().chars().take(200).collect::<String>());
            out.insert(table, match done {
                Ok(()) => json!([count, LIVE.load(Relaxed).wrapping_sub(before) as i64]),
                Err(e) => json!([count, e]),
            });
        }
        json!(out)
    }
    /// Bytes that each column of a table takes in memory: what a table of only this column holds more than one of nulls.
    fn column_bytes(&self, table: &str) -> Value {
        // Start and wren have no table of macro calls.
        if !self.state.db.iter_relations().expect("tables").into_iter().any(|name| name == table) { return Value::Null; }
        let all = self.state.db.export_relations([table].into_iter()).expect("rows").remove(table).expect("the table");
        let held = |value: &dyn Fn(&Vec<DataValue>) -> DataValue| {
            let fresh = Database::init_with_schema().expect("schema");
            fresh.run_script(":create probe {n: Int => v}", BTreeMap::new(), ScriptMutability::Mutable).expect("a table");
            let before = LIVE.load(Relaxed);
            let rows = all.rows.iter().zip(0i64..).map(|(row, n)| vec![DataValue::from(n), value(row)]).collect();
            let rows = cozo::NamedRows::new(vec!["n".into(), "v".into()], rows);
            fresh.import_relations(BTreeMap::from([("probe".to_string(), rows)])).expect("rows");
            LIVE.load(Relaxed).wrapping_sub(before) as i64
        };
        let nulls = held(&|_| DataValue::Null);
        let columns = all.headers.iter().enumerate();
        let columns: BTreeMap<_, _> = columns.map(|(i, name)| (name.clone(), held(&|row| row[i].clone()) - nulls)).collect();
        json!({"rows": all.rows.len(), "bytes": columns})
    }
    fn stored(&self) -> Value {
        let kept = db_kept_rows(&self.state.db);
        let file = tempfile::tempdir().unwrap();
        let path = file.path().join("backup.db");
        let from = Instant::now();
        self.state.db.write_backup_to_path(&path).expect("backup");
        let ms = from.elapsed().as_secs_f64() * 1e3;
        json!({"rows": self.rows(), "kept": kept, "backup_mb": std::fs::metadata(&path).unwrap().len() as f64 / 1e6, "backup_ms": ms})
    }
}
/// All rows of all tables with their history, and of the indices.
fn db_kept_rows(db: &Database) -> Value {
    let list = db.run_script("::relations", BTreeMap::new(), ScriptMutability::Immutable).expect("relations");
    let names: Vec<String> = list.rows.iter().filter_map(|r| r[0].get_str().map(str::to_string)).collect();
    let indices: Vec<&String> = names.iter().filter(|n| n.contains(':')).collect();
    let mut total = 0;
    for name in names.iter().filter(|n| !n.contains(':')) {
        if let Ok(rows) = db.export_relations([name.as_str()].into_iter()) { total += rows[name.as_str()].rows.len(); }
    }
    json!({"rows": total, "tables": names.len() - indices.len(), "indices": indices.len()})
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let t = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() { copy(&e.path(), &t) } else { std::fs::copy(e.path(), t).unwrap(); }
    }
}
/// Writes round `n` of the edit: one new line in the body of a function.
fn edit(root: &Path, (file, old, _): Edit, n: usize) -> PathBuf {
    let path = root.join(file);
    let text = std::fs::read_to_string(&path).unwrap();
    let before = format!("    let _ = \"zanzibar{}\";\n", n.wrapping_sub(1));
    let text = if n == 0 {
        assert_eq!(text.matches(old).count(), 1, "the edited text is there once");
        text.replace(old, &format!("    let _ = \"zanzibar0\";\n{old}"))
    } else {
        assert_eq!(text.matches(&before).count(), 1);
        text.replace(&before, &format!("    let _ = \"zanzibar{n}\";\n"))
    };
    std::fs::write(&path, text).unwrap();
    path
}

#[tokio::main]
async fn main() {
    now();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [what, mode, name, source] = &args[..] else { panic!("usage") };
    tracing_subscriber::registry().with(Spans).init();
    let folder = tempfile::tempdir().unwrap();
    COUNT.store(mode == "counts", Relaxed);
    let root = std::fs::canonicalize(folder.path()).unwrap().join("pkg");
    copy(Path::new(source), &root);
    if name == "objc2-quartz-core" {
        // The package has no written function to edit.
        let path = root.join("src/lib.rs");
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text + "\npub fn speed_probe() -> u32 {\n    1 + 1 // probe\n}\n").unwrap();
    }
    let counts = mode == "counts";
    let plan = plan(name);
    let repeats = if ["ploke", "ash", "syn", "tokio"].contains(&name.as_str()) { 7 } else { 21 };
    COUNT.store(counts, Relaxed);
    let mut out = json!({"version": env!("CARGO_PKG_NAME"), "what": what, "mode": mode, "plan": name, "dims": vector_size(), "no_index": std::env::var_os("CMP_NO_INDEX").is_some(), "base_mb": held("VmRSS:") as f64 / 1e6});
    match what.as_str() {
        "stages" => {
            let m = Meter::start();
            let files = syn_parser::try_run_phases_and_resolve(&root).expect("parse");
            out["parse"] = m.stop();
            let m = Meter::start();
            let mut parsed = syn_parser::merge_parsed_files(files).expect("link");
            out["link"] = m.stop();
            let before = LIVE.load(Relaxed);
            let db = Database::init_with_schema().expect("schema");
            out["empty_db_mb"] = json!(LIVE.load(Relaxed).wrapping_sub(before) as f64 / 1e6);
            let m = Meter::start();
            let graph = parsed.extract_merged_graph().expect("graph");
            let trees = parsed.extract_module_trees();
            db.store_crate(graph, &trees).expect("store");
            out["store"] = m.stop();
            drop((trees, parsed));
            out["graph_dropped"] = rest();
        }
        // `store`: without embeddings, so what is measured ends when the graph is stored.
        "actions" | "store" => {
            let app = App::new(&root, what == "actions");
            out["empty_mb"] = json!(held("VmRSS:") as f64 / 1e6);
            out["index"] = app.index().await;
            eprintln!("indexed {}", out["index"]["ms"]);
            if what == "store" {
                let m = Meter::start();
                let rag = app.state.rag.as_ref().unwrap();
                rag.bm25_rebuild().await.expect("keyword index");
                rag.bm25_status_with_timeout(Duration::from_secs(600)).await.expect("keyword index");
                out["keyword_index"] = m.stop();
            }
            out["stored"] = app.stored();
            let mut edits = Vec::new();
            for e in plan.edits {
                let path = edit(&root, *e, 0);
                let mut cost = if what == "actions" { app.update(&path).await } else {
                    let mut errors = app.bus.subscribe(EventPriority::Background);
                    let m = Meter::start();
                    let (tx, rx) = oneshot::channel();
                    scan_paths_for_change_for_test(&app.state, &app.bus, vec![path.clone()], tx).await.expect("scan");
                    let found = rx.await.expect("scan");
                    let scan = m.stop();
                    app.note_events(&mut errors);
                    assert_eq!(found.as_deref(), Some(&[path.clone()][..]));
                    let m = Meter::start();
                    let rag = app.state.rag.as_ref().unwrap();
                    rag.bm25_rebuild().await.expect("keyword index");
                    rag.bm25_status_with_timeout(Duration::from_secs(600)).await.expect("keyword index");
                    json!({"scan": scan, "keyword_index": m.stop()})
                };
                if cost["unseen"] == json!(true) { edits.push(cost); continue; }
                let hits = app.hits("zanzibar0", 5).await;
                cost["found"] = json!(app.names(&hits));
                cost["wanted"] = json!(e.2);
                edits.push(cost);
                eprintln!("edited");
            }
            out["edits"] = json!(edits);
            out["questions"] = app.questions(&plan, repeats).await;
            out["stored_after"] = app.stored();
            out["notes"] = json!(app.notes.lock().unwrap().clone());
        }
        // Where the time for the docs of files and impls in the keyword index goes: finding them, the row of the file of each, and their names.
        #[cfg(feature = "docs")]
        "docs" => {
            use ploke_db::multi_embedding::db_ext::{ABOVE_WANTED_RULES, COMPUTE_ONCE};
            let app = App::new(&root, false);
            app.index().await;
            let db = &app.state.db;
            let ms = |from: Instant| from.elapsed().as_secs_f64() * 1e3;
            let wanted = "wanted[id] := *impl{id, docstring @ 'NOW'}, docstring != null\n";
            let above = format!("{wanted}{ABOVE_WANTED_RULES}");
            // `helpers::type_label` asks this for one type at a time, `helpers::owner_label` and `neighbors::impl_label` the two below.
            let label = r#"
?[kind, value] := type_id = $id, *named_type{type_id, path: value @ 'NOW'}, kind = 'named'
?[kind, value] := type_id = $id, *reference_type{type_id, is_mutable, references_type: value @ 'NOW'}, is_mutable == false, kind = '&'
?[kind, value] := type_id = $id, *reference_type{type_id, is_mutable, references_type: value @ 'NOW'}, is_mutable == true, kind = '&mut '
?[kind, value] := type_id = $id, *raw_pointer_type{type_id, is_mutable, points_to: value @ 'NOW'}, is_mutable == false, kind = '*const '
?[kind, value] := type_id = $id, *raw_pointer_type{type_id, is_mutable, points_to: value @ 'NOW'}, is_mutable == true, kind = '*mut '
?[kind, value] := type_id = $id, *paren_type{type_id, inner_type: value @ 'NOW'}, kind = ''
?[kind, value] := type_id = $id, *slice_type{type_id, element_type: value @ 'NOW'}, kind = 'slice'
?[kind, value] := type_id = $id, *array_type{type_id, element_type: value @ 'NOW'}, kind = 'array'
?[kind, value] := type_id = $id, *tuple_type{type_id, element_types: value @ 'NOW'}, kind = 'tuple'
?[kind, value] := type_id = $id, *trait_object_type{type_id, trait_bounds: value @ 'NOW'}, kind = 'dyn'
?[kind, value] := type_id = $id, *trait_ref_type{type_id, path: value @ 'NOW'}, kind = 'named'
?[kind, value] := type_id = $id, *function_type{type_id @ 'NOW'}, kind = 'fn', value = null
?[kind, value] := type_id = $id, *never_type{type_id @ 'NOW'}, kind = 'never', value = null
?[kind, value] := type_id = $id, *macro_type{type_id, name: value @ 'NOW'}, kind = 'macro'
"#;
            let owner = "?[kind, value] := id = $id, *trait{id, name: value @ 'NOW'}, kind = 'trait'\n?[kind, value] := id = $id, *impl{id, self_type: value @ 'NOW'}, kind = 'impl'";
            let of_impl = "?[self_type, trait_type] := id = $id, *impl{id, self_type, trait_type @ 'NOW'}";
            let impls = db.raw_query("?[id, self_type, trait_type] := *impl{id, docstring, self_type, trait_type @ 'NOW'}, docstring != null").expect("impls").rows;
            let one = |script: &str, id: &DataValue| db.raw_query_params(script, BTreeMap::from([("id".to_string(), id.clone())])).expect("a label").rows.len();
            let from = Instant::now();
            let asked: usize = impls.iter().map(|row| one(owner, &row[0]) + one(of_impl, &row[0])).sum();
            out["owner_and_impl"] = json!({"ms": ms(from), "rows": asked});
            let from = Instant::now();
            let types = impls.iter().flat_map(|row| [&row[1], &row[1], &row[2]]).filter(|id| !matches!(id, DataValue::Null));
            out["type_label"] = json!({"rows": types.map(|id| one(label, id)).sum::<usize>(), "ms": ms(from)});
            let asked = [
                ("impls", format!("{wanted}?[id] := wanted[id]")),
                ("with_modules_above", format!("{above}?[id, file] := wanted[id], above[id, file], *module{{id: file @ 'NOW'}}\n{COMPUTE_ONCE}")),
                ("with_file_row", format!("{above}?[id, file, file_path, file_hash] := wanted[id], above[id, file], *file_mod{{owner_id: file, file_path, file_hash @ 'NOW'}}\n{COMPUTE_ONCE}")),
                ("file_row_once", format!("{above}files[file, file_path, file_hash] := *file_mod{{owner_id: file, file_path, file_hash @ 'NOW'}}\n?[id, file, file_path, file_hash] := wanted[id], above[id, file], files[file, file_path, file_hash]\n{COMPUTE_ONCE}")),
            ];
            for _ in 0..3 {
                for (name, script) in &asked {
                    let from = Instant::now();
                    let rows = db.raw_query(script).expect("docs").rows.len();
                    out[*name] = json!({"ms": ms(from), "rows": rows});
                }
                let from = Instant::now();
                let nodes = db.get_all_snippet_nodes().expect("nodes");
                out["all_nodes"] = json!({"ms": ms(from), "rows": nodes.len()});
            }
        }
        // Where the time for collecting items and for the keyword index goes.
        #[cfg(feature = "causes")]
        "causes" => {
            let app = App::new(&root, false);
            app.index().await;
            let db = &app.state.db;
            {
                use ploke_db::multi_embedding::db_ext::EmbeddingExt;
                let set = db.with_active_set(|set| set.clone()).expect("set");
                db.ensure_vector_embedding_relation(&set).expect("vectors");
            }
            // While a crate is stored, all its rows are held as values before the database has them.
            let before = LIVE.load(Relaxed);
            let tables: Vec<String> = db.iter_relations().expect("tables").into_iter().filter(|t| !t.contains(':')).collect();
            let held = db.export_relations(tables.iter().map(String::as_str)).expect("rows");
            out["rows_as_values_mb"] = json!(LIVE.load(Relaxed).wrapping_sub(before) as f64 / 1e6);
            drop(held);
            let ms = |from: Instant| from.elapsed().as_secs_f64() * 1e3;
            let mut pages = json!({});
            for size in [32, 128, 1_000_000] {
                // As `IndexerTask::next_batch`: every batch asks each kind of item that comes before the batch is full.
                let mut cursors: HashMap<NodeType, Uuid> = HashMap::new();
                let (from, mut asked, mut rows, mut batches) = (Instant::now(), 0, 0, 0);
                loop {
                    let mut got = 0;
                    for kind in NodeType::primary_and_assoc_nodes() {
                        if got >= size { break; }
                        let page = db.get_rel_with_cursor(kind, size - got, cursors.get(&kind).copied().unwrap_or(Uuid::nil())).expect("page");
                        asked += 1;
                        if let Some(last) = page.last_id { cursors.insert(kind, last); got += page.len(); }
                    }
                    if got == 0 { break; }
                    rows += got; batches += 1;
                }
                pages[size.to_string()] = json!({"ms": ms(from), "batches": batches, "queries": asked, "items": rows});
            }
            out["pages"] = pages;
            let from = Instant::now();
            let nodes = db.get_all_snippet_nodes().expect("nodes");
            out["all_nodes_ms"] = json!(ms(from));
            let (made, written): (Vec<_>, Vec<_>) = nodes.iter().partition(|n| matches!(n, ploke_core::ItemText::Made(_)));
            for (name, part) in [("made", &made), ("written", &written)] {
                let ids = part.iter().map(|n| n.id()).collect::<Vec<_>>();
                let from = Instant::now();
                db.get_item_texts_ordered(ids).expect("texts");
                out[name] = json!({"items": part.len(), "nodes_ms": ms(from)});
            }
            let from = Instant::now();
            let texts = ploke_embed::indexer::read_all_snippets(db, &app.state.io_handle).await.expect("texts");
            out["read_all_snippets_ms"] = json!(ms(from));
            for (name, part) in [("made", &made), ("written", &written)] {
                out[name]["text_bytes"] = json!(part.iter().filter_map(|n| texts.get(&n.id())).map(String::len).sum::<usize>());
            }
            let from = Instant::now();
            ploke_db::bm25_index::Bm25Indexer::rebuild_from_db(db, &HashMap::new()).expect("keywords");
            out["rebuild_names_only_ms"] = json!(ms(from));
            let from = Instant::now();
            ploke_db::bm25_index::Bm25Indexer::rebuild_from_db(db, &texts).expect("keywords");
            out["rebuild_ms"] = json!(ms(from));
        }
        // Parses and links the same package again and again, and stores nothing.
        "leak" => {
            let mut held = Vec::new();
            for n in 1..=20 {
                let files = syn_parser::try_run_phases_and_resolve(&root).expect("parse");
                drop(syn_parser::merge_parsed_files(files).expect("link"));
                if [1, 2, 3, 10, 20].contains(&n) { let mut now = rest(); now["n"] = json!(n); held.push(now); }
            }
            out["leak"] = json!(held);
        }
        // What is held after each step, as the counting allocator sees it, and what each table takes.
        "space" => {
            let start = LIVE.load(Relaxed);
            let live = || LIVE.load(Relaxed).wrapping_sub(start) as f64 / 1e6;
            let app = App::new(&root, false);
            out["app_empty"] = json!(live());
            out["index_graph"] = app.index().await;
            out["with_graph"] = json!(live());
            out["graph_backup_mb"] = json!(app.saved());
            let rag = app.state.rag.as_ref().unwrap();
            rag.bm25_rebuild().await.expect("keyword index");
            rag.bm25_status_with_timeout(Duration::from_secs(600)).await.expect("keyword index");
            out["with_keywords"] = json!(live());
            out["tables"] = app.table_bytes();
            out["rows"] = app.rows();
            out["repeats"] = app.repeats();
            out["columns"] = json!({"macro_call": app.column_bytes("macro_call")});
            drop(app);
            if name != "ploke" && name != "ash" {
                let app = App::new(&root, true);
                let start = LIVE.load(Relaxed);
                out["index_all"] = app.index().await;
                out["all_index_added"] = json!(LIVE.load(Relaxed).wrapping_sub(start) as f64 / 1e6);
                out["all_backup_mb"] = json!(app.saved());
                out["vector_rows"] = app.rows();
                out["groups"] = app.groups();
            }
        }
        // 200 edits of one function, each followed by a rescan and an update of the search index.
        "history" => {
            let app = App::new(&root, true);
            out["index"] = app.index().await;
            let mut held = vec![app.history(0)];
            for n in 0..200 {
                let path = edit(&root, plan.edits[0], n);
                let cost = app.update(&path).await;
                if [1, 20, 50, 100, 200].contains(&(n + 1)) {
                    let mut now = app.history(n + 1);
                    let word = format!("zanzibar{n}");
                    let (search, hits) = ask(21, async || app.hits(&word, 5).await).await;
                    now["update"] = cost;
                    now["search"] = search;
                    now["common"] = ask(21, async || app.hits(plan.terms, 12).await).await.0;
                    now["found"] = json!(app.names(&hits));
                    now["questions"] = app.questions(&plan, 5).await;
                    held.push(now);
                }
            }
            out["history"] = json!(held);
        }
        "growth" => {
            let app = App::new(&root, true);
            out["index"] = app.index().await;
            let mut rounds = Vec::new();
            for n in 0..20 {
                let path = edit(&root, plan.edits[0], n);
                let mut cost = app.update(&path).await;
                let word = format!("zanzibar{n}");
                let (search, hits) = ask(21, async || app.hits(&word, 5).await).await;
                cost["search"] = search;
                cost["found"] = json!(app.names(&hits));
                let (common, _) = ask(21, async || app.hits(plan.terms, 12).await).await;
                cost["common"] = common;
                if n == 0 || n == 19 { cost["questions"] = app.questions(&plan, 7).await; cost["stored"] = app.stored(); }
                rounds.push(cost);
            }
            out["rounds"] = json!(rounds);
            out["notes"] = json!(app.notes.lock().unwrap().clone());
        }
        other => panic!("{other}"),
    }
    let _ = NodeType::primary_and_assoc_nodes();
    println!("{out}");
}
