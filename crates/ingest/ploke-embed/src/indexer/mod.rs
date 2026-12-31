#![allow(unused_mut)]
mod batch_tests;
mod unit_tests;

use crate::local::EmbeddingConfig;
#[cfg(feature = "local_models")]
use crate::local::LocalEmbedder;
use crate::providers::hugging_face::HuggingFaceBackend;
use crate::providers::openai::OpenAIBackend;
use crate::providers::openrouter::OpenRouterBackend;
use crate::runtime::EmbeddingRuntime;
use crate::{config::CozoConfig, error::truncate_string};
use cozo::{CallbackOp, DataValue, NamedRows};
use ploke_core::ItemText;
use ploke_core::embeddings::EmbeddingSet;
use ploke_core::panics::panic_text;
use ploke_db::multi_embedding::db_ext::{PendingItem, VectorOfText};
use ploke_db::{CallbackManager, Database, NodeType, TypedEmbedData, bm25_index};
use ploke_io::IoManagerHandle;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use std::vec;
use tokio::sync::{Mutex, OwnedMutexGuard};
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::time::{self, Instant};
use tracing::{field, info_span, instrument};
use uuid::Uuid;

use crate::cancel_token::CancellationHandle;
use crate::{
    cancel_token::{CancellationListener, CancellationToken},
    error::EmbedError,
};
use ploke_db::bm25_index::{CodeTokenizer, DocData, DocMeta, bm25_service};

#[derive(Debug)]
pub struct EmbeddingProcessor {
    source: EmbeddingSource,
}

#[derive(Debug)]
pub enum EmbeddingSource {
    #[cfg(feature = "local_models")]
    Local(LocalEmbedder),
    /// No model was chosen, and this build has no local one. Each request to embed something gives
    /// `EmbedError::NoLocalModels`.
    #[cfg(not(feature = "local_models"))]
    NoLocalModels,
    HuggingFace(HuggingFaceBackend),
    OpenAI(OpenAIBackend),
    OpenRouter(OpenRouterBackend),
    Cozo(CozoBackend),
}

fn count_tyemb(tyemb_vec: &[TypedEmbedData]) -> usize {
    tyemb_vec.iter().map(|items| items.len()).sum()
}

impl EmbeddingProcessor {
    pub fn new(source: EmbeddingSource) -> Self {
        Self { source }
    }

    /// A model that runs on this computer. An error if this build has none.
    #[cfg(feature = "local_models")]
    pub fn local(config: EmbeddingConfig) -> Result<Self, EmbedError> {
        Ok(Self::new(EmbeddingSource::Local(LocalEmbedder::new(
            config,
        )?)))
    }

    /// A model that runs on this computer. An error if this build has none.
    #[cfg(not(feature = "local_models"))]
    pub fn local(_: EmbeddingConfig) -> Result<Self, EmbedError> {
        Err(EmbedError::NoLocalModels)
    }

    /// For a configuration that names no model: the usual local one. In a build without local models, ploke starts all the
    /// same, and only embedding is an error.
    pub fn unnamed(config: EmbeddingConfig) -> Result<Self, EmbedError> {
        #[cfg(feature = "local_models")]
        return Self::local(config);
        #[cfg(not(feature = "local_models"))]
        return Ok(Self::new(EmbeddingSource::NoLocalModels));
    }
    /// Create a lightweight mock embedder for tests.
    /// Uses the Cozo backend placeholder with a fixed dimension.
    pub fn new_mock() -> Self {
        Self {
            source: EmbeddingSource::Cozo(CozoBackend {
                endpoint: "mock://cozo".to_string(),
                dimensions: 384,
            }),
        }
    }

    pub async fn generate_embeddings(
        &self,
        snippets: Vec<String>,
    ) -> Result<Vec<Vec<f32>>, EmbedError> {
        self.generate_embeddings_with_cancel(snippets, None).await
    }

    #[instrument(skip_all, fields(source = ?self.source, target = "embed-pipeline"))]
    pub async fn generate_embeddings_with_cancel(
        &self,
        snippets: Vec<String>,
        cancel: Option<&CancellationListener>,
    ) -> Result<Vec<Vec<f32>>, EmbedError> {
        tracing::trace!(target: "embed-pipeline", "Starting generate_embeddings with EmbeddingSource dimensions: {:#?} with {} snippets\nfirst snippet: {:?}\nlast snippet: {:?}",
            self.dimensions(),
            snippets.len(),
            snippets.first(),
            snippets.last(),
        );
        if snippets.is_empty() {
            return Ok(Vec::new());
        }

        let chunk_cap = self.snippet_batch_size();
        if snippets.len() <= chunk_cap {
            return self.dispatch_embeddings_single(snippets, cancel).await;
        }

        let mut all_embeddings = Vec::with_capacity(snippets.len());
        for chunk in snippets.chunks(chunk_cap) {
            let chunk_vec = chunk.to_vec();
            let part = self.dispatch_embeddings_single(chunk_vec, cancel).await?;
            all_embeddings.extend(part);
        }
        Ok(all_embeddings)
    }

    /// Max snippets to send per backend request (processor splits larger inputs).
    pub fn snippet_batch_size(&self) -> usize {
        match &self.source {
            #[cfg(feature = "local_models")]
            EmbeddingSource::Local(backend) => backend.snippet_batch_size(),
            #[cfg(not(feature = "local_models"))]
            EmbeddingSource::NoLocalModels => EmbeddingConfig::default().model_batch_size,
            EmbeddingSource::OpenRouter(backend) => backend.snippet_batch_size,
            EmbeddingSource::HuggingFace(_) => 64,
            EmbeddingSource::OpenAI(_) => 100,
            EmbeddingSource::Cozo(_) => 32,
        }
    }

    async fn dispatch_embeddings_single(
        &self,
        snippets: Vec<String>,
        cancel: Option<&CancellationListener>,
    ) -> Result<Vec<Vec<f32>>, EmbedError> {
        match &self.source {
            #[cfg(not(feature = "local_models"))]
            EmbeddingSource::NoLocalModels => Err(EmbedError::NoLocalModels),
            #[cfg(feature = "local_models")]
            EmbeddingSource::Local(backend) => {
                let text_slices: Vec<&str> = snippets.iter().map(|s| s.as_str()).collect();
                Ok(backend
                    .embed_batch(&text_slices)
                    .inspect(|v| {
                        tracing::trace!("OK Returning from embed_batch with vec(s): {:?}", v);
                    })
                    .inspect_err(|e| {
                        tracing::trace!(
                            "Error Returning from embed_batch with error: {:?}",
                            e.to_string()
                        );
                    })?)
            }
            EmbeddingSource::HuggingFace(backend) => backend.compute_batch(snippets).await,
            EmbeddingSource::OpenAI(backend) => {
                backend.compute_batch_with_cancel(snippets, cancel).await
            }
            EmbeddingSource::OpenRouter(backend) => backend.compute_batch(snippets, cancel).await,
            EmbeddingSource::Cozo(backend) => backend.compute_batch(snippets).await,
        }
    }

    pub fn dimensions(&self) -> usize {
        match &self.source {
            #[cfg(feature = "local_models")]
            EmbeddingSource::Local(backend) => backend.dimensions(),
            #[cfg(not(feature = "local_models"))]
            EmbeddingSource::NoLocalModels => EmbeddingSet::default().dims() as usize,
            EmbeddingSource::HuggingFace(backend) => backend.dimensions,
            EmbeddingSource::OpenAI(backend) => backend.dimensions,
            EmbeddingSource::OpenRouter(backend) => backend.dimensions,
            EmbeddingSource::Cozo(backend) => backend.dimensions,
        }
    }
}

// Cozo placeholder backend
#[derive(Debug)]
pub struct CozoBackend {
    endpoint: String,
    dimensions: usize,
}

impl CozoBackend {
    pub fn new(_config: &CozoConfig) -> Self {
        Self {
            endpoint: "https://embedding.cozo.com".to_string(),
            dimensions: 512, // example dimensions
        }
    }

    pub async fn compute_batch(&self, snippets: Vec<String>) -> Result<Vec<Vec<f32>>, EmbedError> {
        // Like a model that gives another vector when it is asked again for the same text
        #[cfg(test)]
        if self.endpoint == "mock://uneven" {
            static ASKED: AtomicUsize = AtomicUsize::new(0);
            let vector = |text| {
                let asked = ASKED.fetch_add(1, Ordering::Relaxed);
                mock_embedding(&format!("{asked} {text}"), self.dimensions)
            };
            return Ok(snippets.iter().map(vector).collect());
        }

        if self.endpoint.starts_with("mock://") {
            return Ok(snippets
                .iter()
                .map(|snippet| mock_embedding(snippet, self.dimensions))
                .collect());
        }

        Err(EmbedError::NotImplemented(
            "Cozo embeddings not implemented".to_string(),
        ))
    }
}

fn mock_embedding(text: &str, dimensions: usize) -> Vec<f32> {
    let mut seed = 0xcbf29ce484222325_u64;
    for byte in text.as_bytes() {
        seed ^= u64::from(*byte);
        seed = seed.wrapping_mul(0x100000001b3);
    }

    (0..dimensions)
        .map(|idx| {
            seed ^= idx as u64;
            seed = seed.wrapping_mul(0x9e3779b97f4a7c15);
            let scaled = ((seed >> 40) as u32) as f32 / ((1_u32 << 24) as f32);
            (scaled * 2.0) - 1.0
        })
        .collect()
}

pub(crate) fn shutdown_callback_manager(shutdown: &crossbeam_channel::Sender<()>) {
    match shutdown.send(()) {
        Ok(_) => tracing::debug!("Sending shutdown message"),
        Err(e) => tracing::error!("Cannot send shutdown message, other side dropped: {e}"),
    };
}

pub type IndexProgress = f64;
// New state to track indexing
#[derive(Debug, Clone)]
pub struct IndexingStatus {
    pub status: IndexStatus,
    pub recent_processed: usize,
    pub num_not_proc: usize,
    pub current_file: Option<PathBuf>,
    pub errors: Vec<String>,
}

impl IndexingStatus {
    pub fn calc_progress(&self) -> IndexProgress {
        if self.num_not_proc == 0 {
            0.1
        } else {
            self.recent_processed as f64 / self.num_not_proc as f64
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum IndexStatus {
    Idle,
    Running,
    Paused,
    Completed,
    Failed(String),
    Cancelled,
}

/// What a run is to do from its next batch on. It is held in a `watch` channel, so that the last one counts.
#[derive(Debug, Clone, PartialEq, Copy)]
pub enum IndexerCommand {
    Pause,
    Resume,
    Cancel,
}

#[derive(Debug)]
pub struct IndexerTask {
    pub db: Arc<Database>,
    pub io: IoManagerHandle,
    pub embedding_runtime: Arc<EmbeddingRuntime>,
    pub cancellation_token: CancellationToken,
    // Keep the cancellation channel sender alive for the duration of the IndexerTask.
    // Without this, `CancellationListener::cancelled()` completes immediately (sender dropped),
    // which incorrectly cancels remote embedding requests.
    #[allow(dead_code)]
    cancellation_handle: CancellationHandle,
    /// When `None`, DB fetch size is derived from [`EmbeddingRuntime::snippet_batch_size`].
    pub batch_size_override: Option<usize>,
    pub bm25_tx: Option<mpsc::Sender<bm25_service::Bm25Cmd>>,
    pub total_processed: AtomicUsize,
    /// Held during a run. Two at once would embed the same items, and each would take the reports of the other for its
    /// own. A run keeps it to its end, also if nobody watches it any more.
    pub turn: Arc<Mutex<()>>,
    /// How long a run is watched, see [`EmbedError::NoEnd`].
    pub watch_limit: Duration,
}

/// The texts that a run embedded, each with an item that has its vector.
type EmbeddedTexts = HashMap<Uuid, Uuid>;

/// Reads the text of all that word search covers: the code of every item, and the docs of files and impls.
///
/// An item whose file changed since it was stored has no reliable position any more, so it is left out
/// with a warning.
pub async fn read_all_snippets(
    db: &Database,
    io: &IoManagerHandle,
) -> Result<HashMap<Uuid, String>, EmbedError> {
    let nodes = db.get_all_snippet_nodes()?;
    let ids: Vec<Uuid> = nodes.iter().map(|node| node.id()).collect();
    let read = io
        .read_items(nodes)
        .await
        .map_err(|e| EmbedError::SnippetFetch(ploke_io::IoError::Recv(e)))?;

    let total = ids.len();
    let mut snippets = HashMap::with_capacity(total);
    let mut first_error = None;
    for (id, snippet) in ids.into_iter().zip(read) {
        match snippet {
            Ok(snippet) => {
                snippets.insert(id, snippet);
            }
            Err(e) => {
                first_error.get_or_insert(e);
            }
        }
    }
    if let Some(error) = first_error {
        tracing::warn!(
            missing = total - snippets.len(),
            total,
            %error,
            "code could not be read for some items; keyword search finds them by name only"
        );
    }
    Ok(snippets)
}

/// Reports an error that nobody has reported yet as the end of a run. Without this the user waits for one.
fn report_failure<E: std::fmt::Display>(
    reports: &broadcast::Sender<IndexingStatus>,
    error: E,
) -> E {
    let detail = error.to_string();
    // Fails only if nobody listens
    let _ = reports.send(IndexingStatus {
        status: IndexStatus::Failed(detail.clone()),
        recent_processed: 0,
        num_not_proc: 0,
        current_file: None,
        errors: vec![detail],
    });
    error
}

/// Why a task did not end by itself.
fn join_text(error: tokio::task::JoinError) -> String {
    match error.try_into_panic() {
        Ok(payload) => panic_text(&*payload).to_string(),
        Err(error) => error.to_string(),
    }
}

/// Waits while the run is paused. Returns false if it was cancelled, or if nobody is left who could resume it.
async fn may_go_on(
    control_rx: &mut watch::Receiver<IndexerCommand>,
    state: &mut IndexingStatus,
    progress_tx: &broadcast::Sender<IndexingStatus>,
) -> Result<bool, EmbedError> {
    loop {
        let command = *control_rx.borrow_and_update();
        let status = match command {
            IndexerCommand::Pause => IndexStatus::Paused,
            IndexerCommand::Resume => IndexStatus::Running,
            IndexerCommand::Cancel => return Ok(false),
        };
        if state.status != status {
            state.status = status;
            progress_tx.send(state.clone())?;
        }
        if command == IndexerCommand::Resume {
            return Ok(true);
        }
        if control_rx.changed().await.is_err() {
            return Ok(false);
        }
    }
}

impl IndexerTask {
    pub fn new(
        db: Arc<Database>,
        io: IoManagerHandle,
        embedding_runtime: Arc<EmbeddingRuntime>,
        cancellation_token: CancellationToken,
        cancellation_handle: CancellationHandle,
        batch_size_override: Option<usize>,
    ) -> Self {
        Self {
            db,
            io,
            embedding_runtime,
            cancellation_token,
            cancellation_handle,
            batch_size_override,
            bm25_tx: None,
            total_processed: AtomicUsize::new(0),
            turn: Arc::default(),
            watch_limit: Duration::from_secs(20 * 60),
        }
    }

    pub fn with_bm25_tx(mut self, bm25_tx: mpsc::Sender<bm25_service::Bm25Cmd>) -> Self {
        self.bm25_tx = Some(bm25_tx);
        self
    }

    fn effective_batch_size(&self) -> usize {
        self.batch_size_override
            .unwrap_or_else(|| self.embedding_runtime.snippet_batch_size().unwrap_or(8))
    }

    #[allow(unused_variables)]
    pub async fn index_workspace_test(
        task: Arc<Self>,
        workspace_dir: String,
        // db_callback: crossbeam_channel::Receiver<Result<(CallbackOp, NamedRows, NamedRows), EmbedError>>
        progress_tx: Arc<broadcast::Sender<IndexingStatus>>,
        mut progress_rx: broadcast::Receiver<IndexingStatus>,
        control_rx: watch::Receiver<IndexerCommand>,
    ) -> Result<(), ploke_error::Error> {
        time::sleep(Duration::from_secs(2)).await;
        Err(ploke_error::Error::Internal(
            ploke_error::InternalError::NotImplemented("Error forwarding works".to_string()),
        ))
    }

    // TODO: Consider returning a reset version of Self instead of consuming self here.
    // In the same vein consider not dropping the callback item.
    #[allow(unused_mut)]
    pub async fn index_workspace(
        task: Arc<Self>,
        workspace_dir: String,
        progress_tx: Arc<broadcast::Sender<IndexingStatus>>,
        mut progress_rx: broadcast::Receiver<IndexingStatus>,
        control_rx: watch::Receiver<IndexerCommand>,
        callback_handler: std::thread::JoinHandle<Result<(), ploke_db::DbError>>,
        db_callbacks: crossbeam_channel::Receiver<
            Result<(CallbackOp, NamedRows, NamedRows), ploke_db::DbError>,
        >,
        counter: Arc<AtomicUsize>,
        shutdown: crossbeam_channel::Sender<()>,
        turn: OwnedMutexGuard<()>,
    ) -> Result<(), ploke_error::Error> {
        // let (cancellation_token, cancel_handle) = CancellationToken::new();
        tracing::info!("Starting index_workspace: {}", &workspace_dir);
        let db_clone = Arc::clone(&task.db);
        let reports = Arc::clone(&progress_tx);
        ploke_db::create_index_primary(&db_clone).map_err(|e| report_failure(&reports, e))?;
        let total_count_not_indexed = db_clone
            .count_unembedded_nonfiles()
            .map_err(|e| report_failure(&reports, e))?;

        let limit = task.watch_limit;
        // Over when both the run and this are done
        let _turn = Arc::new(turn);
        let turn = Arc::clone(&_turn);
        let mut idx_handle = tokio::spawn(async move {
            let _turn = turn;
            task.run(progress_tx, control_rx).await
        });

        let received_completed = AtomicBool::new(false);
        let start = Instant::now();

        let callback_closed = AtomicBool::new(false);

        let mut ticker = time::interval(Duration::from_secs(1));
        ticker.tick().await;
        loop {
            match db_callbacks.try_recv() {
                Ok(c) => match c {
                    Ok((call, new, old)) => {
                        log_stuff(call, new, old, Arc::clone(&counter));
                    }
                    Err(e) => {
                        tracing::debug!("[in IndexerTask.run db_callback | {e}")
                    }
                },
                Err(e) => {
                    if e.is_disconnected() {
                        tracing::debug!("[in IndexerTask.run db_callback | {e}");
                        break;
                    }
                }
            };
            tokio::select! {
                biased;

                status = progress_rx.recv() => {
                    match status {
                        Ok(status) => {
                            match status.status {
                                IndexStatus::Failed(s)=>{
                                    tracing::debug!("Indexing failed with message: {}\nErrors: {:?}",
                                        s,status.errors);
                                    let _ = shutdown.send(());
                                    let task_result = (&mut idx_handle)
                                        .await
                                        .map_err(|err| EmbedError::JoinFailed(err.to_string()))?;
                                    if callback_handler.is_finished() {
                                        callback_closed.store(true, std::sync::atomic::Ordering::Relaxed);
                                        callback_handler.join().expect("Callback errror - not finished")?;
                                    }
                                    return Err(task_result
                                        .err()
                                        .unwrap_or_else(|| EmbedError::Embedding(format!(
                                            "Indexing failed with message: {s}\nErrors: {:?}",
                                            status.errors
                                        )))
                                        .into());
                                }
                                IndexStatus::Idle => {todo!()},
                                IndexStatus::Running => {},
                                IndexStatus::Paused => {},
                                IndexStatus::Completed | IndexStatus::Cancelled => {
                                    tracing::debug!("Progress: {:?}", status);
                                    received_completed.store(true, std::sync::atomic::Ordering::SeqCst);
                                    if callback_handler.is_finished() {
                                        callback_closed.store(true, std::sync::atomic::Ordering::Relaxed);
                                        tracing::debug!("Callback Handler is Finished: {:?}", callback_handler);
                                        callback_handler.join().expect("Callback errror - not finished")?;
                                        break;
                                    } else {
                                        tracing::warn!("Sending shutdown signal to CallbackManager.");
                                        shutdown_callback_manager(&shutdown);
                                        // break;
                                    }
                                },
                            }
                        }
                        Err(e) => {
                            tracing::debug!("Received Error: {:?}", e);
                        }, // Channel closed
                    }
                }

                res = &mut idx_handle => {
                    let result = res.unwrap_or_else(|e| Err(EmbedError::JoinFailed(join_text(e))));
                    if let Err(error) = result {
                        // The run can have reported it after the look at the reports above
                        while let Ok(report) = progress_rx.try_recv() {
                            if matches!(report.status, IndexStatus::Failed(_)) {
                                return Err(error.into());
                            }
                        }
                        return Err(report_failure(&reports, error).into());
                    }
                    if callback_handler.is_finished() {
                        callback_closed.store(true, std::sync::atomic::Ordering::Relaxed);
                        tracing::debug!("Callback Handler is Finished: {:?}", callback_handler);
                        callback_handler.join().expect("Callback errror - not finished")?;
                    } else {
                        tracing::warn!("Sending shutdown signal to CallbackManager.");
                        shutdown_callback_manager(&shutdown);
                    }
                    break;
                }
                // res = &mut idx_handle => {
                //     let task_result = res.expect("Task panicked");
                //     let _ = task_result.as_ref().map_err(|e| tracing::debug!("idx_handle ended with error: {}", e.to_string())); // Propagate any errors
                //     break;
                // }

                x = ticker.tick() => {
                    tracing::info!("Ticking with time: {:.2}", x.duration_since(start).as_secs_f32());
                }

                _ = tokio::time::sleep(Duration::from_millis(100)) => {
                    if start.elapsed() > limit {
                        shutdown_callback_manager(&shutdown);
                        return Err(EmbedError::NoEnd { limit }.into());
                    }
                }
            }
        }
        if idx_handle.is_finished() {
            tracing::info!("Indexer Handle is Finished: {:?}", idx_handle);
            // inner result
        } else {
            tracing::error!("Indexer Handle did not finish.")
        }
        if !callback_closed.load(std::sync::atomic::Ordering::Relaxed) {
            tracing::warn!("CallbackManager not closed?");
        }
        ploke_db::create_index_primary_with_index(&db_clone)
            .map_err(|e| report_failure(&reports, e))?;

        let inner = counter.load(std::sync::atomic::Ordering::SeqCst);
        tracing::info!(
            "Ending index_workspace: {workspace_dir}: total count {inner}, counter {total_count_not_indexed} | {inner}/{total_count_not_indexed}"
        );

        Ok(())
    }

    #[instrument(
        name = "Indexer::run",
        skip(self, progress_tx, control_rx),
        fields(num_not_proc, recent_processed, status="Running")  // Track key state
    )]
    pub async fn run(
        &self,
        progress_tx: Arc<broadcast::Sender<IndexingStatus>>,
        mut control_rx: watch::Receiver<IndexerCommand>,
    ) -> Result<(), EmbedError> {
        // Ensure the active embedding set is ready (relations exist) before any batch writes.
        // This is critical for remote embeddings where provider/model/dims differ from defaults.
        use ploke_db::multi_embedding::db_ext::EmbeddingExt as _;
        self.db.ensure_embedding_set_relation()?;

        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let active_embedding_set = self.embedding_runtime.current_active_set()?;
        self.db.put_embedding_set(&active_embedding_set)?;
        self.db
            .ensure_vector_embedding_relation(&active_embedding_set)?;

        let num_not_proc = self.db.count_unembedded_nonfiles()?;
        tracing::info!("Starting indexing with {} unembedded nodes", num_not_proc);
        let mut state = IndexingStatus {
            status: IndexStatus::Running,
            recent_processed: 0,
            num_not_proc,
            current_file: None,
            errors: Vec::new(),
        };
        progress_tx.send(state.clone())?;

        // Words need no vectors. So they can be searched during a long run, and after one that fails or is cancelled.
        if let Err(e) = self.rebuild_keywords().await {
            tracing::error!("{e}");
            state.status = IndexStatus::Failed(e.to_string());
            progress_tx.send(state)?;
            return Err(e);
        }

        #[cfg(test)]
        assert_ne!(
            self.batch_size_override,
            Some(usize::MAX),
            "planted: in a run"
        );

        let mut pending = self.db.list_pending()?.into_iter();
        let mut embedded = EmbeddedTexts::new();
        loop {
            if !may_go_on(&mut control_rx, &mut state, &progress_tx).await? {
                tracing::warn!("Indexing cancelled");
                state.status = IndexStatus::Cancelled;
                progress_tx.send(state)?;
                return Ok(());
            }
            let Some(batch) = self.next_batch(&mut pending)? else {
                break;
            };
            // time::sleep(Duration::from_millis(500)).await;
            // state.recent_processed = 0;
            let node_count = count_tyemb(&batch);
            tracing::trace!("node_count after next_batch: {}", node_count);

            state.current_file = batch
                .iter()
                .flat_map(|items| items.v.first())
                .map(|item| item.file_path.clone())
                .next();

            match self
                .embed_batch(batch, &mut embedded, |current, num_not_proc| {
                    tracing::debug!("Indexed {current}/{num_not_proc}")
                })
                .await
            {
                Ok(_) => {
                    state.recent_processed += node_count;
                    tracing::debug!(
                        "Processed batch: {}/{}",
                        state.recent_processed,
                        state.num_not_proc
                    );
                    if state.recent_processed >= num_not_proc {
                        if state.recent_processed > num_not_proc {
                            tracing::warn!(
                                "state.recent_processed > num_not_proc | there is a miscount of nodes somewhere"
                            );
                        }
                        tracing::debug!(
                            "Break: {} >= {}",
                            state.recent_processed,
                            state.num_not_proc
                        );
                        break;
                    }
                }
                Err(e) => {
                    let error_str = match &e {
                        EmbedError::HttpError { status, body, url } => format!(
                            "HTTP {} at {}: {}",
                            status,
                            truncate_string(url, 40),
                            truncate_string(body, 80)
                        ),
                        _ => e.to_string(),
                    };
                    state.errors.push(error_str);

                    // Log with full context for diagnostics
                    tracing::error!("Batch process failed: {e:?}");

                    // Fail fast: if a batch cannot be processed, the UI should surface failure
                    // rather than appearing to "stall" at 0% with repeated batch errors.
                    let msg = state
                        .errors
                        .last()
                        .cloned()
                        .unwrap_or_else(|| "batch process failed".to_string());
                    state.status = IndexStatus::Failed(msg);
                    progress_tx.send(state.clone())?;
                    return Err(e);
                }
            }

            progress_tx.send(state.clone())?;
            tracing::debug!(
                "Retrieved batch of {} nodes\nCurrent file: {:?}",
                node_count,
                state.current_file
            );
        }

        let missing = num_not_proc.saturating_sub(state.recent_processed);
        if missing > 0 {
            let detail =
                format!("{missing} items were deleted while indexing ran; run `/index` again");
            tracing::warn!("{detail}");
            state.status = IndexStatus::Failed(detail.clone());
            state.errors.push(detail.clone());
            progress_tx.send(state)?;
            return Err(EmbedError::State(detail));
        }
        state.status = IndexStatus::Completed;
        progress_tx.send(state)?;
        Ok(())
    }

    /// Makes the keyword index from the stored graph and waits until it is ready. Does nothing if there is none.
    ///
    /// It is made as a whole: a run embeds only what has no vector yet, and items that were deleted have to go.
    pub async fn rebuild_keywords(&self) -> Result<(), EmbedError> {
        let Some(tx) = &self.bm25_tx else {
            return Ok(());
        };
        let failed = |detail: String| EmbedError::State(format!("the keyword index: {detail}"));
        let snippets = read_all_snippets(&self.db, &self.io).await?;
        let (resp_tx, resp_rx) = oneshot::channel::<Result<(), String>>();
        for command in [
            bm25_service::Bm25Cmd::Rebuild { snippets },
            bm25_service::Bm25Cmd::FinalizeSeed { resp: resp_tx },
        ] {
            let sent = tx.send(command).await;
            sent.map_err(|e| failed(e.to_string()))?;
        }
        let answer = resp_rx.await.map_err(|e| failed(e.to_string()))?;
        answer.map_err(failed)
    }

    /// The next items of `pending` with what is needed to embed them, or `None` at the end.
    ///
    /// `pending` belongs to one run. An item is taken from it once, so one that fails or is skipped
    /// is not asked for again before the next run, which lists what then has no embedding.
    #[instrument(skip_all)]
    pub(crate) fn next_batch(
        &self,
        pending: &mut vec::IntoIter<PendingItem>,
    ) -> Result<Option<Vec<TypedEmbedData>>, EmbedError> {
        loop {
            let items: Vec<_> = pending.by_ref().take(self.effective_batch_size()).collect();
            if items.is_empty() {
                return Ok(None);
            }
            let batch = self.db.read_pending(&items)?;
            // Empty if all of them were deleted since they were listed.
            if !batch.is_empty() {
                self.total_processed
                    .fetch_add(count_tyemb(&batch), Ordering::SeqCst);
                return Ok(Some(batch));
            }
        }
    }

    /// Returns the batch that a run would process as number `batch_number`.
    ///
    /// `batch_number` is 1-based: `1` returns the first batch, `2` the second, etc.
    pub async fn replay_batch(
        &self,
        batch_number: usize,
    ) -> Result<Option<Vec<TypedEmbedData>>, EmbedError> {
        if batch_number == 0 {
            return Ok(None);
        }

        let mut pending = self.db.list_pending()?.into_iter();
        for _ in 1..batch_number {
            if self.next_batch(&mut pending)?.is_none() {
                return Ok(None);
            }
        }

        self.next_batch(&mut pending)
    }

    /// Embeds one batch that is not part of a run.
    pub async fn process_batch(
        &self,
        nodes: Vec<TypedEmbedData>,
        report_progress: impl Fn(usize, usize) + Send + Sync,
    ) -> Result<(), EmbedError> {
        self.embed_batch(nodes, &mut EmbeddedTexts::new(), report_progress)
            .await
    }

    /// Embeds the items of a batch. The model gets each text once in a run: `embedded` has those that it had.
    ///
    /// This saves calls, and it gives items with the same text the same vector, which a model that is asked twice does
    /// not promise. The vector index has one place for equal vectors.
    #[instrument(skip_all, fields(batch_size))]
    async fn embed_batch(
        &self,
        nodes: Vec<TypedEmbedData>,
        embedded: &mut EmbeddedTexts,
        report_progress: impl Fn(usize, usize) + Send + Sync,
    ) -> Result<(), EmbedError> {
        let node_count = count_tyemb(&nodes);
        let mut counter = 0;
        tracing::debug!(target: "embed-pipeline",
            "process_batch with {} relations and {} nodes",
            nodes.len(),
            node_count
        );

        // TODO: Get rid of this `clone` somehow

        let (ty_vec, emb_vec): (Vec<NodeType>, Vec<ItemText>) = nodes
            .clone()
            .into_iter()
            .flat_map(|n| {
                let ty = n.ty;
                n.into_items().map(move |item| (ty, item))
            })
            .unzip();
        let num_to_embed = emb_vec.len();
        let snippet_results = self
            .io
            .read_items(emb_vec.clone())
            .await
            .inspect_err(|e| {
                tracing::error!(
                    "Error processing batch, with start node {:#?}\nend node {:#?}",
                    nodes.first(),
                    nodes.last()
                );
            })
            .map_err(|arg0: ploke_io::RecvError| {
                EmbedError::SnippetFetch(ploke_io::IoError::Recv(arg0))
            })?;

        let mut valid_nodes = Vec::new();
        let mut valid_data = Vec::new();
        let mut valid_snippets = Vec::new();

        for (ty, (emb, snippet_result)) in ty_vec
            .into_iter()
            .zip(emb_vec.into_iter().zip(snippet_results))
        {
            counter += 1;
            report_progress(counter, node_count);
            match snippet_result {
                Ok(snippet) => {
                    valid_nodes.push(ty);
                    valid_data.push(emb);
                    valid_snippets.push(snippet);
                }
                Err(e) => tracing::warn!("Snippet error: {:?}", e),
            }
        }
        tracing::debug!(
            "snippet results | num_to_embed: {}, valid_nodes: {}, valid_emb_data: {}, valid_snippets: {}",
            num_to_embed,
            valid_nodes.len(),
            valid_data.len(),
            valid_snippets.len(),
        );

        if valid_snippets.is_empty() {
            tracing::error!("Empty valid snippets detected.");
            // panic!("AAaaaaaaaah")
        }

        let embed_span = info_span!(
            "embed_batch",
            provider = field::Empty,
            model = field::Empty,
            rel_name = field::Empty,
            shape_dimension = field::Empty,
            shape_dtype = field::Empty,
            runtime_dims = field::Empty,
            batch_size = self.effective_batch_size(),
            num_to_embed = num_to_embed,
            valid_data = valid_data.len(),
            valid_snippets = valid_snippets.len(),
        );
        let _embed_guard = embed_span.enter();

        let active_set = self.embedding_runtime.current_active_set().ok();
        let runtime_dims = self.embedding_runtime.dimensions().ok();
        let texts: Vec<Uuid> = valid_snippets
            .iter()
            .map(|text| Uuid::new_v5(&Uuid::NAMESPACE_OID, text.as_bytes()))
            .collect();
        let known = texts.iter().filter_map(|text| embedded.get(text)).copied();
        let stored = self.db.current_vectors(&known.collect())?;
        let mut vectors: HashMap<Uuid, Vec<f32>> = HashMap::new();
        for text in &texts {
            // The item may have been deleted since, and its vector with it
            if let Some(vector) = embedded.get(text).and_then(|item| stored.get(item)) {
                vectors.insert(*text, vector.clone());
            }
        }
        let (mut new_texts, mut embed_snippets) = (Vec::new(), Vec::new());
        for (text, snippet) in texts.iter().zip(&valid_snippets) {
            if !vectors.contains_key(text) && !new_texts.contains(text) {
                new_texts.push(*text);
                embed_snippets.push(snippet.clone());
            }
        }
        let embeddings = match self
            .embedding_runtime
            .generate_embeddings_with_cancel(
                embed_snippets,
                Some(&self.cancellation_token.listener()),
            )
            .await
        {
            Ok(embeddings) => embeddings,
            Err(err) => {
                record_embed_span_metadata(&embed_span, active_set.as_ref(), runtime_dims);
                log_embedding_failure_context(&err, &valid_data, &valid_nodes, &valid_snippets);
                return Err(err);
            }
        };
        tracing::trace!(
            "Processed embeddings {} with dimension {:?}",
            embeddings.len(),
            embeddings.first().map(|v| v.len())
        );

        let dims = self.embedding_runtime.dimensions()?;
        for embedding in &embeddings {
            if embedding.len() != dims {
                return Err(EmbedError::DimensionMismatch {
                    expected: dims,
                    actual: embedding.len(),
                });
            }
        }

        if embeddings.len() != new_texts.len() {
            return Err(EmbedError::Embedding(format!(
                "the model gave {} vectors for {} texts",
                embeddings.len(),
                new_texts.len()
            )));
        }
        vectors.extend(new_texts.into_iter().zip(embeddings));

        let items = valid_nodes.iter().zip(&valid_data).zip(&texts);
        let updates =
            items.map(|((ty, item), text)| VectorOfText::new(*ty, item, vectors[text].clone()));

        tracing::info!("Updating database... ");
        // The model took a while. A rescan can have changed or deleted some of these items since they were read.
        let written = self.db.embed_unchanged(updates.collect())?;
        let changed = valid_data.len() - written.len();
        if changed > 0 {
            tracing::info!(
                "{changed} items changed while the model worked and wait for the next run"
            );
        }
        let items = valid_data.iter().map(ItemText::id).zip(&texts);
        let items = items.filter(|(id, _)| written.contains(id));
        embedded.extend(items.map(|(id, text)| (*text, id)));
        tracing::info!("Finished processing batch");
        Ok(())
    }
}

fn record_embed_span_metadata(
    span: &tracing::Span,
    active_set: Option<&EmbeddingSet>,
    runtime_dims: Option<usize>,
) {
    if let Some(set) = active_set {
        span.record("provider", field::display(&set.provider));
        span.record("model", field::display(&set.model));
        span.record("rel_name", field::display(&set.rel_name));
        span.record("shape_dimension", field::debug(set.shape.dimension));
        span.record("shape_dtype", field::display(set.shape.dtype_tag()));
    } else {
        span.record("provider", field::display("unknown"));
        span.record("model", field::display("unknown"));
        span.record("rel_name", field::display("unknown"));
        span.record("shape_dimension", field::debug("unknown"));
        span.record("shape_dtype", field::display("unknown"));
    }
    if let Some(dims) = runtime_dims {
        span.record("runtime_dims", field::debug(dims));
    } else {
        span.record("runtime_dims", field::debug("unknown"));
    }
}

fn log_embedding_failure_context(
    error: &EmbedError,
    valid_data: &[ItemText],
    valid_nodes: &[NodeType],
    valid_snippets: &[String],
) {
    tracing::error!(
        target: "embed-pipeline",
        error = ?error,
        "Embedding batch failed; logging snippet context"
    );

    let entry_count = valid_data
        .len()
        .min(valid_snippets.len())
        .min(valid_nodes.len());
    if valid_data.len() != valid_snippets.len() || valid_data.len() != valid_nodes.len() {
        tracing::error!(
            target: "embed-pipeline",
            data_len = valid_data.len(),
            node_len = valid_nodes.len(),
            snippet_len = valid_snippets.len(),
            "Embedding failure context length mismatch; logging min length"
        );
    }

    for (idx, ((data, node_type), snippet)) in valid_data
        .iter()
        .zip(valid_nodes.iter())
        .zip(valid_snippets.iter())
        .take(entry_count)
        .enumerate()
    {
        tracing::error!(
            target: "embed-pipeline",
            snippet_index = idx,
            node_type = ?node_type,
            node_id = %data.id(),
            node_name = %data.name(),
            file_path = %data.file_path().display(),
            place = ?match data {
                ItemText::InFile(item) => Some((item.start_byte, item.end_byte)),
                ItemText::Made(_) | ItemText::Docs(_) => None,
            },
            snippet_len = snippet.len(),
            snippet_chars = snippet.chars().count(),
            snippet = %snippet,
            "Embedding snippet context"
        );
    }
}

fn log_row(r: Vec<DataValue>) {
    for (i, row) in r.iter().enumerate() {
        tracing::debug!("{}: {:?}", i, row);
    }
}
pub(crate) fn log_stuff(
    call: CallbackOp,
    new: NamedRows,
    old: NamedRows,
    counter: Arc<AtomicUsize>,
) {
    let new_count = new.rows.len();
    let last_count = counter.fetch_add(new_count, std::sync::atomic::Ordering::Relaxed);
    let header = new.headers.clone();
    let (i, first_row) = new
        .clone()
        .into_iter()
        .enumerate()
        .next()
        .map(|(i, mut r)| {
            r.pop();
            (i, r)
        })
        .unwrap_or_else(|| (0, vec![]));
    let (j, last_row) = new
        .clone()
        .into_iter()
        .enumerate()
        .next_back()
        .map(|(j, mut r)| {
            r.pop();
            (j, r)
        })
        .unwrap_or_else(|| (0, vec![]));
    tracing::trace!(
        "| call_op: {} | new_rows: {}, old_rows: {} | {}{:=^20}\n{:?}\n{:=^20}\n{:=^10}\n{:?}\n{:=^20}\n{:=^10}\n{:?}",
        call,
        new.rows.len(),
        old.rows.len(),
        "",
        "Header",
        header.join("|"),
        "FirstRow",
        i,
        first_row,
        "LastRow number ",
        j,
        last_row,
    );
    tracing::trace!(
        "{:=^80}\n{:=^30}ATOMIC COUNTER: {:?}\n{:=^30}{:=^80}",
        "",
        "",
        counter,
        "",
        ""
    );
}
