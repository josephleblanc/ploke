//! What search finds once a package has been indexed, with the services wired as the app wires them.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use ploke_core::{CrateId, RetrievalScope};
use ploke_db::bm25_index::bm25_service;
use ploke_db::{Database, to_uuid};
use ploke_embed::cancel_token::CancellationToken;
use ploke_embed::indexer::{EmbeddingProcessor, IndexerTask};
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
use tokio::sync::{Mutex, RwLock};
use uuid::Uuid;

const SOURCE: &str = r#"
pub struct Lamp;

impl Lamp {
    pub fn glow(&self) -> &'static str {
        "tungsten"
    }
}

pub fn plain() -> &'static str {
    "zanzibar"
}
"#;

struct Indexed {
    state: Arc<AppState>,
    event_bus: Arc<EventBus>,
    source_file: PathBuf,
    package: tempfile::TempDir,
}

impl Indexed {
    async fn new() -> Self {
        let package = tempfile::tempdir().expect("temp package");
        let root = std::fs::canonicalize(package.path()).expect("canonical root");
        let manifest = "[package]\nname = \"lamps\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
        std::fs::write(root.join("Cargo.toml"), manifest).expect("write manifest");
        std::fs::create_dir(root.join("src")).expect("create src");
        let source_file = root.join("src/lib.rs");
        std::fs::write(&source_file, SOURCE).expect("write source");

        let indexed = Self {
            state: build_state(),
            event_bus: Arc::new(EventBus::new(EventBusCaps::default())),
            source_file,
            package,
        };
        indexed.index(true).await;
        indexed
    }

    async fn index(&self, needs_parse: bool) {
        let root = std::fs::canonicalize(self.package.path()).expect("canonical root");
        let target = Some(IndexTargetDir::new(root));
        index_workspace(&self.state, &self.event_bus, target, needs_parse).await;
    }

    /// The names of the items keyword search returns, without falling back to dense search.
    async fn keyword_hits(&self, query: &str, scope: RetrievalScope) -> Vec<String> {
        let rag = self.state.rag.as_ref().expect("rag service");
        let hits = rag
            .search_bm25_strict(query, 10, scope)
            .await
            .expect("keyword search");
        let ids = hits.into_iter().map(|(id, _)| id).collect();
        let nodes = self.state.db.get_snippet_nodes_ordered(ids).expect("nodes");
        nodes.into_iter().map(|node| node.name).collect()
    }

    fn has_embedding(&self, relation: &str, name: &str) -> bool {
        let set = self.state.db.with_active_set(|set| set.clone()).unwrap();
        let script = format!(
            r#"?[id] := *{relation} {{ id, name: "{name}" @ 'NOW' }}, *{} {{ node_id: id @ 'NOW' }}"#,
            set.rel_name
        );
        !self.state.db.raw_query(&script).unwrap().rows.is_empty()
    }

    fn crate_scope(&self) -> RetrievalScope {
        let script = "?[namespace] := *crate_context { namespace @ 'NOW' }";
        let rows = self.state.db.raw_query(script).expect("crate").rows;
        let namespace: Uuid = to_uuid(&rows[0][0]).expect("namespace");
        RetrievalScope::SpecificCrate(CrateId::new(namespace))
    }
}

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

#[tokio::test]
async fn methods_are_embedded() {
    let indexed = Indexed::new().await;
    assert!(indexed.has_embedding("function", "plain"));
    assert!(indexed.has_embedding("method", "glow"));
}

#[tokio::test]
async fn keyword_search_finds_words_in_code() {
    let indexed = Indexed::new().await;
    let everywhere = RetrievalScope::LoadedWorkspace;
    assert_eq!(
        indexed.keyword_hits("zanzibar", everywhere).await,
        ["plain"]
    );
    assert_eq!(indexed.keyword_hits("tungsten", everywhere).await, ["glow"]);
}

#[tokio::test]
async fn keyword_search_finds_code_in_one_crate() {
    let indexed = Indexed::new().await;
    let hits = indexed
        .keyword_hits("zanzibar", indexed.crate_scope())
        .await;
    assert_eq!(hits, ["plain"]);
}

#[tokio::test]
async fn edited_code_is_embedded_and_found_again() {
    let indexed = Indexed::new().await;
    let edited = SOURCE
        .replace("zanzibar", "madagascar")
        .replace("tungsten", "neon");
    std::fs::write(&indexed.source_file, edited).expect("edit source");
    let (scan_tx, scan_rx) = tokio::sync::oneshot::channel();
    let paths = vec![indexed.source_file.clone()];
    scan_paths_for_change_for_test(&indexed.state, &indexed.event_bus, paths, scan_tx)
        .await
        .expect("scan");
    scan_rx.await.expect("scan result").expect("a changed file");
    assert!(!indexed.has_embedding("function", "plain"));

    indexed.index(false).await;

    assert!(indexed.has_embedding("function", "plain"));
    assert!(indexed.has_embedding("method", "glow"));
    let everywhere = RetrievalScope::LoadedWorkspace;
    assert_eq!(
        indexed.keyword_hits("madagascar", everywhere).await,
        ["plain"]
    );
    assert_eq!(indexed.keyword_hits("neon", everywhere).await, ["glow"]);
    let stale = indexed.keyword_hits("zanzibar", everywhere).await;
    assert!(stale.is_empty(), "{stale:?}");
}
