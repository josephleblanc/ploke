#![allow(missing_docs)]
//! Core orchestration: `RagService` and configuration.
//!
//! [`RagService`] is the primary entry point for performing sparse, dense, and hybrid retrieval,
//! as well as assembling a token-budgeted context. It wraps the BM25 actor with timeouts, optional
//! retries/backoff (lenient mode), and exposes strict variants and persistence hooks.
//!
//! Configure behavior via [`RagConfig`], including fusion defaults, dense search parameters, and
//! context assembly policy. For diversity or learning-to-rank experiments, plug in a custom [`Reranker`].
mod unit_tests;
use super::*;
use ploke_core::ItemText;
use ploke_core::rag_types::AssembledContext;
use ploke_db::one_text::group_by_text;
use ploke_embed::indexer::{EmbeddingProcessor, read_all_snippets};
use ploke_embed::runtime::EmbeddingRuntime;
use ploke_io::IoManagerHandle;
#[cfg(feature = "typed_type_graph")]
use std::collections::BTreeSet;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use tracing::trace;

#[derive(Debug, Clone, Copy)]
pub enum RetrievalStrategy {
    Dense,
    Sparse {
        strict: Option<bool>,
    },
    Hybrid {
        rrf: RrfConfig,
        mmr: Option<MmrConfig>,
    },
}
impl Default for RetrievalStrategy {
    fn default() -> Self {
        Self::Hybrid {
            rrf: RrfConfig::default(),
            mmr: None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SearchParams {
    pub ef: usize,
    pub radius: f64,
}

impl Default for SearchParams {
    fn default() -> Self {
        Self {
            ef: 10,
            radius: 10.0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RagConfig {
    pub bm25_timeout_ms: u64,
    pub bm25_retry_backoff_ms: Vec<u64>,
    pub strict_bm25_by_default: bool,
    pub rrf_default: RrfConfig,
    pub mmr_default: Option<MmrConfig>,
    pub score_norm: ScoreNorm,
    pub search_per_type: HashMap<NodeType, SearchParams>,
    pub assembly_policy: AssemblyPolicy,
    pub token_counter: Arc<dyn TokenCounter>,
    pub reranker: Option<Arc<dyn Reranker>>,
    pub type_context: TypeContextConfig,
}

#[derive(Debug, Clone, Copy)]
pub struct TypeContextConfig {
    pub enabled: bool,
    pub max_seed_hits: usize,
    pub max_expanded_hits: usize,
    pub score_factor: f32,
    pub options: TypeContextOptions,
}

impl Default for TypeContextConfig {
    fn default() -> Self {
        Self {
            enabled: cfg!(feature = "typed_type_graph"),
            max_seed_hits: 12,
            max_expanded_hits: 48,
            score_factor: 0.6,
            options: TypeContextOptions {
                max_distance: 4,
                ..TypeContextOptions::default()
            },
        }
    }
}

impl Default for RagConfig {
    fn default() -> Self {
        Self {
            bm25_timeout_ms: crate::BM25_TIMEOUT_MS,
            bm25_retry_backoff_ms: crate::BM25_RETRY_BACKOFF_MS.to_vec(),
            strict_bm25_by_default: false,
            rrf_default: RrfConfig::default(),
            mmr_default: None,
            score_norm: ScoreNorm::default(),
            search_per_type: HashMap::new(),
            assembly_policy: AssemblyPolicy::default(),
            token_counter: Arc::new(crate::context::ApproxCharTokenizer),
            reranker: None,
            type_context: TypeContextConfig::default(),
        }
    }
}

impl RagConfig {
    pub fn params_for(&self, ty: NodeType) -> SearchParams {
        self.search_per_type.get(&ty).copied().unwrap_or_default()
    }
}

/// Optional async reranker for candidate reordering using snippet texts.
#[allow(clippy::type_complexity)]
pub trait Reranker: Send + Sync + std::fmt::Debug {
    fn rerank<'a>(
        &'a self,
        query: &'a str,
        candidates: Vec<(Uuid, String)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<(Uuid, f32)>, RagError>> + Send + 'a>>;
}

#[derive(Debug, Default)]
pub struct NoopReranker;

impl Reranker for NoopReranker {
    fn rerank<'a>(
        &'a self,
        _query: &'a str,
        candidates: Vec<(Uuid, String)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<(Uuid, f32)>, RagError>> + Send + 'a>> {
        Box::pin(async move { Ok(candidates.into_iter().map(|(id, _)| (id, 1.0)).collect()) })
    }
}

/// Names each hit by the first of `items` that has its text. A model can give equal texts slightly different vectors, so
/// each search can have found another item for a text.
fn name_as_first(items: &[ItemText], hits: &mut [(Uuid, f32)]) {
    for (first, others) in group_by_text(items, |item| *item) {
        for (id, _) in &mut *hits {
            if others.iter().any(|item| item.id() == *id) {
                *id = first.id();
            }
        }
    }
}

#[cfg(feature = "typed_type_graph")]
fn type_context_kind(relation: TypeContextRelation) -> TypeContextKind {
    match relation {
        TypeContextRelation::SameResolvedType => TypeContextKind::SameResolvedType,
        TypeContextRelation::UsesTypeNested => TypeContextKind::UsesTypeNested,
        TypeContextRelation::TypeDefinitionImpact => TypeContextKind::TypeDefinitionImpact,
        TypeContextRelation::ImplOfTrait => TypeContextKind::ImplOfTrait,
        TypeContextRelation::ImplSelfType => TypeContextKind::ImplSelfType,
        TypeContextRelation::AliasExpansion => TypeContextKind::AliasExpansion,
        TypeContextRelation::TraitBound => TypeContextKind::TraitBound,
        TypeContextRelation::IteratorSurface => TypeContextKind::IteratorSurface,
        TypeContextRelation::ConstGenericAlias => TypeContextKind::ConstGenericAlias,
    }
}

/// RAG orchestration service.
///
/// This orchestrates hybrid search by combining:
/// - BM25 sparse search served by an in-memory actor
/// - Dense vector search served by the HNSW index in the database
///
/// Notes:
/// - BM25 search will gracefully fall back to dense search if the BM25 index is empty,
///   ensuring callers do not receive empty results due to indexing lag.
/// - Use `hybrid_search` to fuse the results via RRF for robust retrieval.
///
/// See crate tests for end-to-end examples using a fixture database.
#[derive(Debug)]
pub struct RagService {
    db: Arc<Database>,
    dense_embedder: Arc<EmbeddingRuntime>,
    bm_embedder: mpsc::Sender<Bm25Cmd>,
    cfg: RagConfig,
    io: Option<Arc<IoManagerHandle>>,
}

impl RagService {
    fn assemble(
        db: Arc<Database>,
        dense_embedder: Arc<EmbeddingRuntime>,
        bm_embedder: mpsc::Sender<Bm25Cmd>,
        cfg: RagConfig,
        io: Option<Arc<IoManagerHandle>>,
    ) -> Self {
        Self {
            db,
            dense_embedder,
            bm_embedder,
            cfg,
            io,
        }
    }

    /// Construct a new RAG service, starting the BM25 service actor.
    pub fn new(db: Arc<Database>, dense_embedder: Arc<EmbeddingRuntime>) -> Result<Self, RagError> {
        // ensure_tracer_initialized();
        let bm_embedder = bm25_service::start_default(db.clone())?;
        Ok(Self::assemble(
            db,
            dense_embedder,
            bm_embedder,
            RagConfig::default(),
            None,
        ))
    }

    /// Construct with explicit configuration (no IoManager).
    pub fn new_with_config(
        db: Arc<Database>,
        dense_embedder: Arc<EmbeddingRuntime>,
        cfg: RagConfig,
    ) -> Result<Self, RagError> {
        let bm_embedder = bm25_service::start_default(db.clone())?;
        Ok(Self::assemble(db, dense_embedder, bm_embedder, cfg, None))
    }

    /// Construct with an IoManager and default configuration.
    pub fn new_with_io(
        db: Arc<Database>,
        dense_embedder: Arc<EmbeddingRuntime>,
        io: IoManagerHandle,
    ) -> Result<Self, RagError> {
        let bm25 = bm25_service::start_default(db.clone())?;
        Self::new_full(db, dense_embedder, io, RagConfig::default(), bm25)
    }

    /// Construct with an IoManager, explicit configuration and a running BM25 service. Pass the service
    /// that the indexer fills, or searches will not see what was indexed.
    pub fn new_full(
        db: Arc<Database>,
        dense_embedder: Arc<EmbeddingRuntime>,
        io: IoManagerHandle,
        cfg: RagConfig,
        bm25: mpsc::Sender<Bm25Cmd>,
    ) -> Result<Self, RagError> {
        Ok(Self::assemble(
            db,
            dense_embedder,
            bm25,
            cfg,
            Some(Arc::new(io)),
        ))
    }

    /// Construct with both IoManager and rebuild avgld from db contents.
    pub fn new_rebuilt(
        db: Arc<Database>,
        dense_embedder: Arc<EmbeddingRuntime>,
        io: IoManagerHandle,
        cfg: RagConfig,
    ) -> Result<Self, RagError> {
        let bm_embedder = bm25_service::start_rebuilt(db.clone())?;
        Ok(Self::assemble(
            db,
            dense_embedder,
            bm_embedder,
            cfg,
            Some(Arc::new(io)),
        ))
    }

    /// Why searches add no related items although the configuration asks for them, or `None` if they can.
    ///
    /// Indexing, loading and removing crates change what the database holds, so it is asked each time.
    pub fn type_context_gap(&self) -> Result<Option<TypeLinkGap>, RagError> {
        if !self.cfg.type_context.enabled {
            return Ok(None);
        }
        Ok(self.db.type_link_gap()?)
    }

    /// Convenience constructor for tests with an in-memory database and mock embedder.
    pub fn new_mock() -> Self {
        let db = Arc::new(ploke_db::Database::init_with_schema().expect("init test db"));
        let dense_embedder = Arc::new(ploke_embed::runtime::EmbeddingRuntime::with_default_set(
            ploke_embed::indexer::EmbeddingProcessor::new_mock(),
        ));
        let bm_embedder = bm25_service::start_default(db.clone()).expect("start bm25");
        Self::assemble(db, dense_embedder, bm_embedder, RagConfig::default(), None)
    }

    /// The best `count` hits, each of another text. A file that is a module in several places has the same text in several
    /// items, and without this they would take the places of other texts. Of equal scores the lowest ID comes first, so
    /// the same item stands for a text in each search.
    fn best_texts(
        &self,
        mut hits: Vec<(Uuid, f32)>,
        count: usize,
    ) -> Result<Vec<(Uuid, f32)>, RagError> {
        hits.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        self.other_texts(&[], &hits, count, |_| true)
    }

    /// The first `count` of `hits` whose text is not that of an earlier one, or of one in `known`. `is_wanted` gets the
    /// text, or `None` if there is no such item.
    fn other_texts(
        &self,
        known: &[(Uuid, f32)],
        hits: &[(Uuid, f32)],
        count: usize,
        is_wanted: impl Fn(Option<&ItemText>) -> bool,
    ) -> Result<Vec<(Uuid, f32)>, RagError> {
        let read = |hits: &[(Uuid, f32)]| {
            let ids = hits.iter().map(|(id, _)| *id).collect();
            let items = self.db.get_item_texts_ordered(ids);
            items.map_err(|e| RagError::Search(e.to_string()))
        };
        let mut items = read(known)?;
        // Of many hits only the first are read, unless nearly all are the same text
        let (mut start, mut end) = (0, 0);
        loop {
            end = (end * 2).max(count * 2).min(hits.len());
            items.extend(read(&hits[start..end])?);
            start = end;
            let groups = group_by_text(&items, |item| *item);
            let copies = groups.iter().flat_map(|(_, others)| others);
            let copies: HashSet<Uuid> = copies.map(|item| item.id()).collect();
            let by_id: HashMap<Uuid, &ItemText> =
                items.iter().map(|item| (item.id(), item)).collect();
            let found = hits[..end]
                .iter()
                .filter(|(id, _)| !copies.contains(id) && is_wanted(by_id.get(id).copied()));
            let found: Vec<_> = found.take(count).copied().collect();
            if found.len() == count || end == hits.len() {
                return Ok(found);
            }
        }
    }

    /// Joins the results of both searches, with one item for each text.
    fn fuse(
        &self,
        keyword: &[(Uuid, f32)],
        mut dense: Vec<(Uuid, f32)>,
        count: usize,
        config: &RrfConfig,
    ) -> Result<Vec<(Uuid, f32)>, RagError> {
        let known: HashSet<Uuid> = keyword.iter().map(|(id, _)| *id).collect();
        let new = dense.iter().map(|(id, _)| *id);
        let new = new.filter(|id| !known.contains(id));
        let ids = keyword.iter().map(|(id, _)| *id).chain(new).collect();
        let items = self.db.get_item_texts_ordered(ids);
        let items = items.map_err(|e| RagError::Search(e.to_string()))?;
        name_as_first(&items, &mut dense);
        let mut fused = rrf_fuse(keyword, &dense, config);
        fused.truncate(count);
        Ok(fused)
    }

    /// Execute a BM25 search against the in-memory sparse index.
    ///
    /// Lenient mode: if the BM25 index is not ready or empty, this method may fall back to dense search.
    /// Returns a Vec of (document_id, score) pairs sorted by relevance.
    #[instrument(skip(self, query), fields(query_len = %query.len(), top_k = top_k, strict = false, timeout_ms = BM25_TIMEOUT_MS))]
    pub async fn search_bm25(
        &self,
        query: &str,
        top_k: usize,
        scope: RetrievalScope,
    ) -> Result<Vec<(Uuid, f32)>, RagError> {
        let mut attempts: usize = 0;

        loop {
            attempts += 1;

            let status_opt = match self.bm25_status().await {
                Ok(s) => Some(s),
                Err(e) => {
                    debug!("bm25_status check failed: {:?}", e);
                    None
                }
            };

            let (tx, rx) = oneshot::channel();
            self.bm_embedder
                .send(Bm25Cmd::Search {
                    query: query.to_string(),
                    top_k: usize::MAX,
                    scope,
                    resp: tx,
                })
                .await
                .map_err(|e| {
                    RagError::Channel(format!(
                        "failed to send BM25 search command (len={}, top_k={}): {}",
                        query.len(),
                        top_k,
                        e
                    ))
                })?;

            let res = match timeout(Duration::from_millis(self.cfg.bm25_timeout_ms), rx).await {
                Ok(Ok(r)) => r,
                Ok(Err(recv_err)) => {
                    return Err(RagError::Channel(format!(
                        "BM25 search response channel closed (len={}, top_k={}): {}",
                        query.len(),
                        top_k,
                        recv_err
                    )));
                }
                Err(_) => {
                    return Err(RagError::Channel(format!(
                        "timeout waiting for BM25 search ({} ms)",
                        self.cfg.bm25_timeout_ms
                    )));
                }
            };

            if !res.is_empty() {
                let res = self.best_texts(res, top_k)?;
                debug!(
                    bm25_results = res.len(),
                    attempts = attempts,
                    "BM25 search succeeded"
                );
                return Ok(res);
            }

            // Decide retry/fallback based on status.
            let mut fallback_used = false;
            let should_retry = matches!(
                status_opt,
                Some(Bm25Status::Uninitialized) | Some(Bm25Status::Building)
            ) && attempts <= self.cfg.bm25_retry_backoff_ms.len();

            if should_retry {
                let backoff = self.cfg.bm25_retry_backoff_ms[attempts - 1];
                debug!(attempts = attempts, bm25_results = 0, bm25_status = ?status_opt, backoff_ms = backoff, "BM25 empty; retrying after backoff");
                sleep(Duration::from_millis(backoff)).await;
                continue;
            }

            let use_fallback = !matches!(status_opt, Some(Bm25Status::Ready { docs }) if docs > 0);

            if use_fallback {
                fallback_used = true;
                debug!(bm25_results = 0, bm25_status = ?status_opt, attempts = attempts, fallback_used = fallback_used, "BM25 not ready/empty; falling back to dense search");
                let dense_list = self.search(query, top_k, scope).await.map_err(|e| {
                    RagError::Embed(format!(
                        "dense search failed during BM25 fallback (len={}, top_k={}): {:?}",
                        query.len(),
                        top_k,
                        e
                    ))
                })?;
                debug!(dense_results = dense_list.len(), "Dense fallback complete");
                return Ok(dense_list);
            } else {
                debug!(bm25_results = 0, bm25_status = ?status_opt, attempts = attempts, fallback_used = fallback_used, "BM25 ready but returned 0 results; not falling back");
                return Ok(res);
            }
        }
    }

    /// Trigger a rebuild of the BM25 sparse index from the database.
    ///
    /// With an IoManager the index covers each item's code, otherwise its name only. This returns once
    /// the code is read and the command is queued; use [`Self::bm25_status`] to wait for the index.
    #[instrument(skip(self))]
    pub async fn bm25_rebuild(&self) -> Result<(), RagError> {
        let snippets = match &self.io {
            Some(io) => read_all_snippets(&self.db, io)
                .await
                .map_err(|e| RagError::Embed(e.to_string()))?,
            None => Default::default(),
        };
        match self.bm_embedder.try_send(Bm25Cmd::Rebuild { snippets }) {
            Ok(()) => {
                debug!("BM25 rebuild command sent");
                Ok(())
            }
            Err(mpsc::error::TrySendError::Full(_)) => Err(RagError::Channel(
                "failed to send BM25 rebuild command: mailbox is full".to_string(),
            )),
            Err(mpsc::error::TrySendError::Closed(_)) => Err(RagError::Channel(
                "failed to send BM25 rebuild command: mailbox is closed".to_string(),
            )),
        }
    }

    /// Query BM25 actor for current status with a client-side timeout.
    #[instrument(skip(self), fields(timeout_ms = BM25_TIMEOUT_MS))]
    pub async fn bm25_status(&self) -> Result<Bm25Status, RagError> {
        self.bm25_status_with_timeout(Duration::from_millis(self.cfg.bm25_timeout_ms))
            .await
    }

    /// Query BM25 actor for current status with a caller-supplied timeout.
    ///
    /// Long-running setup paths may have just queued a rebuild and need to wait
    /// behind that rebuild rather than treating the normal interactive timeout
    /// as a fatal actor failure.
    #[instrument(skip(self), fields(timeout_ms = timeout_duration.as_millis()))]
    pub async fn bm25_status_with_timeout(
        &self,
        timeout_duration: Duration,
    ) -> Result<Bm25Status, RagError> {
        let deadline = tokio::time::Instant::now() + timeout_duration;
        let (tx, rx) = oneshot::channel();
        tracing::info!(
            target: "ploke_rag::bm25_freshness",
            timeout_ms = timeout_duration.as_millis() as u64,
            "bm25_status_send_start"
        );
        let send_started = std::time::Instant::now();
        match tokio::time::timeout_at(
            deadline,
            self.bm_embedder.send(Bm25Cmd::Status { resp: tx }),
        )
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                return Err(RagError::Channel(format!(
                    "failed to send BM25 status command: {err}"
                )));
            }
            Err(_) => {
                return Err(RagError::Channel(format!(
                    "timeout sending BM25 status command ({} ms)",
                    timeout_duration.as_millis()
                )));
            }
        }
        tracing::info!(
            target: "ploke_rag::bm25_freshness",
            send_ms = send_started.elapsed().as_millis() as u64,
            "bm25_status_send_done"
        );

        let response_started = std::time::Instant::now();
        match tokio::time::timeout_at(deadline, rx).await {
            Ok(Ok(Ok(status))) => {
                tracing::info!(
                    target: "ploke_rag::bm25_freshness",
                    response_ms = response_started.elapsed().as_millis() as u64,
                    status = ?status,
                    "bm25_status_response_done"
                );
                Ok(status)
            }
            Ok(Ok(Err(db_err))) => {
                tracing::info!(
                    target: "ploke_rag::bm25_freshness",
                    response_ms = response_started.elapsed().as_millis() as u64,
                    error = %db_err,
                    "bm25_status_response_db_error"
                );
                Err(RagError::Db(db_err))
            }
            Ok(Err(recv_err)) => {
                tracing::info!(
                    target: "ploke_rag::bm25_freshness",
                    response_ms = response_started.elapsed().as_millis() as u64,
                    error = %recv_err,
                    "bm25_status_response_channel_closed"
                );
                Err(RagError::Channel(format!(
                    "BM25 status response channel closed: {}",
                    recv_err
                )))
            }
            Err(_) => {
                tracing::info!(
                    target: "ploke_rag::bm25_freshness",
                    response_ms = response_started.elapsed().as_millis() as u64,
                    timeout_ms = timeout_duration.as_millis() as u64,
                    "bm25_status_response_timeout"
                );
                Err(RagError::Channel(format!(
                    "timeout waiting for BM25 status ({} ms)",
                    timeout_duration.as_millis()
                )))
            }
        }
    }

    /// Save BM25 sidecar state to path via actor with timeout.
    #[instrument(skip(self, path), fields(timeout_ms = BM25_TIMEOUT_MS))]
    pub async fn bm25_save<P: AsRef<std::path::Path> + Send>(
        &self,
        path: P,
    ) -> Result<(), RagError> {
        let (tx, rx) = oneshot::channel();
        self.bm_embedder
            .send(Bm25Cmd::Save {
                path: path.as_ref().to_path_buf(),
                resp: tx,
            })
            .await
            .map_err(|e| RagError::Channel(format!("failed to send BM25 save command: {}", e)))?;
        match timeout(Duration::from_millis(self.cfg.bm25_timeout_ms), rx).await {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(Ok(Err(db_err))) => Err(RagError::Db(db_err)),
            Ok(Err(recv_err)) => Err(RagError::Channel(format!(
                "BM25 save response channel closed: {}",
                recv_err
            ))),
            Err(_) => Err(RagError::Channel(format!(
                "timeout waiting for BM25 save ({} ms)",
                self.cfg.bm25_timeout_ms
            ))),
        }
    }

    /// Load BM25 state from path via actor with timeout.
    #[instrument(skip(self, path), fields(timeout_ms = BM25_TIMEOUT_MS))]
    pub async fn bm25_load<P: AsRef<std::path::Path> + Send>(
        &self,
        path: P,
    ) -> Result<(), RagError> {
        let (tx, rx) = oneshot::channel();
        self.bm_embedder
            .send(Bm25Cmd::Load {
                path: path.as_ref().to_path_buf(),
                resp: tx,
            })
            .await
            .map_err(|e| RagError::Channel(format!("failed to send BM25 load command: {}", e)))?;
        match timeout(Duration::from_millis(self.cfg.bm25_timeout_ms), rx).await {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(Ok(Err(db_err))) => Err(RagError::Db(db_err)),
            Ok(Err(recv_err)) => Err(RagError::Channel(format!(
                "BM25 load response channel closed: {}",
                recv_err
            ))),
            Err(_) => Err(RagError::Channel(format!(
                "timeout waiting for BM25 load ({} ms)",
                self.cfg.bm25_timeout_ms
            ))),
        }
    }

    /// Execute a BM25 search in strict mode: no dense fallback.
    /// Returns error if the index is Uninitialized/Building/Empty when results are empty.
    #[instrument(skip(self, query), fields(query_len = %query.len(), top_k = top_k, strict = true, timeout_ms = BM25_TIMEOUT_MS))]
    pub async fn search_bm25_strict(
        &self,
        query: &str,
        top_k: usize,
        scope: RetrievalScope,
    ) -> Result<Vec<(Uuid, f32)>, RagError> {
        let status = self.bm25_status().await?;

        let (tx, rx) = oneshot::channel();
        self.bm_embedder
            .send(Bm25Cmd::Search {
                query: query.to_string(),
                top_k: usize::MAX,
                scope,
                resp: tx,
            })
            .await
            .map_err(|e| {
                RagError::Channel(format!(
                    "failed to send BM25 search command (len={}, top_k={}): {}",
                    query.len(),
                    top_k,
                    e
                ))
            })?;

        let res = match timeout(Duration::from_millis(self.cfg.bm25_timeout_ms), rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(recv_err)) => {
                return Err(RagError::Channel(format!(
                    "BM25 search response channel closed (len={}, top_k={}): {}",
                    query.len(),
                    top_k,
                    recv_err
                )));
            }
            Err(_) => {
                return Err(RagError::Channel(format!(
                    "timeout waiting for BM25 search ({} ms)",
                    self.cfg.bm25_timeout_ms
                )));
            }
        };

        if !res.is_empty() {
            let res = self.best_texts(res, top_k)?;
            debug!(bm25_results = res.len(), "BM25 strict search succeeded");
            return Ok(res);
        }

        match status {
            Bm25Status::Uninitialized | Bm25Status::Building => {
                Err(RagError::Search("bm25 index not ready".to_string()))
            }
            Bm25Status::Empty | Bm25Status::Ready { docs: 0 } => {
                Err(RagError::Search("bm25 index empty".to_string()))
            }
            Bm25Status::Error(msg) => Err(RagError::Search(format!("bm25 error state: {}", msg))),
            Bm25Status::Ready { docs: _ } => {
                debug!("BM25 strict: Ready but query returned 0 results");
                Ok(res)
            }
        }
    }

    /// Perform a dense search using the HNSW index in the database.
    /// Returns a Vec of (snippet_id, score) pairs sorted by relevance.
    #[instrument(skip(self, query), fields(query_len = %query.len(), top_k = top_k))]
    pub async fn search(
        &self,
        query: &str,
        top_k: usize,
        scope: RetrievalScope,
    ) -> Result<Vec<(Uuid, f32)>, ploke_error::Error> {
        // Generate embedding for the query
        let embeddings = self
            .dense_embedder
            .generate_embeddings(vec![query.to_string()])
            .await?;

        let query_embedding = embeddings
            .into_iter()
            .next()
            .ok_or_else(|| RagError::Embed("failed to generate query embedding".to_string()))?;

        // Collect results from all node types including methods
        let node_types = NodeType::primary_and_assoc_nodes();
        let kinds = node_types.map(|ty| {
            let params = self.cfg.params_for(ty);
            KindSearch {
                ty,
                ef: params.ef,        // Configurable ef value
                max_hits: usize::MAX, // Copies of a text do not count
            }
        });
        let embedding_set = self.db.with_active_set(|set| set.clone())?;
        let found = self.db.search_similar_kinds(
            &embedding_set,
            &kinds,
            scope,
            query_embedding,
            top_k * 8,
            // radius: params.radius, // Configurable radius value
            Some(100.0), // Configurable radius value
        )?;

        // Convert distance to similarity score (lower distance = higher similarity)
        let hits = found.into_iter().flatten();
        let hits = hits.map(|hit| (hit.id, 1.0 - hit.distance as f32));
        Ok(self.best_texts(hits.collect(), top_k)?)
    }

    #[cfg(feature = "typed_type_graph")]
    fn expand_hits_with_type_context(
        &self,
        hits: &[(Uuid, f32)],
        scope: RetrievalScope,
    ) -> Result<(Vec<(Uuid, f32)>, HashMap<Uuid, TypeContextInfo>), RagError> {
        let cfg = self.cfg.type_context;
        if !cfg.enabled || cfg.max_seed_hits == 0 || cfg.max_expanded_hits == 0 || hits.is_empty() {
            return Ok((hits.to_vec(), HashMap::new()));
        }
        if let Some(gap) = self.type_context_gap()? {
            tracing::warn!("no related items are added to this search: {gap}");
            return Ok((hits.to_vec(), HashMap::new()));
        }

        let mut scores: HashMap<Uuid, f32> = HashMap::with_capacity(
            hits.len()
                + cfg
                    .max_seed_hits
                    .saturating_mul(cfg.max_expanded_hits.min(8)),
        );
        for &(id, score) in hits {
            scores.entry(id).or_insert(score);
        }

        let mut expanded_scores: HashMap<Uuid, f32> = HashMap::new();
        let mut expanded_context: HashMap<Uuid, TypeContextInfo> = HashMap::new();
        let seed_hits = &hits[..hits.len().min(cfg.max_seed_hits)];
        let seed_ids: Vec<Uuid> = seed_hits.iter().map(|(id, _)| *id).collect();
        let owner_terminal_targets: HashSet<Uuid> = self
            .db
            .type_targets_reachable_from_owners(&seed_ids)?
            .into_iter()
            .map(|target| target.target_id)
            .collect();
        let seeds = seed_ids
            .iter()
            .map(|id| [TypeContextSeed::Owner(*id), TypeContextSeed::Target(*id)]);
        let seeds: Vec<_> = seeds.flatten().collect();
        let found = self.db.expand_type_contexts(&seeds, cfg.options)?;
        // A field or a parameter has no code of its own, so its item is shown.
        let parts = found.iter().flatten().map(|candidate| candidate.node_id);
        let parts: BTreeSet<_> = parts.collect();
        let items = self.db.items_of_parts(&parts)?;
        // Types lead to other packages too, where this search may not go.
        let in_scope = match scope.namespace_filter() {
            Some(namespace) => self.db.ids_in_crate(&parts, namespace)?,
            None => parts,
        };
        for (&(seed_id, seed_score), found) in seed_hits.iter().zip(found.chunks(2)) {
            for found in found {
                for candidate in found {
                    let id = candidate.node_id;
                    if !in_scope.contains(&id) {
                        continue;
                    }
                    let node_id = items.get(&id).copied().unwrap_or(id);
                    if node_id == seed_id || scores.contains_key(&node_id) {
                        continue;
                    }

                    let distance = candidate.distance.max(1) as f32;
                    let derived_score = seed_score * cfg.score_factor / distance;
                    expanded_scores
                        .entry(node_id)
                        .and_modify(|score| *score = score.max(derived_score))
                        .or_insert(derived_score);
                    expanded_context
                        .entry(node_id)
                        .and_modify(|existing| {
                            if candidate.distance < existing.distance {
                                *existing = TypeContextInfo {
                                    seed_id,
                                    relation: type_context_kind(candidate.relation),
                                    distance: candidate.distance,
                                };
                            }
                        })
                        .or_insert(TypeContextInfo {
                            seed_id,
                            relation: type_context_kind(candidate.relation),
                            distance: candidate.distance,
                        });
                }
            }
        }

        if expanded_scores.is_empty() {
            return Ok((hits.to_vec(), HashMap::new()));
        }

        let mut expanded: Vec<(Uuid, f32)> = expanded_scores.into_iter().collect();
        expanded.sort_by(|(left_id, left_score), (right_id, right_score)| {
            match owner_terminal_targets
                .contains(right_id)
                .cmp(&owner_terminal_targets.contains(left_id))
            {
                std::cmp::Ordering::Equal => match right_score
                    .partial_cmp(left_score)
                    .unwrap_or(std::cmp::Ordering::Equal)
                {
                    std::cmp::Ordering::Equal => left_id.as_bytes().cmp(right_id.as_bytes()),
                    other => other,
                },
                other => other,
            }
        });

        // What has no code to show, or a text that is there already, does not count for the limit.
        let has_code =
            |item: Option<&ItemText>| item.is_some_and(|item| !matches!(item, ItemText::Docs(_)));
        let expanded = self.other_texts(hits, &expanded, cfg.max_expanded_hits, has_code)?;

        let shown: HashSet<Uuid> = expanded.iter().map(|(id, _)| *id).collect();
        expanded_context.retain(|id, _| shown.contains(id));
        let merged = [hits, expanded.as_slice()].concat();
        Ok((merged, expanded_context))
    }

    #[cfg(not(feature = "typed_type_graph"))]
    fn expand_hits_with_type_context(
        &self,
        hits: &[(Uuid, f32)],
        _scope: RetrievalScope,
    ) -> Result<(Vec<(Uuid, f32)>, HashMap<Uuid, TypeContextInfo>), RagError> {
        Ok((hits.to_vec(), HashMap::new()))
    }

    /// High-level API: retrieve and assemble a context using the chosen strategy and budget.
    /// Uses configured defaults (policy, tokenizer, strict bm25) unless overridden by the strategy.
    #[instrument(skip(self, query, budget, strategy), fields(query_len = %query.len(), top_k = top_k))]
    pub async fn get_context(
        &self,
        query: &str,
        top_k: usize,
        budget: &TokenBudget,
        strategy: &RetrievalStrategy,
        scope: RetrievalScope,
    ) -> Result<AssembledContext, RagError> {
        // 1) Retrieve hits according to strategy
        let hits: Vec<(Uuid, f32)> = match strategy {
            RetrievalStrategy::Dense => self
                .search(query, top_k, scope)
                .await
                .map_err(|e| RagError::Embed(format!("dense search failed: {:?}", e)))?,
            RetrievalStrategy::Sparse { strict } => {
                let use_strict = strict.unwrap_or(self.cfg.strict_bm25_by_default);
                if use_strict {
                    self.search_bm25_strict(query, top_k, scope).await?
                } else {
                    self.search_bm25(query, top_k, scope).await?
                }
            }
            RetrievalStrategy::Hybrid { rrf, mmr } => {
                let bm25_fut = self.search_bm25(query, top_k, scope);
                let dense_fut = self.search(query, top_k, scope);
                let (bm25_res, dense_res) = tokio::join!(bm25_fut, dense_fut);
                let bm25_list = bm25_res?;
                let dense_list = dense_res
                    .map_err(|e| RagError::Embed(format!("dense search failed: {:?}", e)))?;
                let fused = self.fuse(&bm25_list, dense_list, top_k, rrf)?;
                if let Some(mcfg) = mmr {
                    // Optional diversity re-ranking based on embeddings; default to no-embeddings map.
                    let embed_map: HashMap<Uuid, Vec<f32>> = HashMap::new();

                    mmr_select(&fused, top_k, &embed_map, mcfg)
                } else {
                    fused
                }
            }
        };

        let (hits, type_context) = self.expand_hits_with_type_context(&hits, scope)?;

        // Optional reranker: requires IoManager to fetch texts
        let final_hits: Vec<(Uuid, f32)> = if let Some(rr) = &self.cfg.reranker {
            let io = self
                .io
                .as_ref()
                .ok_or_else(|| {
                    RagError::Search("IoManagerHandle not configured for reranking".to_string())
                })?
                .clone();

            // Fetch texts for candidates
            let items = self
                .db
                .get_item_texts_ordered(hits.iter().map(|(id, _)| *id).collect())
                .map_err(|e| RagError::Embed(e.to_string()))?;
            let ids: Vec<Uuid> = items.iter().map(|item| item.id()).collect();
            let texts = io
                .read_items(items)
                .await
                .map_err(|e| RagError::Search(format!("read_items failed for rerank: {:?}", e)))?;
            let mut cand: Vec<(Uuid, String)> = Vec::new();
            for (id, res) in ids.into_iter().zip(texts) {
                match res {
                    Ok(s) => cand.push((id, s)),
                    Err(e) => {
                        if self.cfg.assembly_policy.strict_io {
                            return Err(RagError::Search(format!(
                                "IO error during rerank snippet fetch: {:?}",
                                e
                            )));
                        }
                    }
                }
            }
            rr.rerank(query, cand).await?
        } else {
            hits
        };

        // 2) Assemble context
        let io = self
            .io
            .as_ref()
            .ok_or_else(|| RagError::Search("IoManagerHandle not configured".to_string()))?
            .clone();

        assemble_context_with_type_context(
            query,
            &final_hits,
            budget,
            &self.cfg.assembly_policy,
            &*self.cfg.token_counter,
            &self.db,
            &io,
            &type_context,
        )
        .await
    }

    /// Perform a hybrid search (BM25 + dense).
    ///
    /// Strict mode: if the dense search fails, propagate an error (do not silently fall back).
    /// Runs BM25 and dense searches concurrently, fuses results using Reciprocal Rank Fusion (RRF),
    /// and returns the top_k results ordered by fused score (higher = better).
    #[instrument(skip(self, query), fields(query_len = %query.len(), top_k = top_k))]
    pub async fn hybrid_search(
        &self,
        query: &str,
        top_k: usize,
        scope: RetrievalScope,
    ) -> Result<Vec<(Uuid, f32)>, RagError> {
        // Kick off both searches concurrently.
        let bm25_fut = self.search_bm25(query, top_k, scope);
        let dense_fut = self.search(query, top_k, scope);

        let (bm25_res, dense_res) = tokio::join!(bm25_fut, dense_fut);

        // Propagate BM25 errors as-is.
        let bm25_list = bm25_res?;

        // Dense errors are mapped to RagError::Embed since we're in strict mode.
        let dense_list =
            dense_res.map_err(|e| RagError::Embed(format!("dense search failed: {:?}", e)))?;

        // Fuse with configurable, weighted RRF and stable UUID tie-breaking.
        let out = self.fuse(&bm25_list, dense_list, top_k, &RrfConfig::default())?;

        debug!("Hybrid search returning {} fused results", out.len());
        Ok(out)
    }
}
