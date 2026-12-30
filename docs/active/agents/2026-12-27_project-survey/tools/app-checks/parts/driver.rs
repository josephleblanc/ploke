use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use cozo::DataValue;
use ploke_core::{ArcStr, RetrievalScope};
use ploke_db::Database;
use ploke_db::multi_embedding::db_ext::EmbeddingExt as _;
use ploke_db::bm25_index::bm25_service;
use ploke_embed::cancel_token::CancellationToken;
use ploke_embed::indexer::{EmbeddingProcessor, IndexerTask};
use ploke_embed::runtime::EmbeddingRuntime;
use ploke_io::IoManagerHandle;
use ploke_rag::{RagConfig, RagService, TokenBudget};
use ploke_tui::app::App;
use ploke_tui::app_state::{
    AppState, ChatState, ConfigState, RuntimeConfig, StateCommand, SystemState, state_manager,
};
use ploke_tui::chat_history::ChatHistory;
use ploke_tui::event_bus::{EventBus, EventBusCaps, run_event_bus};
use ploke_tui::tools::code_item_lookup::CodeItemLookup;
use ploke_tui::tools::get_code_edges::CodeItemEdges;
use ploke_tui::tools::request_code_context::RequestCodeContextGat;
use ploke_tui::tools::{Ctx, Tool, ToolVerbosity};
use ploke_tui::user_config::CommandStyle;
use ploke_tui::{CancelChatToken, RagEvent, set_global_event_bus};
use tokio::sync::{Mutex, RwLock, mpsc, oneshot, watch};
use uuid::Uuid;

/// A config folder of its own for the whole process, so that the user's is never touched.
pub fn config_folder() -> &'static Path {
    static FOLDER: OnceLock<tempfile::TempDir> = OnceLock::new();
    FOLDER
        .get_or_init(|| {
            let folder = tempfile::tempdir().expect("config folder");
            for (name, sub) in [
                ("XDG_CONFIG_HOME", "config"),
                ("XDG_DATA_HOME", "data"),
                ("XDG_CACHE_HOME", "cache"),
                ("XDG_STATE_HOME", "state"),
            ] {
                let path = folder.path().join(sub);
                std::fs::create_dir_all(&path).unwrap();
                unsafe { std::env::set_var(name, path) };
            }
            let registry = folder.path().join("config/ploke/workspaces.toml");
            unsafe {
                std::env::set_var("PLOKE_WORKSPACE_REGISTRY_PATH", registry);
                std::env::remove_var("OPENROUTER_API_KEY");
            }
            folder
        })
        .path()
}

pub fn registry_text() -> String {
    std::fs::read_to_string(config_folder().join("config/ploke/workspaces.toml"))
        .unwrap_or_default()
}

/// One line of the result: `RESULT | id | verdict | what was seen`.
pub fn say(id: &str, right: bool, seen: impl AsRef<str>) {
    let verdict = if right { "ok" } else { "WRONG" };
    println!("RESULT | {id} | {verdict} | {}", seen.as_ref().replace('\n', " // "));
}

pub fn note(id: &str, seen: impl AsRef<str>) {
    println!("NOTE   | {id} | {}", seen.as_ref().replace('\n', " // "));
}

/// A folder with these files, removed at the end.
pub struct Folder(pub tempfile::TempDir, pub PathBuf);

impl Folder {
    pub fn new(files: &[(&str, &str)]) -> Self {
        Self::named("ws", files)
    }

    pub fn named(name: &str, files: &[(&str, &str)]) -> Self {
        config_folder();
        let dir = tempfile::tempdir().expect("a folder");
        let root = std::fs::canonicalize(dir.path()).unwrap().join(name);
        std::fs::create_dir_all(&root).unwrap();
        let folder = Self(dir, root);
        for (file, text) in files {
            folder.write(file, text);
        }
        folder
    }

    pub fn write(&self, file: &str, text: &str) {
        let path = self.1.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    pub fn path(&self, file: &str) -> PathBuf {
        self.1.join(file)
    }
}

pub fn package(name: &str) -> String {
    format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n")
}

pub struct Session {
    pub app: App,
    pub state: Arc<AppState>,
    pub bus: Arc<EventBus>,
    pub commands: mpsc::Sender<StateCommand>,
    known: HashSet<Uuid>,
    bm25: mpsc::Sender<bm25_service::Bm25Cmd>,
    _cancel: watch::Receiver<CancelChatToken>,
    _rag_events: mpsc::Receiver<RagEvent>,
}

impl Session {
    pub async fn new(pwd: &Path) -> Self {
        Self::with_embedder(pwd, EmbeddingProcessor::new_mock()).await
    }

    /// `try_main` without a terminal, a language model and the file manager.
    pub async fn with_embedder(pwd: &Path, processor: EmbeddingProcessor) -> Self {
        config_folder();
        let runtime = Arc::new(EmbeddingRuntime::with_default_set(processor));
        let mut db = Database::init_with_schema().expect("database");
        db.setup_multi_embedding().expect("embedding tables");
        db.active_embedding_set = runtime.active_set_handle();
        let db = Arc::new(db);
        let io_handle = IoManagerHandle::new();
        let bus = Arc::new(EventBus::new(EventBusCaps::default()));
        let bm25 = bm25_service::start(Arc::clone(&db), 0.0).expect("keyword index");
        let (token, handle) = CancellationToken::new();
        let indexer = IndexerTask::new(
            Arc::clone(&db),
            io_handle.clone(),
            Arc::clone(&runtime),
            token,
            handle,
            None,
        )
        .with_bm25_tx(bm25.clone());
        let rag = RagService::new_full(
            Arc::clone(&db),
            Arc::clone(&runtime),
            io_handle.clone(),
            RagConfig::default(),
            bm25.clone(),
        )
        .expect("rag");
        let state = Arc::new(AppState {
            chat: ChatState::new(ChatHistory::new()),
            config: ConfigState::new(RuntimeConfig::default()),
            system: SystemState::default().init_pwd(pwd.to_path_buf()).await,
            indexing_state: RwLock::new(None),
            indexer_task: Some(Arc::new(indexer)),
            indexing_control: Arc::new(Mutex::new(None)),
            db,
            embedder: runtime,
            io_handle,
            proposals: RwLock::new(HashMap::new()),
            create_proposals: RwLock::new(HashMap::new()),
            rag: Some(Arc::new(rag)),
            budget: TokenBudget::default(),
        });
        let (commands, received) = mpsc::channel(1024);
        let (rag_events, _rag_events) = mpsc::channel(10);
        tokio::spawn(state_manager(
            Arc::clone(&state),
            received,
            Arc::clone(&bus),
            rag_events,
        ));
        set_global_event_bus(Arc::clone(&bus)).await;
        tokio::spawn(run_event_bus(Arc::clone(&bus)));
        tokio::spawn(ploke_tui::observability::run_observability(
            Arc::clone(&bus),
            Arc::clone(&state),
        ));
        let (cancel, _cancel) = watch::channel(CancelChatToken::KeepOpen);
        let app = App::new(
            CommandStyle::Slash,
            Arc::clone(&state),
            commands.clone(),
            &bus,
            "openai/gpt-4o".to_string(),
            ToolVerbosity::Normal,
            cancel,
            pwd.to_path_buf(),
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
        let mut session = Self {
            app,
            state,
            bus,
            commands,
            known: HashSet::new(),
            bm25,
            _cancel,
            _rag_events,
        };
        session.new_messages().await;
        session
    }

    async fn new_messages(&mut self) -> Vec<String> {
        let chat = self.state.chat.0.read().await;
        let mut new = Vec::new();
        for (id, message) in chat.messages.iter() {
            if self.known.insert(*id) {
                new.push(message.content.clone());
            }
        }
        new
    }

    /// Whether the state manager still takes commands. One that panicked does not.
    pub fn is_alive(&self) -> bool {
        !self.commands.is_closed()
    }

    /// Handles events until nothing new was shown for a while and no indexing runs.
    async fn settle(&mut self, wait_for_index: bool) -> String {
        let mut shown: Vec<String> = Vec::new();
        let mut quiet = 0;
        let mut running = false;
        let mut index_events = self.bus.index_subscriber();
        let start = std::time::Instant::now();
        loop {
            let handled = self.app.pump_pending_events().await;
            while let Ok(status) = index_events.try_recv() {
                use ploke_embed::indexer::IndexStatus as S;
                running = matches!(status.status, S::Running | S::Paused);
            }
            let new = self.new_messages().await;
            quiet = if handled == 0 && new.is_empty() { quiet + 1 } else { 0 };
            running |= new.iter().any(|text| text == "Indexing...");
            for text in &new {
                if text.starts_with("Indexing Succeeded") || text.starts_with("Indexing failed") {
                    running = false;
                }
            }
            shown.extend(new);
            let ended = shown.iter().any(|t| t.starts_with("Indexing Succeeded") || t.contains("ndexing failed") || t.starts_with("Error") || t.contains("Consider using"));
            let needed = if wait_for_index && !ended { 1200 } else if running { 600 } else { 30 };
            if quiet >= needed {
                self.barrier().await;
                self.app.pump_pending_events().await;
                self.barrier().await;
                if self.all_known().await {
                    break;
                }
                quiet = 0;
            }
            if start.elapsed() > Duration::from_secs(120) {
                shown.push("<<no end after 120 s>>".into());
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        if !self.is_alive() {
            shown.push("<<THE APP TAKES NO MORE COMMANDS: its state manager panicked>>".into());
        }
        shown.join("\n")
    }

    async fn all_known(&self) -> bool {
        let chat = self.state.chat.0.read().await;
        chat.messages.keys().all(|id| self.known.contains(id))
    }

    /// Returns when all commands sent so far were handled: the last one adds a message, which is not counted as shown.
    async fn barrier(&mut self) {
        let id = Uuid::new_v4();
        self.known.insert(id);
        let last = StateCommand::AddMessageImmediate {
            msg: "barrier".to_string(),
            kind: ploke_tui::chat_history::MessageKind::SysInfo,
            new_msg_id: id,
        };
        if self.commands.send(last).await.is_err() {
            return;
        }
        for _ in 0..12_000 {
            if self.commands.is_closed() || self.state.chat.0.read().await.messages.contains_key(&id) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        println!("NOTE   | driver | no answer in 60 s");
    }

    /// Types a command and gives everything that is shown because of it.
    pub async fn type_command(&mut self, text: &str) -> String {
        self.app.run_command_text(text).await;
        self.settle(text.starts_with("/index")).await
    }

    /// Types a command and does not wait for what it does.
    pub async fn type_only(&mut self, text: &str) {
        self.app.run_command_text(text).await;
        self.app.pump_pending_events().await;
    }

    /// What is shown until all is quiet.
    pub async fn wait_for_quiet(&mut self) -> String {
        self.settle(false).await
    }

    /// Looks for changes like `rescan`, and does not wait for what comes of it.
    pub async fn scan_only(&mut self) {
        let (scan_tx, _) = oneshot::channel();
        let _ = self.commands.send(StateCommand::ScanForChange { scan_tx }).await;
    }

    /// Types a command. If nothing at all is shown, sends `direct` as well, so that what lies behind the command can be
    /// tested. The flag says whether the typed command did it.
    pub async fn typed_or(&mut self, text: &str, direct: StateCommand) -> (bool, String) {
        let shown = self.type_command(text).await;
        // `/load crates` says that it is attempting before it sends anything.
        if !shown.is_empty() && !(shown.starts_with("Attempting to load") && !shown.contains('\n')) {
            return (true, shown);
        }
        (false, self.send(direct).await)
    }

    pub async fn send(&mut self, command: StateCommand) -> String {
        let _ = self.commands.send(command).await;
        self.settle(false).await
    }

    pub async fn save(&mut self) -> (bool, String) {
        self.typed_or("/save db", StateCommand::SaveDb).await
    }

    pub async fn status(&mut self) -> (bool, String) {
        self.typed_or("/workspace status", StateCommand::WorkspaceStatus)
            .await
    }

    pub async fn update(&mut self) -> (bool, String) {
        self.typed_or("/workspace update", StateCommand::WorkspaceUpdate)
            .await
    }

    pub async fn remove(&mut self, name: &str) -> (bool, String) {
        let direct = StateCommand::WorkspaceRemove {
            crate_ref: name.to_string(),
        };
        self.typed_or(&format!("/workspace rm {name}"), direct).await
    }

    pub async fn load_crate(&mut self, workspace: &str, name: &str) -> (bool, String) {
        let direct = StateCommand::LoadWorkspaceCrates {
            workspace_ref: workspace.to_string(),
            crate_ref: name.to_string(),
        };
        self.typed_or(&format!("/load crates {workspace} {name}"), direct)
            .await
    }

    /// What the app does before it answers a message: look for changes, and embed what changed.
    pub async fn rescan(&mut self) -> (Option<Vec<PathBuf>>, String) {
        let (scan_tx, found) = oneshot::channel();
        let _ = self
            .commands
            .send(StateCommand::ScanForChange { scan_tx })
            .await;
        let shown = self.settle(false).await;
        (found.await.ok().flatten(), shown)
    }

    pub async fn index(&mut self) -> String {
        self.type_command("/index").await
    }

    fn ctx(&self) -> Ctx {
        Ctx {
            state: Arc::clone(&self.state),
            event_bus: Arc::clone(&self.bus),
            request_id: Uuid::new_v4(),
            parent_id: Uuid::new_v4(),
            call_id: ArcStr::from("call"),
        }
    }

    pub async fn lookup(&self, kind: &str, module: &str, name: &str, file: &Path) -> Result<String, String> {
        let args = item(kind, module, name, file);
        let params = CodeItemLookup::deserialize_params(&args).map_err(|e| format!("{e:?}"))?;
        let found = CodeItemLookup::execute(params, self.ctx()).await;
        found.map(|r| r.content).map_err(|e| e.to_string())
    }

    pub async fn edges(&self, kind: &str, module: &str, name: &str, file: &Path) -> Result<String, String> {
        let args = item(kind, module, name, file);
        let params = CodeItemEdges::deserialize_params(&args).map_err(|e| format!("{e:?}"))?;
        let found = CodeItemEdges::execute(params, self.ctx()).await;
        found.map(|r| r.content).map_err(|e| e.to_string())
    }

    /// `request_code_context`, the search that the language model calls.
    pub async fn context(&self, term: &str) -> Result<serde_json::Value, String> {
        let args = serde_json::json!({"search_term": term, "token_budget_total": 60000}).to_string();
        let params =
            RequestCodeContextGat::deserialize_params(&args).map_err(|e| format!("{e:?}"))?;
        let found = RequestCodeContextGat::execute(params, self.ctx()).await;
        let found = found.map_err(|e| e.to_string())?;
        Ok(serde_json::from_str(&found.content).expect("json"))
    }

    /// The names of the items that `request_code_context` adds because their types are related, from a search service that is
    /// made now. The one of the app is made before anything is indexed, and turns related types off for good if there are none.
    pub async fn related_from_new_service(&self, term: &str) -> Result<Vec<String>, String> {
        let rag = RagService::new_full(
            Arc::clone(&self.state.db),
            Arc::clone(&self.state.embedder),
            self.state.io_handle.clone(),
            RagConfig::default(),
            self.bm25.clone(),
        )
        .map_err(|e| e.to_string())?;
        let budget = TokenBudget { max_total: 60_000, per_part_max: 2_000, ..Default::default() };
        let strategy = ploke_rag::RetrievalStrategy::default();
        let found = rag
            .get_context(term, 15, &budget, &strategy, RetrievalScope::LoadedWorkspace)
            .await
            .map_err(|e| e.to_string())?;
        let parts = found.parts.into_iter().filter(|part| part.type_context.is_some());
        let mut names: Vec<_> = parts.map(|part| part.canon_path.0).collect();
        names.sort();
        names.insert(0, format!("off: {}", rag.type_context_gap().expect("the types").is_some()));
        Ok(names)
    }

    pub async fn words(&self, query: &str) -> Vec<String> {
        let rag = self.state.rag.as_ref().unwrap();
        match rag
            .search_bm25_strict(query, 10, RetrievalScope::LoadedWorkspace)
            .await
        {
            Ok(hits) => self.names(hits),
            Err(error) => vec![format!("<<{error}>>")],
        }
    }

    pub async fn dense(&self, code: &str) -> Vec<String> {
        let rag = self.state.rag.as_ref().unwrap();
        match rag.search(code, 10, RetrievalScope::LoadedWorkspace).await {
            Ok(hits) => self.names(hits),
            Err(error) => vec![format!("<<{error}>>")],
        }
    }

    fn names(&self, hits: Vec<(Uuid, f32)>) -> Vec<String> {
        let ids: Vec<_> = hits.iter().map(|(id, _)| *id).collect();
        let items = self.state.db.get_item_texts_ordered(ids).expect("items");
        items.iter().map(|item| item.name().to_string()).collect()
    }

    pub fn rows(&self, script: &str) -> Vec<Vec<DataValue>> {
        self.state.db.raw_query(script).expect(script).rows
    }

    pub fn functions(&self) -> Vec<String> {
        let rows = self.rows("?[name, id] := *function { id, name @ 'NOW' }");
        let mut names: Vec<_> = rows
            .iter()
            .map(|row| row[0].get_str().unwrap().to_string())
            .collect();
        names.sort();
        names
    }

    /// The number of rows of each table, with those of the past.
    pub fn history(&self) -> BTreeMap<String, usize> {
        let mut found = BTreeMap::new();
        let tables = self.rows("::relations");
        let names = tables.iter().map(|row| row[0].get_str().unwrap().to_string());
        for name in names.filter(|name| !name.contains(':') && name != "conversation_turn") {
            let tables = self
                .state
                .db
                .export_relations([name.clone()].into_iter())
                .expect("rows");
            found.insert(name.clone(), tables[&name].rows.len());
        }
        found
    }

    pub fn unembedded(&self) -> usize {
        self.state.db.count_unembedded_nonfiles().expect("count")
    }

    pub async fn members(&self) -> Vec<String> {
        let roots = self.state.system.loaded_workspace_member_roots_for_test().await;
        let mut names: Vec<_> = roots
            .iter()
            .map(|root| root.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    pub async fn focus(&self) -> Option<PathBuf> {
        self.state.system.crate_focus_for_test().await
    }
}

fn item(kind: &str, module: &str, name: &str, file: &Path) -> String {
    serde_json::json!({
        "item_name": name, "file_path": file.display().to_string(),
        "node_kind": kind, "module_path": module,
    })
    .to_string()
}

/// An embedding service on this machine that refuses the requests from number `from` to before `to`.
pub struct Embeddings {
    pub url: String,
    pub requests: Arc<AtomicUsize>,
    pub refuse: Arc<(AtomicUsize, AtomicUsize)>,
    /// How long each answer takes, in milliseconds.
    pub delay: Arc<AtomicUsize>,
}

pub const DIMS: usize = 384;

impl Embeddings {
    pub async fn start() -> Self {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1/embeddings", listener.local_addr().unwrap());
        let requests = Arc::new(AtomicUsize::new(0));
        let refuse = Arc::new((AtomicUsize::new(usize::MAX), AtomicUsize::new(usize::MAX)));
        let delay = Arc::new(AtomicUsize::new(0));
        let (count, limits, wait) = (Arc::clone(&requests), Arc::clone(&refuse), Arc::clone(&delay));
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let (count, limits, wait) = (Arc::clone(&count), Arc::clone(&limits), Arc::clone(&wait));
                tokio::spawn(async move {
                    let mut data = Vec::new();
                    let mut chunk = [0u8; 65536];
                    let body = loop {
                        let read = stream.read(&mut chunk).await.unwrap_or(0);
                        if read == 0 {
                            return;
                        }
                        data.extend_from_slice(&chunk[..read]);
                        let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") else {
                            continue;
                        };
                        let head = String::from_utf8_lossy(&data[..at]).to_lowercase();
                        let length = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .and_then(|l| l.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        if data.len() >= at + 4 + length {
                            break data[at + 4..at + 4 + length].to_vec();
                        }
                    };
                    let number = count.fetch_add(1, Ordering::SeqCst);
                    let refused = (limits.0.load(Ordering::SeqCst)..limits.1.load(Ordering::SeqCst))
                        .contains(&number);
                    tokio::time::sleep(Duration::from_millis(wait.load(Ordering::SeqCst) as u64)).await;
                    let (status, reply) = if refused {
                        ("400 Bad Request", r#"{"error":{"message":"refused by the test","code":400}}"#.to_string())
                    } else {
                        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
                        let texts: Vec<String> = match &json["input"] {
                            serde_json::Value::Array(list) => list.iter().map(|t| t.as_str().unwrap().to_string()).collect(),
                            other => vec![other.as_str().unwrap().to_string()],
                        };
                        let data: Vec<_> = texts.iter().enumerate()
                            .map(|(index, text)| serde_json::json!({"index": index, "embedding": vector(text)}))
                            .collect();
                        ("200 OK", serde_json::json!({"data": data, "model": "test/model", "id": "r"}).to_string())
                    };
                    let head = format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", reply.len());
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(reply.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        Self { url, requests, refuse, delay }
    }

    /// Waits until this many more requests have come in.
    pub async fn wait_for(&self, more: usize) {
        let wanted = self.requests.load(Ordering::SeqCst) + more;
        for _ in 0..2000 {
            if self.requests.load(Ordering::SeqCst) >= wanted {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        println!("NOTE   | driver | no more requests in 10 s");
    }

    pub fn refuse(&self, from: usize, to: usize) {
        let now = self.requests.load(Ordering::SeqCst);
        self.refuse.0.store(now + from, Ordering::SeqCst);
        self.refuse.1.store(now.saturating_add(to), Ordering::SeqCst);
    }

    pub fn processor(&self, batch: usize) -> EmbeddingProcessor {
        use ploke_embed::config::OpenRouterConfig;
        use ploke_embed::indexer::EmbeddingSource;
        use ploke_embed::providers::openrouter::OpenRouterBackend;
        use ploke_llm::router_only::openrouter::embed::OpenRouterEmbedEnv;
        let config = OpenRouterConfig {
            model: "test/model".to_string(),
            dimensions: Some(DIMS),
            snippet_batch_size: batch,
            max_attempts: 1,
            ..Default::default()
        };
        let env = OpenRouterEmbedEnv::from_parts("no-key", self.url.clone());
        EmbeddingProcessor::new(EmbeddingSource::OpenRouter(
            OpenRouterBackend::new_with_env(&config, env).unwrap(),
        ))
    }
}

/// The same text has the same vector, and different texts have vectors that are far apart.
fn vector(text: &str) -> Vec<f32> {
    let mut seed = 0xcbf29ce484222325_u64;
    for byte in text.as_bytes() {
        seed = (seed ^ u64::from(*byte)).wrapping_mul(0x100000001b3);
    }
    (0..DIMS)
        .map(|_| {
            seed = seed.wrapping_mul(0x9e3779b97f4a7c15) ^ (seed >> 29);
            ((seed >> 40) as f32 / (1u32 << 24) as f32) * 2.0 - 1.0
        })
        .collect()
}
