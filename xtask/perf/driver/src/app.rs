//! The actions of a user, through the functions that the app calls. The only file that uses ploke.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cozo::ScriptMutability;
use ploke_core::{ArcStr, RetrievalScope};
use ploke_db::Database;
use ploke_db::bm25_index::bm25_service;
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
use ploke_tui::tools::{Ctx, Tool, ToolResult};
use ploke_tui::{AppEvent, EventPriority};
use tokio::sync::broadcast::error::TryRecvError;
use tokio::sync::broadcast::{self, Receiver};
use tokio::sync::{Mutex, RwLock, oneshot};
use uuid::Uuid;

use crate::Item;

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("{doing}: {message}")]
    Ploke {
        doing: &'static str,
        message: String,
    },
    #[error("the app reported: {0}")]
    Reported(String),
    #[error("indexing ended as {0:?}")]
    Unfinished(Option<IndexStatus>),
    #[error("the scan found {found:?}, but {edited:?} were edited")]
    Scan {
        edited: Vec<PathBuf>,
        found: Option<Vec<PathBuf>>,
    },
    #[error("the scan sent {0} `ReIndex` events, not one")]
    ReIndex(usize),
    #[error("search for {word} found {found:?}, not {wanted}")]
    Search {
        word: String,
        wanted: String,
        found: Vec<String>,
    },
    #[error("the answer to {question} does not hold {word}: {answer}")]
    Answer {
        question: &'static str,
        word: String,
        answer: String,
    },
}

pub struct App {
    state: Arc<AppState>,
    event_bus: Arc<EventBus>,
    folder: PathBuf,
}

impl App {
    /// The services as the app wires them, with an empty database and made-up embeddings.
    /// Without `search_index`, indexing ends when the crate is stored.
    pub fn new(folder: &Path, search_index: bool) -> Result<Self, AppError> {
        let db = Arc::new(Database::init_with_schema().map_err(during("creating the database"))?);
        let embedder = Arc::new(EmbeddingRuntime::from_shared_set(
            Arc::clone(&db.active_embedding_set),
            EmbeddingProcessor::new_mock(),
        ));
        let io_handle = IoManagerHandle::new();
        let bm25 =
            bm25_service::start(Arc::clone(&db), 0.0).map_err(during("starting keyword search"))?;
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
        .map_err(during("starting search"))?;
        let state = AppState {
            chat: ChatState::new(ChatHistory::new()),
            config: ConfigState::new(RuntimeConfig::default()),
            system: SystemState::default(),
            indexing_state: RwLock::new(None),
            indexer_task: search_index.then(|| Arc::new(indexer_task)),
            indexing_control: Arc::new(Mutex::new(None)),
            db,
            embedder,
            io_handle,
            proposals: RwLock::new(HashMap::new()),
            create_proposals: RwLock::new(HashMap::new()),
            rag: Some(Arc::new(rag)),
            budget: TokenBudget::default(),
        };
        Ok(Self {
            state: Arc::new(state),
            event_bus: Arc::new(EventBus::new(EventBusCaps::default())),
            folder: folder.to_path_buf(),
        })
    }

    /// Indexes the package or workspace for the first time.
    pub async fn index(&self) -> Result<(), AppError> {
        let target = Some(IndexTargetDir::new(self.folder.clone()));
        let reports = Reports::subscribe(&self.event_bus);
        index_workspace(&self.state, &self.event_bus, target, true).await;
        match self.state.indexer_task {
            Some(_) => reports.expect_completed(),
            None => reports.expect_none(),
        }
    }

    /// Finds what changed in `edited`, and returns what to index again.
    pub async fn rescan(&self, edited: &[PathBuf]) -> Result<IndexTarget, AppError> {
        let reports = Reports::subscribe(&self.event_bus);
        let mut events = self.event_bus.subscribe(EventPriority::Realtime);
        let (sender, receiver) = oneshot::channel();
        let paths = edited.to_vec();
        scan_paths_for_change_for_test(&self.state, &self.event_bus, paths, sender)
            .await
            .map_err(during("scanning"))?;
        let mut found = receiver.await.map_err(during("scanning"))?;
        reports.expect_none()?;
        let mut edited = edited.to_vec();
        edited.sort_unstable();
        found.iter_mut().for_each(|files| files.sort_unstable());
        if found.as_ref() != Some(&edited) {
            return Err(AppError::Scan { edited, found });
        }
        let mut targets = Vec::new();
        for event in received(&mut events)? {
            if let AppEvent::System(SystemEvent::ReIndex { target }) = event {
                targets.push(target);
            }
        }
        match <[IndexTarget; 1]>::try_from(targets) {
            Ok([target]) => Ok(target),
            Err(targets) => Err(AppError::ReIndex(targets.len())),
        }
    }

    /// Makes search current again, as the app does on a `ReIndex` event.
    pub async fn refresh(&self, target: IndexTarget) -> Result<(), AppError> {
        let reports = Reports::subscribe(&self.event_bus);
        index_target(&self.state, &self.event_bus, Some(target), false).await;
        reports.expect_completed()
    }

    /// Fails unless keyword search for `word` finds the item `wanted` and nothing else.
    pub async fn expect_hit(&self, word: &str, wanted: &str) -> Result<(), AppError> {
        let rag = self.state.rag.as_ref().expect("set in `new`");
        let hits = rag
            .search_bm25_strict(word, 10, RetrievalScope::LoadedWorkspace)
            .await
            .map_err(during("searching"))?;
        let ids = hits.into_iter().map(|(id, _)| id).collect();
        let nodes = self.state.db.get_snippet_nodes_ordered(ids);
        let nodes = nodes.map_err(during("reading the found items"))?;
        let found: Vec<String> = nodes.into_iter().map(|node| node.name).collect();
        if found != [wanted] {
            return Err(AppError::Search {
                word: word.to_string(),
                wanted: wanted.to_string(),
                found,
            });
        }
        Ok(())
    }

    /// Looks an item up, as the model does. Its code must hold `word`.
    pub async fn lookup(&self, item: &Item, word: &str) -> Result<String, AppError> {
        let params = LookupParams {
            item_name: Cow::from(&item.name),
            file_path: item.file.to_string_lossy(),
            node_kind: Cow::from(&item.kind),
            module_path: Cow::from(&item.module),
        };
        let answer = CodeItemLookup::execute(params, self.context()).await;
        holds("the lookup", word, answer.map_err(during("looking up"))?)
    }

    /// Asks for the edges and the neighbours of an item. Its code must hold `word`.
    pub async fn edges(&self, item: &Item, word: &str) -> Result<String, AppError> {
        let params = EdgesParams {
            item_name: Cow::from(&item.name),
            file_path: item.file.to_string_lossy(),
            node_kind: Cow::from(&item.kind),
            module_path: Cow::from(&item.module),
        };
        let answer = CodeItemEdges::execute(params, self.context()).await;
        holds("the edges", word, answer.map_err(during("reading edges"))?)
    }

    /// Searches for code, by words and by embeddings. Something must be found.
    pub async fn search(&self, term: &str) -> Result<String, AppError> {
        let params = RequestCodeContextParams {
            token_budget_per_result: None,
            token_budget_total: None,
            search_term: Some(Cow::from(term)),
        };
        let answer = RequestCodeContextGat::execute(params, self.context()).await;
        holds(
            "the search",
            "\"snippet\":",
            answer.map_err(during("searching"))?,
        )
    }

    fn context(&self) -> Ctx {
        Ctx {
            state: Arc::clone(&self.state),
            event_bus: Arc::clone(&self.event_bus),
            request_id: Uuid::nil(),
            parent_id: Uuid::nil(),
            call_id: ArcStr::from("perf"),
        }
    }

    /// The rows of each table, retracted ones included. Indices are left out.
    pub fn table_sizes(&self) -> Result<BTreeMap<String, u64>, AppError> {
        let doing = "counting the stored rows";
        let list = self
            .state
            .db
            .run_script("::relations", BTreeMap::new(), ScriptMutability::Immutable)
            .map_err(during(doing))?;
        let names = list.rows.iter().filter_map(|row| row[0].get_str());
        let tables = names.filter(|name| !name.contains(':'));
        let rows = self.state.db.export_relations(tables);
        let rows = rows.map_err(during(doing))?;
        Ok(rows
            .into_iter()
            .map(|(name, table)| (name, table.rows.len() as u64))
            .collect())
    }
}

fn holds(question: &'static str, word: &str, answer: ToolResult) -> Result<String, AppError> {
    let answer = answer.content;
    if answer.contains(word) {
        return Ok(answer);
    }
    let word = word.to_string();
    Err(AppError::Answer {
        question,
        word,
        answer,
    })
}

/// The app's handlers return nothing on a failure. They report it on the event bus.
struct Reports {
    progress: Receiver<ploke_embed::indexer::IndexingStatus>,
    events: Receiver<AppEvent>,
}

impl Reports {
    fn subscribe(event_bus: &EventBus) -> Self {
        Self {
            progress: event_bus.index_subscriber(),
            events: event_bus.subscribe(EventPriority::Background),
        }
    }

    fn expect_none(mut self) -> Result<(), AppError> {
        for event in received(&mut self.events)? {
            if let AppEvent::Error(error) = event {
                return Err(AppError::Reported(error.message));
            }
        }
        Ok(())
    }

    fn expect_completed(mut self) -> Result<(), AppError> {
        let last = received(&mut self.progress)?.pop();
        self.expect_none()?;
        match last.map(|progress| progress.status) {
            Some(IndexStatus::Completed) => Ok(()),
            other => Err(AppError::Unfinished(other)),
        }
    }
}

/// The events sent so far. Fails if some were dropped because there were too many.
fn received<T: Clone>(events: &mut broadcast::Receiver<T>) -> Result<Vec<T>, AppError> {
    let mut all = Vec::new();
    loop {
        match events.try_recv() {
            Ok(event) => all.push(event),
            Err(TryRecvError::Empty) => return Ok(all),
            Err(error) => return Err(during("reading the event bus")(error)),
        }
    }
}

fn during<E: std::fmt::Display>(doing: &'static str) -> impl Fn(E) -> AppError {
    move |error| AppError::Ploke {
        doing,
        message: error.to_string(),
    }
}
