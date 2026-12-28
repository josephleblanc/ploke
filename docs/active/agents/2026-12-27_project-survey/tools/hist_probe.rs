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

const LIB: &str = r#"
pub struct Lamp;
pub trait Shape { const SIDES: usize; const DEF: usize = 3; type Required; type Bounded: Clone; fn area(&self); }
impl Lamp { pub const WATTS: u32 = 60; pub fn glow(&self) {} }
impl Shape for Lamp { const SIDES: usize = 4; type Required = u8; type Bounded = u8; fn area(&self) {} }
pub const FREE: u8 = 1;
pub type Alias = u8;
macro_rules! mac { () => {} }
const _: () = { fn hidden_in_const() {} };
pub mod inner { pub const DEEP: u8 = 2; pub struct S2; impl S2 { pub const ASSOC2: u8 = 2; } }
pub mod other;
pub mod doomed;
"#;
const OTHER: &str = "pub struct O; impl O { pub const OC: u8 = 1; }\npub fn other_fn() {}\nmacro_rules! other_mac { () => {} }\n";
const DOOMED: &str = "pub fn doomed_fn() {}\n";

fn dump(db: &Database, label: &str) {
    println!("\n== {label}");
    // Every version ever written, oldest first. No `@ 'NOW'` here on purpose.
    for (rel, name) in [("const","WATTS"),("const","DEF"),("const","FREE"),("type_alias","Required"),("method","glow"),("function","doomed_fn"),("function","added_fn")] {
        let q = format!("?[ts, assert, id, span] := *{rel}{{ id, name, span, at }}, name = '{name}', ts = to_int(at), assert = to_bool(at) :order ts");
        let rows = match db.raw_query(&q) { Ok(r) => r.rows, Err(e) => { println!("{rel} {name}: {e}"); continue } };
        let now = db.raw_query(&format!("?[id] := *{rel}{{ id, name: '{name}' @ 'NOW' }}")).unwrap().rows.len();
        let t0 = rows.first().map(|r| r[0].get_int().unwrap()).unwrap_or(0);
        let hist: Vec<String> = rows.iter().map(|r| { let id = format!("{:?}", r[2]); let id: String = id.chars().filter(|c| c.is_ascii_hexdigit()).collect(); format!("{}+{}us#{}", if r[1].get_bool().unwrap() {"ASSERT"} else {"RETRACT"}, r[0].get_int().unwrap()-t0, &id[id.len()-4..]) }).collect();
        println!("{:22} live now: {now}  history: {hist:?}", format!("{rel} {name}"));
    }
}

fn ids(db: &Database) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    for rel in ["function","method","const","struct","trait","macro"] {
        for r in db.raw_query(&format!("?[name, id] := *{rel}{{ id, name @ 'NOW' }}")).unwrap().rows {
            out.insert(format!("{rel} {}", r[0].get_str().unwrap()), format!("{:?}", r[1]));
        }
    }
    out
}

async fn scan(state: &Arc<AppState>, bus: &Arc<EventBus>, p: PathBuf) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let r = scan_paths_for_change_for_test(state, bus, vec![p], tx).await;
    println!("scan: {:?} changed: {:?}", r.is_ok(), rx.await.ok().flatten().map(|v| v.len()));
}

#[tokio::main]
async fn main() {
    let package = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(package.path()).unwrap();
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"lamps\"\nversion = \"0.1.0\"\nedition = \"2021\"\n").unwrap();
    std::fs::create_dir(root.join("src")).unwrap();
    let lib = root.join("src/lib.rs");
    std::fs::write(&lib, LIB).unwrap();
    std::fs::write(root.join("src/other.rs"), OTHER).unwrap();
    std::fs::write(root.join("src/doomed.rs"), DOOMED).unwrap();
    let state = build_state();
    let bus = Arc::new(EventBus::new(EventBusCaps::default()));
    index_workspace(&state, &bus, Some(IndexTargetDir::new(root.clone())), true).await;
    dump(&state.db, "after first index");
    let before = ids(&state.db);

    std::fs::write(&lib, format!("// a comment\n{LIB}")).unwrap();
    scan(&state, &bus, lib.clone()).await;
    dump(&state.db, "after adding one comment to lib.rs and rescanning");
    let after = ids(&state.db);
    let changed: Vec<_> = before.iter().filter(|(k, v)| after.get(*k).is_some_and(|w| w != *v)).map(|(k, _)| k).collect();
    println!("ids that changed: {changed:?}");

    std::fs::write(root.join("src/added.rs"), "pub fn added_fn() {}\n").unwrap();
    std::fs::write(&lib, format!("// b\n{LIB}pub mod added;\n")).unwrap();
    scan(&state, &bus, lib.clone()).await;
    dump(&state.db, "after adding src/added.rs with its mod line");

    std::fs::remove_file(root.join("src/doomed.rs")).unwrap();
    std::fs::write(&lib, format!("// c\n{}", LIB.replace("pub mod doomed;\n", ""))).unwrap();
    scan(&state, &bus, lib.clone()).await;
    dump(&state.db, "after deleting src/doomed.rs with its mod line");

    index_workspace(&state, &bus, Some(IndexTargetDir::new(root.clone())), true).await;
    dump(&state.db, "after a full re-index (parse again)");
}
