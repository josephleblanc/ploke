// Scratch probe for F61, F63 and F66. Copy into crates/ploke-tui/examples/ to build, and remove it afterwards.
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

fn show(db: &Database, label: &str) {
    println!("\n== {label}");
    for rel in ["function","method","const","impl"] {
        let q = if rel == "impl" { "?[count(id)] := *impl{ id @ 'NOW' }".to_string() } else { format!("?[name, id] := *{rel}{{ id, name @ 'NOW' }}") };
        let rows = db.raw_query(&q).unwrap().rows;
        let mut v: Vec<String> = rows.iter().map(|r| r[0].get_str().map(|s| s.to_string()).unwrap_or(format!("{:?}", r[0]))).collect(); v.sort();
        println!("{rel:9} {v:?}");
    }
}
#[tokio::main]
async fn main() {
    let src = "pub struct Lamp;\nimpl Lamp { pub const W: u8 = 1; pub fn glow(&self) {} }\npub fn gone() {}\n";
    let package = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(package.path()).unwrap();
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"lamps\"\nversion = \"0.1.0\"\nedition = \"2021\"\n").unwrap();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(root.join("src/lib.rs"), src).unwrap();
    let state = build_state();
    let bus = Arc::new(EventBus::new(EventBusCaps::default()));
    index_workspace(&state, &bus, Some(IndexTargetDir::new(root.clone())), true).await;
    show(&state.db, "first index");
    std::fs::write(root.join("src/added.rs"), "pub fn added_fn() {}\n").unwrap();
    std::fs::write(root.join("src/lib.rs"), "pub mod added;\npub struct Lamp;\nimpl Lamp { pub const W: u8 = 1; pub fn glow(&self) {} }\n").unwrap();
    index_workspace(&state, &bus, Some(IndexTargetDir::new(root.clone())), true).await;
    show(&state.db, "file added, `gone` deleted, impl moved down; then a full index, no scan");
    let hist = state.db.raw_query("?[name, ts, assert] := *method{ name, at }, ts = to_int(at), assert = to_bool(at) :order ts").unwrap().rows;
    println!("history of glow: {:?}", hist.iter().map(|r| r[2].get_bool()).collect::<Vec<_>>());
}
