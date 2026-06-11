#![allow(unused_mut)]
mod unit_tests;

use crate::local::{EmbeddingConfig, LocalEmbedder};
use crate::providers::hugging_face::HuggingFaceBackend;
use crate::providers::openai::OpenAIBackend;
use crate::providers::openrouter::OpenRouterBackend;
use crate::runtime::EmbeddingRuntime;
use crate::{config::CozoConfig, error::truncate_string};
use cozo::{CallbackOp, DataValue, NamedRows};
use ploke_core::ContentKey;
use ploke_core::EmbeddingData;
use ploke_core::embeddings::EmbeddingSet;
use ploke_db::multi_embedding::ContentEmbeddingCache;
use ploke_db::{CallbackManager, Database, NodeType, TypedEmbedData, bm25_index};
use ploke_io::IoManagerHandle;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

#[cfg(test)]
thread_local! {
    static MOCK_EMBED_SNIPPET_CALLS: AtomicUsize = AtomicUsize::new(0);
}

#[cfg(test)]
pub(crate) fn reset_mock_embed_snippet_calls() {
    MOCK_EMBED_SNIPPET_CALLS.with(|counter| counter.store(0, Ordering::SeqCst));
}

#[cfg(test)]
pub(crate) fn mock_embed_snippet_calls() -> usize {
    MOCK_EMBED_SNIPPET_CALLS.with(|counter| counter.load(Ordering::SeqCst))
}
use tokio::sync::Mutex;
use tokio::sync::{broadcast, mpsc, oneshot};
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
    Local(LocalEmbedder),
    HuggingFace(HuggingFaceBackend),
    OpenAI(OpenAIBackend),
    OpenRouter(OpenRouterBackend),
    Cozo(CozoBackend),
}

fn count_tyemb(tyemb_vec: &[TypedEmbedData]) -> usize {
    tyemb_vec.iter().fold(0, |acc, i| acc + i.v.len())
}

impl EmbeddingProcessor {
    pub fn new(source: EmbeddingSource) -> Self {
        Self { source }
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
            EmbeddingSource::Local(backend) => backend.snippet_batch_size(),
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
            EmbeddingSource::OpenAI(backend) => backend.compute_batch(snippets).await,
            EmbeddingSource::OpenRouter(backend) => backend.compute_batch(snippets, cancel).await,
            EmbeddingSource::Cozo(backend) => backend.compute_batch(snippets).await,
        }
    }

    pub fn dimensions(&self) -> usize {
        match &self.source {
            EmbeddingSource::Local(backend) => backend.dimensions(),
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
        if self.endpoint.starts_with("mock://") {
            #[cfg(test)]
            MOCK_EMBED_SNIPPET_CALLS
                .with(|counter| counter.fetch_add(snippets.len(), Ordering::SeqCst));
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
    /// Optional persistent cache for content-keyed embedding reuse across worktrees.
    pub content_cache: Option<Arc<ContentEmbeddingCache>>,
    pub cursors: Mutex<HashMap<NodeType, Uuid>>,
    pub total_processed: AtomicUsize,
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
            content_cache: None,
            cursors: Mutex::new(HashMap::new()),
            total_processed: AtomicUsize::new(0),
        }
    }

    pub fn with_bm25_tx(mut self, bm25_tx: mpsc::Sender<bm25_service::Bm25Cmd>) -> Self {
        self.bm25_tx = Some(bm25_tx);
        self
    }

    pub fn with_content_cache(mut self, cache: Arc<ContentEmbeddingCache>) -> Self {
        self.content_cache = Some(cache);
        self
    }

    pub fn with_default_content_cache(self) -> Result<Self, EmbedError> {
        let cache = Arc::new(ContentEmbeddingCache::open_default().map_err(EmbedError::Database)?);
        Ok(self.with_content_cache(cache))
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
        control_rx: mpsc::Receiver<IndexerCommand>,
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
        control_rx: mpsc::Receiver<IndexerCommand>,
        callback_handler: std::thread::JoinHandle<Result<(), ploke_db::DbError>>,
        db_callbacks: crossbeam_channel::Receiver<
            Result<(CallbackOp, NamedRows, NamedRows), ploke_db::DbError>,
        >,
        counter: Arc<AtomicUsize>,
        shutdown: crossbeam_channel::Sender<()>,
    ) -> Result<(), ploke_error::Error> {
        // let (cancellation_token, cancel_handle) = CancellationToken::new();
        tracing::info!("Starting index_workspace: {}", &workspace_dir);
        let db_clone = Arc::clone(&task.db);
        ploke_db::create_index_primary(&db_clone)?;
        let total_count_not_indexed = db_clone.count_unembedded_nonfiles()?;

        let mut idx_handle = tokio::spawn(async move { task.run(progress_tx, control_rx).await });

        let received_completed = AtomicBool::new(false);
        let start = Instant::now();
        let timeout = Duration::from_secs(1200); // Increased timeout

        let callback_closed = AtomicBool::new(false);
        let all_results = Arc::new(Mutex::new(Vec::new()));

        let mut ticker = time::interval(Duration::from_secs(1));
        ticker.tick().await;
        loop {
            match db_callbacks.try_recv() {
                Ok(c) => match c {
                    Ok((call, new, old)) => {
                        log_stuff(call, new.clone(), old, Arc::clone(&counter));
                        all_results.lock().await.push(new.to_owned());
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
                                IndexStatus::Paused => {todo!()},
                                IndexStatus::Completed => {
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
                                IndexStatus::Cancelled => {
                                    tracing::debug!("Cancelled Task | Progress: {:?}", status);
                                    break;
                                },
                            }
                        }
                        Err(e) => {
                            tracing::debug!("Received Error: {:?}", e);
                        }, // Channel closed
                    }
                }

                res = &mut idx_handle => {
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
                    let task_result = res.expect("Task panicked");
                    task_result?; // Propagate any errors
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
                    if start.elapsed() > timeout {
                        panic!("Test timed out without completion signal");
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
        let all_pending_rows = db_clone.get_pending_test()?;
        let total_non_indexed_rows = all_results.lock_owned().await;
        let mut indexed = Vec::new();
        let mut not_indexed = Vec::new();
        total_non_indexed_rows
            .clone()
            .into_iter()
            .flat_map(|nr| nr.rows)
            .enumerate()
            .map(|(i, r)| (i, r[0].clone(), r[1].clone(), r[2].clone()))
            .for_each(|(i, idx, at, name)| {
                let is_not_indexed = all_pending_rows.rows.iter().any(|r| r[0] == idx);
                tracing::trace!(
                    "row {: <2}: {} | {:?} - {} - {: >30}",
                    i,
                    is_not_indexed,
                    at,
                    name,
                    idx
                );
                let node_data = (i, at, name, idx);
                if is_not_indexed {
                    not_indexed.push(node_data);
                } else {
                    indexed.push(node_data);
                }
            });
        for (i, at, name, idx) in indexed {
            tracing::trace!(target: "dbg_rows", "row indexed {: <2} | {:?} - {} - {: >30}", i, at, name, idx);
        }
        for (i, at, name, idx) in all_pending_rows
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| (i, r[0].clone(), r[1].clone(), r[2].clone()))
        {
            tracing::trace!(target: "dbg_rows","row not_indexed {: <2} | {:?} - {} - {: >30}", i, at, name, idx);
        }

        ploke_db::create_index_primary_with_index(&db_clone)?;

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
        mut control_rx: mpsc::Receiver<IndexerCommand>,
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

        while let Some(batch) = self.next_batch(num_not_proc).await? {
            // time::sleep(Duration::from_millis(500)).await;
            // state.recent_processed = 0;
            let node_count = batch.iter().fold(0, |acc, b| acc + b.v.len());
            tracing::trace!("node_count after next_batch: {}", node_count);

            // Check for control commands
            if let Ok(cmd) = control_rx.try_recv() {
                match cmd {
                    IndexerCommand::Pause => state.status = IndexStatus::Paused,
                    IndexerCommand::Resume => state.status = IndexStatus::Running,
                    IndexerCommand::Cancel => {
                        state.status = IndexStatus::Cancelled;
                        break;
                    }
                }
                progress_tx.send(state.clone())?;
            }

            if state.status != IndexStatus::Running {
                // Skip batch processing
                continue;
            }

            state.current_file = batch
                .iter()
                .filter_map(|v| v.first().map(|i| i.clone().file_path))
                .next();

            match self
                .process_batch(batch, |current, num_not_proc| {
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

        let total_processed = self.total_processed.load(Ordering::SeqCst);
        if total_processed >= state.num_not_proc {
            tracing::debug!(
                "Indexing completed: {}/{} - recently_processed: {}",
                total_processed,
                state.num_not_proc,
                state.recent_processed,
            );

            // If BM25 is configured, request FinalizeSeed and await ack before committing completion.
            if let Some(tx) = &self.bm25_tx {
                let (resp_tx, resp_rx) = oneshot::channel::<Result<(), String>>();
                if let Err(e) = tx
                    .send(bm25_service::Bm25Cmd::FinalizeSeed { resp: resp_tx })
                    .await
                {
                    let msg = format!("Failed to send BM25 FinalizeSeed: {}", e);
                    tracing::error!("{}", &msg);
                    state.status = IndexStatus::Failed(msg);
                    progress_tx.send(state)?;
                    return Err(EmbedError::NotImplemented(
                        "BM25 FinalizeSeed send failed".into(),
                    ));
                }
                match resp_rx.await {
                    Ok(Ok(())) => {
                        tracing::debug!("BM25 FinalizeSeed acknowledged");
                    }
                    Ok(Err(err_msg)) => {
                        let msg = format!("BM25 FinalizeSeed failed: {}", err_msg);
                        tracing::error!("{}", &msg);
                        state.status = IndexStatus::Failed(msg);
                        progress_tx.send(state)?;
                        return Err(EmbedError::NotImplemented(
                            "BM25 FinalizeSeed failed".into(),
                        ));
                    }
                    Err(recv_err) => {
                        let msg = format!("BM25 FinalizeSeed channel closed: {}", recv_err);
                        tracing::error!("{}", &msg);
                        state.status = IndexStatus::Failed(msg);
                        progress_tx.send(state)?;
                        return Err(EmbedError::NotImplemented(
                            "BM25 FinalizeSeed channel closed".into(),
                        ));
                    }
                }
            }

            state.status = IndexStatus::Completed;
            self.reset_cursors().await;
            progress_tx.send(state)?;
        } else {
            tracing::warn!("Indexing cancelled");
            state.status = IndexStatus::Cancelled;
            progress_tx.send(state)?;
        };
        Ok(())
    }

    pub async fn reset_cursors(&self) {
        let mut cursors = self.cursors.lock().await;
        for value in cursors.values_mut() {
            *value = Uuid::nil();
        }
    }

    /// This function next_batch:
    /// - It locks the `last_id` (an `Arc<Mutex<Option<uuid::Uuid>>>`).
    /// - Then it calls `db.get_unembedded_node_data(batch_size, *last_id_guard)`.
    /// - It updates the `last_id` to the last node in the batch (if any).
    /// - If the cancellation token is cancelled, it returns an error.
    /// - If the batch is empty, it returns `None`; otherwise, it returns the batch.
    #[instrument(
        skip_all,
        fields(total_counted, num_not_proc, recent_processed, status="Running", batch_size)  // Track key state
    )]
    pub(crate) async fn next_batch(
        &self,
        num_not_proc: usize,
    ) -> Result<Option<Vec<TypedEmbedData>>, EmbedError> {
        // ANCHOR: next_batch_primary_nodes
        tracing::trace!("starting next_batch");
        let mut batch = Vec::new();
        let mut total_counted = 0;

        let mut rel_count = 0;
        for node_type in NodeType::primary_nodes().into_iter() {
            let fetch_size = std::cmp::min(self.effective_batch_size(), num_not_proc)
                .saturating_sub(total_counted);

            if fetch_size == 0 {
                break;
            }
            let cursor = {
                let cursors_lock = self.cursors.lock().await;
                *cursors_lock
                    .get(&node_type)
                    .or(Some(&Uuid::nil()))
                    .ok_or_else(|| {
                        EmbedError::NotImplemented("could not lock cursor".to_string())
                    })?
            };

            tracing::trace!(
                "getting_rel {} with fetch_size = {fetch_size} and cursor {cursor}",
                node_type.relation_str()
            );
            let nodes = self.db.get_rel_with_cursor(node_type, fetch_size, cursor)?;
            tracing::debug!(
                target: "ploke-embed::next_batch",
                rel = %node_type.relation_str(),
                fetched = nodes.len(),
                total_counted,
                fetch_size,
                cursor = %cursor,
            );

            if !nodes.is_empty() {
                tracing::debug!(
                    "<<< Processing relation {rel_count} relations processed: {} | total_processed before: {:?} >>>",
                    node_type.relation_str(),
                    self.total_processed
                );
                rel_count += 1;
                let mut cursors_lock = self.cursors.lock().await;
                cursors_lock.insert(node_type, nodes.last().unwrap().id);

                let node_count = nodes.len();
                if node_count > 0 {
                    total_counted += node_count;
                    batch.push(nodes);
                }
            } else {
                tracing::trace!(
                    target: "ploke-embed::next_batch",
                    "no nodes returned for {rel}",
                    rel = node_type.relation_str()
                );
            }
        }

        self.total_processed
            .fetch_add(total_counted, Ordering::SeqCst);
        tracing::debug!(
            "<<< | total_processed after: {:?} >>>",
            self.total_processed,
        );
        if !batch.is_empty() {
            Ok(Some(batch))
        } else {
            Ok(None)
        }
        // ANCHOR_END: next_batch_primary_nodes
    }

    /// Advance the internal batch cursor to `batch_number` and return that batch.
    ///
    /// `batch_number` is 1-based: `1` returns the first batch, `2` the second, etc.
    pub async fn replay_batch(
        &self,
        batch_number: usize,
    ) -> Result<Option<Vec<TypedEmbedData>>, EmbedError> {
        if batch_number == 0 {
            return Ok(None);
        }

        let num_not_proc = self.db.count_unembedded_nonfiles()?;
        for _ in 1..batch_number {
            if self.next_batch(num_not_proc).await?.is_none() {
                return Ok(None);
            }
        }

        self.next_batch(num_not_proc).await
    }

    #[instrument(skip_all, fields(batch_size))]
    pub async fn process_batch(
        &self,
        nodes: Vec<TypedEmbedData>,
        report_progress: impl Fn(usize, usize) + Send + Sync,
    ) -> Result<(), EmbedError> {
        let node_count = nodes.iter().fold(0, |acc, b| acc + b.v.len());
        let mut counter = 0;
        tracing::debug!(target: "embed-pipeline",
            "process_batch with {} relations and {} nodes of EmbeddingData",
            nodes.len(),
            node_count
        );

        // TODO: Get rid of this `clone` somehow

        let (ty_vec, emb_vec): (Vec<NodeType>, Vec<EmbeddingData>) = nodes
            .clone()
            .into_iter()
            .flat_map(|n| n.v.into_iter().map(move |emb| (n.ty, emb)))
            .unzip();
        let num_to_embed = emb_vec.len();
        let dims = self.embedding_runtime.dimensions()?;

        let cache_hits = self.lookup_content_cache(&emb_vec)?;
        let mut cache_hit_updates = Vec::new();
        let mut miss_ty = Vec::new();
        let mut miss_emb = Vec::new();

        for (ty, emb) in ty_vec.into_iter().zip(emb_vec) {
            counter += 1;
            report_progress(counter, node_count);

            if let Some(content_key) = emb.content_key {
                if let Some(vector_f64) = cache_hits.get(&content_key) {
                    if vector_f64.len() != dims {
                        return Err(EmbedError::DimensionMismatch {
                            expected: dims,
                            actual: vector_f64.len(),
                        });
                    }
                    let vector_f32: Vec<f32> =
                        vector_f64.iter().map(|&value| value as f32).collect();
                    cache_hit_updates.push((emb.id, vector_f32));
                    continue;
                }
            }
            miss_ty.push(ty);
            miss_emb.push(emb);
        }

        if !cache_hit_updates.is_empty() {
            tracing::debug!(
                target: "embed-pipeline",
                cache_hits = cache_hit_updates.len(),
                cache_misses = miss_emb.len(),
                "Applying content-cache hits"
            );
            self.db.update_embeddings_batch(cache_hit_updates)?;
        }

        if miss_emb.is_empty() {
            tracing::info!("Finished processing batch");
            return Ok(());
        }
        let snippet_results = self
            .io
            .get_snippets_batch(miss_emb.clone())
            .await
            .inspect_err(|_e| {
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

        for (ty, (emb, snippet_result)) in miss_ty
            .into_iter()
            .zip(miss_emb.into_iter().zip(snippet_results))
        {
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

        // Send DocMeta to BM25 service instead of full snippets
        if let Some(tx) = &self.bm25_tx {
            let docs_data: Vec<DocData> = valid_data
                .iter()
                .zip(valid_snippets.iter())
                .map(DocData::from_embed_clone)
                .collect();

            tracing::debug!(
                "Sending {} processed snippets to BM25 service",
                docs_data.len()
            );

            if let Err(e) = tx.try_send(bm25_service::Bm25Cmd::IndexBatch { docs: docs_data }) {
                tracing::warn!("BM25 IndexBatch try_send failed: {}", e);
            }
        } else {
            tracing::trace!("BM25 service not configured; skipping sparse indexing for this batch");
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
        let embed_snippets = valid_snippets.clone();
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

        for embedding in &embeddings {
            if embedding.len() != dims {
                return Err(EmbedError::DimensionMismatch {
                    expected: dims,
                    actual: embedding.len(),
                });
            }
        }

        let updates = valid_data
            .iter()
            .zip(embeddings.iter())
            .map(|(embs, embedding)| (embs.id, embedding.clone()))
            .collect::<Vec<_>>();

        tracing::info!("Updating database... ");
        self.db.update_embeddings_batch(updates)?;

        if let (Some(cache), Some(set)) = (&self.content_cache, active_set.as_ref()) {
            let cache_entries = valid_data
                .iter()
                .zip(embeddings.iter())
                .filter_map(|(emb, vector)| {
                    emb.content_key
                        .map(|key| (key, vector.iter().map(|&value| f64::from(value)).collect()))
                })
                .collect::<Vec<_>>();
            if !cache_entries.is_empty() {
                cache
                    .put_batch(set, &cache_entries)
                    .map_err(EmbedError::Database)?;
            }
        }

        tracing::info!("Finished processing batch");
        Ok(())
    }

    fn lookup_content_cache(
        &self,
        data: &[EmbeddingData],
    ) -> Result<HashMap<ContentKey, Vec<f64>>, EmbedError> {
        let Some(cache) = &self.content_cache else {
            return Ok(HashMap::new());
        };
        let set = self.embedding_runtime.current_active_set()?;
        let keys = data
            .iter()
            .filter_map(|emb| emb.content_key)
            .collect::<Vec<_>>();
        if keys.is_empty() {
            return Ok(HashMap::new());
        }
        cache.get_batch(&set, &keys).map_err(EmbedError::Database)
    }
}

#[derive(Debug)]
pub(super) struct BatchCacheSplit {
    pub cache_hit_updates: Vec<(Uuid, Vec<f32>)>,
    pub miss_types: Vec<NodeType>,
    pub miss_data: Vec<EmbeddingData>,
}

pub(super) fn split_batch_by_content_cache(
    types: Vec<NodeType>,
    data: Vec<EmbeddingData>,
    cache_hits: &HashMap<ContentKey, Vec<f64>>,
    expected_dims: usize,
) -> Result<BatchCacheSplit, EmbedError> {
    debug_assert_eq!(types.len(), data.len());

    let mut split = BatchCacheSplit {
        cache_hit_updates: Vec::new(),
        miss_types: Vec::new(),
        miss_data: Vec::new(),
    };

    for (ty, emb) in types.into_iter().zip(data) {
        if let Some(content_key) = emb.content_key {
            if let Some(vector_f64) = cache_hits.get(&content_key) {
                if vector_f64.len() != expected_dims {
                    return Err(EmbedError::DimensionMismatch {
                        expected: expected_dims,
                        actual: vector_f64.len(),
                    });
                }
                let vector_f32: Vec<f32> = vector_f64.iter().map(|&value| value as f32).collect();
                split.cache_hit_updates.push((emb.id, vector_f32));
                continue;
            }
        }
        split.miss_types.push(ty);
        split.miss_data.push(emb);
    }

    Ok(split)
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
    valid_data: &[EmbeddingData],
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
            node_id = %data.id,
            node_name = %data.name,
            file_path = %data.file_path.display(),
            start_byte = data.start_byte,
            end_byte = data.end_byte,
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
