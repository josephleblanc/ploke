// Scratch probe for F61 to F64. Copy into crates/ploke-tui/examples/ to build, and remove it afterwards.
#![allow(unused_imports)]
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ploke_core::tool_types::ToolName;
use ploke_core::{ArcStr, CrateId, RetrievalScope};
use ploke_db::bm25_index::bm25_service;
use ploke_db::{Database, NodeType, to_uuid};
use ploke_embed::cancel_token::CancellationToken;
use ploke_embed::indexer::{EmbeddingProcessor, IndexerTask};
use ploke_embed::runtime::EmbeddingRuntime;
use ploke_io::IoManagerHandle;
use ploke_rag::{RagConfig, RagService, TokenBudget};
use ploke_tui::app_state::events::SystemEvent;
use ploke_tui::app_state::handlers::indexing::index_workspace;
use ploke_tui::app_state::{
    AppState, ChatState, ConfigState, IndexTargetDir, RuntimeConfig, SystemState,
    scan_paths_for_change_for_test,
};
use ploke_tui::chat_history::ChatHistory;
use ploke_tui::event_bus::{EventBus, EventBusCaps};
use ploke_tui::{AppEvent, EventPriority};
use tokio::sync::{Mutex, RwLock};
use uuid::Uuid;
fn build_state() -> Arc<AppState> {
    let db = Arc::new(Database::init_with_schema().expect("init db"));
    let embedder = Arc::new(EmbeddingRuntime::from_shared_set(
        Arc::clone(&db.active_embedding_set),
        EmbeddingProcessor::new_mock(),
    ));
    let io_handle = IoManagerHandle::new();
    let bm25 = bm25_service::start(Arc::clone(&db), 0.0).expect("start keyword index");
    let (cancellation_token, cancel_handle) = CancellationToken::new();
    let indexer_task = IndexerTask::new(
        Arc::clone(&db),
        io_handle.clone(),
        Arc::clone(&embedder),
        cancellation_token,
        cancel_handle,
        None,
    )
    .with_bm25_tx(bm25.clone());
    let rag = RagService::new_full(
        Arc::clone(&db),
        Arc::clone(&embedder),
        io_handle.clone(),
        RagConfig::default(),
        bm25,
    )
    .expect("rag service");
    Arc::new(AppState {
        chat: ChatState::new(ChatHistory::new()),
        config: ConfigState::new(RuntimeConfig::default()),
        system: SystemState::default(),
        indexing_state: RwLock::new(None),
        indexer_task: Some(Arc::new(indexer_task)),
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

use ploke_tui::rag::tools::resolve_code_edit_request;
use ploke_tui::rag::utils::{ApplyCodeEditRequest, Edit};
const LIB: &str = "pub struct Lamp;\nimpl Lamp { pub fn glow(&self) -> u8 { 1 } }\npub fn first() -> u8 { 1 }\npub fn second() -> u8 { 2 }\npub fn third() -> u8 { 3 }\n";

fn ids(db: &Database) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    for rel in ["function","method","struct","module"] {
        for r in db.raw_query(&format!("?[name, id] := *{rel}{{ id, name @ 'NOW' }}")).unwrap().rows {
            out.insert(format!("{rel} {}", r[0].get_str().unwrap()), format!("{:?}", r[1]));
        }
    }
    out
}
fn diff(a: &std::collections::BTreeMap<String, String>, b: &std::collections::BTreeMap<String, String>) -> Vec<String> {
    a.iter().filter(|(k, v)| b.get(*k) != Some(*v)).map(|(k, _)| k.clone()).collect()
}
async fn scan(state: &Arc<AppState>, bus: &Arc<EventBus>, p: PathBuf) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let r = scan_paths_for_change_for_test(state, bus, vec![p], tx).await;
    println!("scan ok: {:?} changed files: {:?}", r.is_ok(), rx.await.ok().flatten().map(|v| v.len()));
}
async fn setup() -> (tempfile::TempDir, PathBuf, Arc<AppState>, Arc<EventBus>) {
    let package = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(package.path()).unwrap();
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"lamps\"\nversion = \"0.1.0\"\nedition = \"2021\"\n").unwrap();
    std::fs::create_dir(root.join("src")).unwrap();
    let lib = root.join("src/lib.rs");
    std::fs::write(&lib, LIB).unwrap();
    let state = build_state();
    let bus = Arc::new(EventBus::new(EventBusCaps::default()));
    index_workspace(&state, &bus, Some(IndexTargetDir::new(root)), true).await;
    (package, lib, state, bus)
}
async fn edit_second(state: &Arc<AppState>, lib: &PathBuf) {
    let request = ApplyCodeEditRequest { confidence: None, edits: vec![Edit::Canonical {
        file: lib.display().to_string(), canon: "crate::second".into(),
        node_type: NodeType::Function, code: "pub fn second() -> u8 { 22 }".into() }] };
    match resolve_code_edit_request(state, &request).await {
        Err(e) => println!("resolve refused: {e:?}"),
        Ok(edits) => {
            let text = std::fs::read_to_string(lib).unwrap();
            println!("bytes the edit would replace: {:?}", &text[edits[0].start_byte..edits[0].end_byte]);
            let res = state.io_handle.write_snippets_batch(edits).await.unwrap();
            println!("write ok: {:?}", res.iter().map(|r| r.is_ok()).collect::<Vec<_>>());
            for r in &res { if let Err(e) = r { println!("write error: {e}"); } }
        }
    }
    println!("--- file now\n{}---", std::fs::read_to_string(lib).unwrap());
}
#[tokio::main]
async fn main() {
    let (_a, lib, state, bus) = setup().await;
    let first = ids(&state.db);
    let (_b, _, other, _) = setup().await;
    println!("same source, other folder, ids that differ: {:?}", diff(&first, &ids(&other.db)));

    println!("\n== control: edit with the file as indexed");
    let (_c, lib_c, state_c, _) = setup().await;
    edit_second(&state_c, &lib_c).await;

    println!("\n== a plain comment is added on top, then a rescan, then the same edit");
    std::fs::write(&lib, format!("// lines up with first ...\n{LIB}")).unwrap();
    scan(&state, &bus, lib.clone()).await;
    let nodes = state.db.raw_query("?[id] := *function{ id, name: 'second' @ 'NOW' }").unwrap();
    let id = to_uuid(&nodes.rows[0][0]).unwrap();
    let data = state.db.get_snippet_nodes_ordered(vec![id]).unwrap();
    let got = state.io_handle.get_snippets_batch(data).await.unwrap();
    println!("snippet read for `second`: {got:?}");
    edit_second(&state, &lib).await;

    println!("\n== a real item is added on top, then a rescan");
    let (_d, lib_d, state_d, bus_d) = setup().await;
    let before = ids(&state_d.db);
    std::fs::write(&lib_d, format!("pub fn zero() {{}}\n{LIB}")).unwrap();
    scan(&state_d, &bus_d, lib_d.clone()).await;
    println!("ids that changed: {:?}", diff(&before, &ids(&state_d.db)));
}
