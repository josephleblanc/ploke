#![allow(dead_code)]

use lazy_static::lazy_static;
use std::sync::Arc;
use tokio::sync::{Mutex, RwLock, mpsc, watch};

use crate::{
    AppEvent, EventBus, EventBusCaps, EventPriority,
    app::App,
    app_state::{self, AppState, ChatState, ConfigState, StateCommand, SystemState, state_manager},
    chat_history::ChatHistory,
    default_model,
    file_man::FileManager,
    llm::manager::{CancelChatToken, llm_manager},
    observability, run_event_bus,
    user_config::{OPENROUTER_URL, UserConfig, openrouter_url},
};
use ploke_db::bm25_index;
use ploke_embed::{cancel_token::CancellationToken, indexer::IndexerTask};
use ploke_rag::{RagConfig, RagService, TokenBudget};
use ploke_test_utils::{FIXTURE_NODES_CANONICAL, fresh_backup_fixture_db};

#[cfg(feature = "test_harness")]
lazy_static! {
    /// Local one-time canonical fixture DB for TEST_APP.
    ///
    /// This stays registry-backed, but it is intentionally not sourced from the shared immutable
    /// fixture cache because TEST_APP wires the database into mutable runtime services.
    static ref TEST_APP_DB: Arc<ploke_db::Database> = Arc::new(
        fresh_backup_fixture_db(&FIXTURE_NODES_CANONICAL)
            .expect("load fixture_nodes_canonical fresh test db")
    );

    /// A globally accessible App instance for tests, wrapped in Arc<Mutex<...>>.
    pub static ref TEST_APP: Arc<Mutex<App>> = {
        // Build a realistic App instance without spawning UI/event loops.
        // Keep this synchronous for ergonomic use in tests.
        let config = UserConfig::default();
        // Registry defaults are already represented by `Default` impls in llm; API keys are
        // resolved by routers at call time from env in tests.

        // Convert to runtime configuration
        let runtime_cfg: app_state::core::RuntimeConfig = config.clone().into();
        let tool_verbosity = runtime_cfg.tool_verbosity;

        // Load a harness-local canonical fixture DB through the registry-backed helper.
        let db_handle = Arc::clone(&TEST_APP_DB);

        // Embedder (from config) and shared runtime
        let processor = config
            .load_embedding_processor()
            .expect("load embedding processor");
        let embedding_runtime = Arc::new(ploke_embed::runtime::EmbeddingRuntime::from_shared_set(
            Arc::clone(&db_handle.active_embedding_set),
            processor,
        ));

        // IO manager
        let io_handle = ploke_io::IoManagerHandle::new();

        // Event bus for the app
        let event_bus = Arc::new(EventBus::new(EventBusCaps::default()));

        // BM25 service (used by indexer/RAG)
        let bm25_cmd = bm25_index::bm25_service::start(Arc::clone(&db_handle), 0.0)
            .expect("start bm25 service");

        // Indexer task
        let (index_cancellation_token, index_cancel_handle) = CancellationToken::new();
        let indexer_task = IndexerTask::new(
            db_handle.clone(),
            io_handle.clone(),
            Arc::clone(&embedding_runtime),
            index_cancellation_token,
            index_cancel_handle,
            None,
        )
        .with_bm25_tx(bm25_cmd.clone());
        let indexer_task = Arc::new(indexer_task);

        // RAG service (optional)
        let rag = match RagService::new_full(
            db_handle.clone(),
            Arc::clone(&embedding_runtime),
            io_handle.clone(),
            RagConfig::default(),
            bm25_cmd,
        ) {
            Ok(svc) => Some(Arc::new(svc)),
            Err(_e) => None,
        };

        // Shared app state
        let state = Arc::new(AppState {
            chat: ChatState::new(ChatHistory::new()),
            config: ConfigState::new(runtime_cfg),
            system: SystemState::default(),
            indexing_state: RwLock::new(None),
            indexer_task: Some(Arc::clone(&indexer_task)),
            indexing_control: Arc::new(Mutex::new(None)),
            db: db_handle,
            embedder: Arc::clone(&embedding_runtime),
            io_handle: io_handle.clone(),
            proposals: RwLock::new(std::collections::HashMap::new()),
            create_proposals: RwLock::new(std::collections::HashMap::new()),
            rag,
            budget: TokenBudget::default(),
        });

        let (rag_event_tx, rag_event_rx) = mpsc::channel(10);
        // Create command channel with backpressure
        let (cmd_tx, cmd_rx) = mpsc::channel::<StateCommand>(1024);

        let (cancellation_token, cancel_handle) = CancellationToken::new();
        let (filemgr_tx, filemgr_rx) = mpsc::channel::<AppEvent>(256);
        // Get pwd from current directory for FileManager
        let pwd = std::env::current_dir().expect("current dir");
        let file_manager = FileManager::new(
            io_handle.clone(),
            event_bus.subscribe(EventPriority::Background),
            event_bus.background_tx.clone(),
            rag_event_tx.clone(),
            event_bus.realtime_tx.clone(),
            pwd,
        );

        tokio::spawn(file_manager.run());

        tokio::spawn(state_manager(
            state.clone(),
            cmd_rx,
            event_bus.clone(),
            rag_event_tx,
        ));

        // Build the App
        // Spawn subsystems with backpressure-aware command sender
        let command_style = config.command_style;
        let (cancel_tx, cancel_rx) = watch::channel(CancelChatToken::KeepOpen);
        tokio::spawn(llm_manager(
            event_bus.subscribe(EventPriority::Realtime),
            event_bus.subscribe(EventPriority::Background),
            state.clone(),
            cmd_tx.clone(), // Clone for each subsystem
            event_bus.clone(),
            cancel_rx,
        ));
        tokio::spawn(run_event_bus(Arc::clone(&event_bus)));
        tokio::spawn(observability::run_observability(
            event_bus.clone(),
            state.clone(),
        ));
        let pwd = std::env::current_dir().expect("current dir");
        let app = App::new(
            command_style,
            state,
            cmd_tx,
            &event_bus,
            default_model(),
            tool_verbosity,
            cancel_tx,
            pwd,
        );

        Arc::new(Mutex::new(app))
    };
}

/// Convenience accessor for the global test App.
#[cfg(feature = "test_harness")]
pub fn app() -> &'static Arc<Mutex<App>> {
    &TEST_APP
}

/// Accessor for the shared AppState used by TEST_APP.
/// This provides a clone of the Arc<AppState> so integration tests can stage
/// proposals or inspect state efficiently without recreating the app.
#[cfg(feature = "test_harness")]
pub async fn get_state() -> Arc<AppState> {
    let app = TEST_APP.lock().await;
    app.test_get_state()
}

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
pub fn default_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    let referer = HeaderName::from_static("http-referer");
    let x_title = HeaderName::from_static("x-title");
    headers.insert(
        referer,
        HeaderValue::from_static("https://github.com/ploke-ai/ploke"),
    );
    headers.insert(x_title, HeaderValue::from_static("Ploke TUI E2E Tests"));
    headers
}

pub struct OpenRouterEnv {
    pub key: String,
    pub base_url: reqwest::Url,
}
impl OpenRouterEnv {
    pub fn new(key: String, base_url: reqwest::Url) -> Self {
        Self { key, base_url }
    }
}

pub fn openrouter_env() -> Option<OpenRouterEnv> {
    // Try current process env first; if missing, load from .env as a fallback
    let key_opt = std::env::var("OPENROUTER_API_KEY").ok();
    let key = match key_opt {
        Some(k) if !k.trim().is_empty() => k,
        _ => {
            let _ = dotenvy::dotenv();
            let k = std::env::var("OPENROUTER_API_KEY").ok()?;
            if k.trim().is_empty() {
                return None;
            }
            k
        }
    };
    Some(OpenRouterEnv::new(key, openrouter_url()))
}

// Re-export AppHarness for integration tests in tests/ directory
#[cfg(feature = "test_harness")]
pub use crate::test_utils::new_test_harness::AppHarness;
