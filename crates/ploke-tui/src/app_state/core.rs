use chrono::Utc;
use itertools::Itertools as _;
use ploke_core::file_hash::LargeFilePolicy;
use ploke_core::{ArcStr, CrateId, CrateInfo, TrackingHash, WorkspaceInfo, WorkspaceRoots};
use ploke_error::DomainError;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use uuid::Uuid;

use crate::llm::LLMParameters;
use crate::llm::registry::user_prefs::RegistryPrefs;
use crate::llm::router_only::RouterVariants;
use crate::llm::{ModelId, ModelKey};
use crate::user_config::{
    ChatPolicy, CommandStyle, CtxPrefs, EmbeddingConfig, LocalEmbeddingTuning,
    MessageVerbosityProfile, MessageVerbosityProfiles, RagUserConfig, UserConfig,
};
use crate::utils::parse_errors::FlattenedParserDiagnostic;
use crate::utils::path_scoping::WriteScope;
use crate::{RagEvent, chat_history::ChatHistory};
use ploke_db::Database;
use ploke_embed::indexer::{IndexerCommand, IndexerTask, IndexingStatus};
use ploke_embed::runtime::EmbeddingRuntime;
use ploke_io::path_policy::{PathPolicy, SymlinkPolicy};
use ploke_io::{IoManagerHandle, NsWriteSnippetData, PatchApplyOptions};
use ploke_rag::{RagService, TokenBudget};
use ploke_transform::transform::CrateChange;
use syn_parser::{
    KnownPackages,
    parser::{
        Lost, UnreadFile,
        std_source::{StdMaker, StdRecords},
    },
};
use tokio::sync::{Mutex, RwLock, mpsc, watch};

#[derive(Debug)]
pub struct AppState {
    pub chat: ChatState,
    pub config: ConfigState,
    pub system: SystemState,
    // TODO:multi-router 2025-12-15
    // Add router field for <dyn Router> or wrapper type or something

    // crate-external processes
    pub indexing_state: RwLock<Option<IndexingStatus>>,
    pub indexer_task: Option<Arc<IndexerTask>>,
    /// What the runs of the indexer that go on or wait are to do. `None` until the first one.
    pub indexing_control: Arc<Mutex<Option<watch::Sender<IndexerCommand>>>>,

    pub db: Arc<Database>,
    pub embedder: Arc<EmbeddingRuntime>,
    pub io_handle: IoManagerHandle,

    // In-memory registry for staged code-edit proposals (M1), keyed by proposal_id.
    pub proposals: RwLock<HashMap<Uuid, EditProposal>>,
    // In-memory registry for staged file-creation proposals
    pub create_proposals: RwLock<HashMap<Uuid, CreateProposal>>,

    // RAG stuff
    pub rag: Option<Arc<ploke_rag::RagService>>,
    pub budget: TokenBudget,
    // pub rag_tx: mpsc::Sender<RagEvent>,
}

#[derive(Debug, Default)]
pub struct ChatState(pub RwLock<ChatHistory>);

impl ChatState {
    pub fn new(history: ChatHistory) -> Self {
        ChatState(RwLock::new(history))
    }
}

impl std::ops::Deref for ChatState {
    type Target = RwLock<ChatHistory>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[derive(Debug, Default)]
pub struct ConfigState(RwLock<RuntimeConfig>);

impl ConfigState {
    pub fn new<C: Into<RuntimeConfig>>(config: C) -> Self {
        ConfigState(RwLock::new(config.into()))
    }
}

impl std::ops::Deref for ConfigState {
    type Target = RwLock<RuntimeConfig>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[derive(Debug, Default)]
pub struct SystemState(RwLock<SystemStatus>, KnownPackages, Told);

/// Why there is no record of the standard library, as the user has been told. It is the same for each package and scan.
type Told = std::sync::Mutex<BTreeSet<UnreadFile>>;

impl SystemState {
    pub fn new(status: SystemStatus) -> Self {
        SystemState(
            RwLock::new(status),
            KnownPackages::default(),
            Told::default(),
        )
    }

    /// Uses the records of the standard library and of outside packages in the cache of the user. `maker` makes those that
    /// are missing.
    pub fn with_std_of_user(self, maker: StdMaker) -> Self {
        match StdRecords::of_user() {
            Some(records) => {
                let packages = records.folder().with_file_name("packages");
                self.with_std(records.made_by(maker))
                    .with_packages(packages)
            }
            None => self,
        }
    }

    /// Uses the records of outside packages in this folder.
    pub fn with_packages(self, folder: PathBuf) -> Self {
        Self(self.0, self.1.with_records(folder), self.2)
    }

    pub fn with_std(self, records: StdRecords) -> Self {
        Self(self.0, self.1.with_std(records), self.2)
    }

    /// Takes out of `change` what the user knows already about the standard library.
    pub(crate) fn drop_told(&self, change: &mut CrateChange) {
        let mut told = self.2.lock().expect("no thread stops in between");
        let files = &mut change.unread_files;
        files.retain(|file| file.lost != Lost::StdTypes || told.insert(file.clone()));
    }

    /// The packages that the loaded crates depend on, as the last scan has read them.
    pub fn known_packages(&self) -> &KnownPackages {
        &self.1
    }
    #[cfg(feature = "test_harness")]
    pub async fn set_crate_focus_for_test(&self, p: std::path::PathBuf) {
        let mut guard = self.0.write().await;
        guard.set_focus_from_root(p);
    }
    #[cfg(feature = "test_harness")]
    pub async fn crate_focus_for_test(&self) -> Option<std::path::PathBuf> {
        let guard = self.0.read().await;
        guard.focused_crate_root()
    }
    #[cfg(feature = "test_harness")]
    pub async fn loaded_workspace_root_for_test(&self) -> Option<std::path::PathBuf> {
        let guard = self.0.read().await;
        guard.loaded_workspace_root()
    }
    #[cfg(feature = "test_harness")]
    pub async fn loaded_workspace_member_roots_for_test(&self) -> Vec<std::path::PathBuf> {
        let guard = self.0.read().await;
        guard.loaded_workspace_member_roots()
    }
    #[cfg(feature = "test_harness")]
    pub async fn workspace_freshness_for_test(
        &self,
    ) -> Vec<(std::path::PathBuf, WorkspaceFreshness)> {
        let guard = self.0.read().await;
        let Some(loaded_workspace) = guard.loaded_workspace.as_ref() else {
            return Vec::new();
        };
        loaded_workspace
            .members
            .crates
            .iter()
            .filter_map(|info| {
                guard
                    .workspace_freshness(*&info.id)
                    .map(|freshness| (info.root_path.clone(), freshness))
            })
            .collect()
    }
    #[cfg(feature = "test_harness")]
    pub async fn set_pwd_for_test(&self, pwd: PathBuf) {
        let mut guard = self.0.write().await;
        guard.pwd = pwd;
    }
    pub async fn init_pwd(self, pwd: PathBuf) -> Self {
        let mut guard = self.0.write().await;
        guard.pwd = pwd;
        drop(guard);
        self
    }

    // Note: is_stale_err has been moved to AppState to use the transaction pattern

    // Direct read/write methods are removed. Use AppState::with_system_read() or
    // AppState::with_system_txn() instead for compile-time lock safety.
}

#[derive(Debug)]
pub struct IndexingState(Arc<Mutex<IndexingStatus>>);

impl IndexingState {
    pub fn new(status: IndexingStatus) -> Self {
        IndexingState(Arc::new(Mutex::new(status)))
    }
}

impl std::ops::Deref for IndexingState {
    type Target = Arc<Mutex<IndexingStatus>>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

// Editing configuration for M1 safe-editing pipeline
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub enum PreviewMode {
    #[default]
    CodeBlock,
    Diff,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EditingConfig {
    pub preview_mode: PreviewMode,
    pub auto_confirm_edits: bool,
    pub max_preview_lines: usize,
    pub patch_cfg: PatchApplyOptions,
    pub large_file_policy: LargeFilePolicy,
}

impl Default for EditingConfig {
    fn default() -> Self {
        Self {
            preview_mode: PreviewMode::CodeBlock,
            auto_confirm_edits: false,
            max_preview_lines: 300,
            large_file_policy: Default::default(),
            patch_cfg: Default::default(),
        }
    }
}

use super::*;
use crate::tools::ToolVerbosity;
use crate::user_config::ToolingConfig;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeConfig {
    pub llm_params: LLMParameters,
    pub model_registry: RegistryPrefs,
    pub active_model: ModelId,
    #[serde(default)]
    pub active_router: RouterVariants,
    pub editing: EditingConfig,
    pub command_style: CommandStyle,
    pub tool_verbosity: ToolVerbosity,
    /// Conversation presentation profiles used by the UI only.
    /// This must not affect prompt assembly, message loop behavior, or pinning state.
    pub message_verbosity_profiles: MessageVerbosityProfiles,
    /// Active message verbosity profile for UI rendering.
    pub default_verbosity: MessageVerbosityProfile,
    pub embedding: EmbeddingConfig,
    pub embedding_local: LocalEmbeddingTuning,
    pub ploke_editor: Option<String>,
    pub tooling: ToolingConfig,
    pub chat_policy: ChatPolicy,
    pub rag: RagUserConfig,
    pub token_limit: u32,
    pub tool_retries: u32,
    pub llm_timeout_secs: u64,
    pub context_management: CtxPrefs,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        UserConfig::default().into()
    }
}

impl From<UserConfig> for RuntimeConfig {
    fn from(uc: UserConfig) -> Self {
        let registry: RegistryPrefs = uc.registry;
        // Choose LLM params from default profile for default model if present
        let default_key: ModelKey = Default::default();
        let llm_params = registry
            .models
            .get(&default_key)
            .and_then(|mp| mp.get_default_profile())
            .map(|prof| prof.params.clone())
            .unwrap_or_default();

        // Map persisted editing -> runtime editing
        let editing = EditingConfig {
            preview_mode: PreviewMode::CodeBlock,
            auto_confirm_edits: uc.editing.auto_confirm_edits,
            max_preview_lines: 300,
            ..Default::default()
        };

        // Validate/chat/rag advanced knobs.
        let chat_policy = uc.chat_policy.validated();
        let rag = uc.rag.validated();
        let context_management = uc.context_management.validated();
        let embedding_local = LocalEmbeddingTuning {
            model_batch_size: uc.embedding_local.model_batch_size.max(1),
            ..uc.embedding_local
        };

        RuntimeConfig {
            llm_params,
            model_registry: registry,
            active_model: ModelId::from(ModelKey::default()),
            active_router: RouterVariants::default(),
            editing,
            command_style: uc.command_style,
            tool_verbosity: uc.tool_verbosity,
            message_verbosity_profiles: uc.message_verbosity_profiles,
            default_verbosity: uc.default_verbosity,
            embedding: uc.embedding,
            embedding_local,
            ploke_editor: uc.ploke_editor,
            tooling: uc.tooling,
            chat_policy,
            rag,
            token_limit: uc.token_limit,
            tool_retries: uc.tool_retries,
            llm_timeout_secs: uc.llm_timeout_secs,
            context_management,
        }
    }
}

pub fn rag_budget_from_config(rag: &RagUserConfig) -> TokenBudget {
    TokenBudget {
        per_part_max: rag.per_part_max_tokens,
        ..TokenBudget::default()
    }
}

impl RuntimeConfig {
    /// Convert the live runtime config back into a persisted UserConfig for saving.
    pub fn to_user_config(&self) -> UserConfig {
        let editing = crate::user_config::EditingConfig {
            auto_confirm_edits: self.editing.auto_confirm_edits,
            agent: crate::user_config::EditingAgentConfig::default(),
        };

        UserConfig {
            registry: self.model_registry.clone(),
            command_style: self.command_style,
            tool_verbosity: self.tool_verbosity,
            message_verbosity_profiles: self.message_verbosity_profiles.clone(),
            default_verbosity: self.default_verbosity,
            embedding: self.embedding.clone(),
            embedding_local: self.embedding_local,
            editing,
            ploke_editor: self.ploke_editor.clone(),
            context_management: self.context_management.clone(),
            tooling: self.tooling.clone(),
            chat_policy: self.chat_policy.clone(),
            rag: self.rag.clone(),
            token_limit: self.token_limit,
            tool_retries: self.tool_retries,
            llm_timeout_secs: self.llm_timeout_secs,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EditProposalStatus {
    Pending,
    Approved,
    Denied,
    Applied,
    /// Some writes in the proposal reached disk, but the proposal did not apply cleanly.
    /// This is terminal mutation evidence, not an ordinary no-op failure.
    PartiallyApplied(String),
    Failed(String),
    /// Stale indicates the workspace changed enough that the proposal likely no longer applies.
    /// TODO: wire to validation/DB checks to detect stale edits vs. live workspace content.
    Stale(String),
}

impl EditProposalStatus {
    pub(crate) fn as_str_outer(&self) -> &'static str {
        match &self {
            EditProposalStatus::Pending => "Pending",
            EditProposalStatus::Approved => "Approved",
            EditProposalStatus::Denied => "Denied",
            EditProposalStatus::Applied => "Applied",
            EditProposalStatus::PartiallyApplied(_) => "PartiallyApplied",
            EditProposalStatus::Failed(_) => "Failed",
            EditProposalStatus::Stale(_) => "Stale",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BeforeAfter {
    pub file_path: PathBuf,
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum DiffPreview {
    CodeBlocks { per_file: Vec<BeforeAfter> },
    UnifiedDiff { text: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EditProposal {
    #[serde(default = "default_edit_proposal_id")]
    pub proposal_id: Uuid,
    pub request_id: Uuid,
    pub parent_id: Uuid,
    pub call_id: ArcStr,
    pub proposed_at_ms: i64,
    pub edits: Vec<ploke_core::WriteSnippetData>,
    pub files: Vec<PathBuf>,
    pub edits_ns: Vec<NsWriteSnippetData>,
    pub preview: DiffPreview,
    pub status: EditProposalStatus,
    /// Whether or not the proposal is for a semantic edit.
    pub is_semantic: bool,
}

fn default_edit_proposal_id() -> Uuid {
    Uuid::nil()
}

pub fn derive_edit_proposal_id(request_id: Uuid, call_id: &ArcStr) -> Uuid {
    Uuid::new_v5(&request_id, format!("edit-proposal:{call_id}").as_bytes())
}

impl EditProposal {
    pub fn normalize_proposal_id(&mut self) {
        if self.proposal_id.is_nil() {
            self.proposal_id = derive_edit_proposal_id(self.request_id, &self.call_id);
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateProposal {
    pub request_id: Uuid,
    pub parent_id: Uuid,
    pub call_id: ArcStr,
    pub proposed_at_ms: i64,
    pub creates: Vec<ploke_core::CreateFileData>,
    pub files: Vec<PathBuf>,
    pub preview: DiffPreview,
    pub status: EditProposalStatus,
}

impl AppState {
    pub fn new(
        db: Arc<Database>,
        embedder: Arc<EmbeddingRuntime>,
        io_handle: IoManagerHandle,
        rag: Arc<RagService>,
        budget: TokenBudget,
        rag_tx: mpsc::Sender<RagEvent>,
    ) -> Self {
        Self {
            chat: ChatState(RwLock::new(ChatHistory::new())),
            config: ConfigState(RwLock::new(RuntimeConfig::default())),
            system: SystemState::default(),
            indexing_state: RwLock::new(None),
            indexer_task: None,
            indexing_control: Arc::new(Mutex::new(None)),
            db,
            embedder,
            io_handle,
            proposals: RwLock::new(HashMap::new()),
            create_proposals: RwLock::new(HashMap::new()),
            rag: Some(rag),
            budget,
        }
    }

    /// Returns an error if any loaded crate is stale (needs reindexing).
    pub async fn is_stale_err(&self) -> Result<(), ploke_error::Error> {
        let is_stale = self
            .with_system_read(|sys| sys.any_loaded_crate_stale())
            .await;
        if is_stale {
            Err(ploke_error::Error::Domain(DomainError::Ui {
                message: "Loaded crate index is stale; reindex to query code items.".to_string(),
            }))
        } else {
            Ok(())
        }
    }

    /// Execute a transaction on SystemStatus with compile-time lock safety.
    ///
    /// The provided closure receives a `&mut SystemTxn` which has **no async methods**.
    /// This guarantees that the write lock is released before the returned future
    /// resolves, preventing the "hold lock across await" class of deadlocks.
    ///
    /// # Returns
    /// A tuple of (closure result, post-commit effects). The caller **must** dispatch
    /// effects after the lock is released.
    ///
    /// # Example
    /// ```rust,ignore
    /// let outcome = state.with_system_txn(|txn| {
    ///     txn.set_pwd(new_pwd);
    /// }).await;
    ///
    /// for effect in outcome.effects {
    ///     match effect {
    ///         PostCommit::EmitPwdChanged(pwd) => {
    ///             event_bus.send(SystemEvent::PwdChanged(pwd)).await;
    ///         }
    ///     }
    /// }
    /// ```
    pub async fn with_system_txn<R>(
        &self,
        f: impl FnOnce(&mut SystemTxn<'_>) -> R,
    ) -> TxnOutcome<R, PostCommit> {
        let guard = self.system.0.write().await;
        let mut txn = SystemTxn {
            effects: Vec::new(),
            state: guard,
        };
        let result = f(&mut txn);
        // Explicit extraction and drop makes lock release boundary unambiguous.
        // See: https://doc.rust-lang.org/reference/destructors.html
        let effects = std::mem::take(&mut txn.effects);
        drop(txn); // Lock released here, before return
        TxnOutcome::new(result, effects)
    }

    /// Read-only access to SystemStatus through a synchronous closure.
    ///
    /// This provides the same "no await in critical section" guarantee as
    /// `with_system_txn`, but for read-only operations that don't produce effects.
    ///
    /// # Example
    /// ```rust,ignore
    /// let pwd = state.with_system_read(|sys| {
    ///     sys.pwd().to_path_buf()
    /// }).await;
    /// ```
    pub async fn with_system_read<R>(&self, f: impl FnOnce(&SystemStatus) -> R) -> R {
        let guard = self.system.0.read().await;
        let result = f(&*guard);
        drop(guard); // Explicit drop for consistency with write path
        result
    }

    /// Test-only transaction helper that allows direct SystemStatus access.
    ///
    /// This is a temporary escape hatch for tests that need to inspect or mutate
    /// SystemStatus in ways not yet supported by the typed transaction API.
    /// New test code should prefer `with_system_txn` when possible.
    ///
    /// # Safety Warning
    /// The closure must not hold references across await points. This method
    /// is marked unsafe to signal that deadlock prevention is the caller's
    /// responsibility when using raw guard access.
    #[cfg(feature = "test_harness")]
    pub async fn with_system_raw<R>(&self, f: impl FnOnce(&mut SystemStatus) -> R) -> R {
        let mut guard = self.system.0.write().await;
        let result = f(&mut *guard);
        drop(guard);
        result
    }

    /// Test-only read helper for direct SystemStatus inspection.
    #[cfg(feature = "test_harness")]
    pub async fn with_system_raw_read<R>(&self, f: impl FnOnce(&SystemStatus) -> R) -> R {
        let guard = self.system.0.read().await;
        let result = f(&*guard);
        drop(guard);
        result
    }

    /// Non-blocking read access to SystemStatus.
    ///
    /// Returns `None` if the lock is currently held by another task.
    /// This is useful for UI code that needs to be non-blocking.
    pub fn try_system_read<R>(&self, f: impl FnOnce(&SystemStatus) -> R) -> Option<R> {
        self.system.0.try_read().ok().map(|guard| f(&*guard))
    }

    /// Test-only method that returns the raw read guard.
    ///
    /// # Safety Warning
    /// This intentionally allows holding the lock across await points, which
    /// can cause deadlocks in production code. Use only for testing concurrent
    /// lock behavior.
    #[cfg(feature = "test_harness")]
    pub async fn system_raw_read_guard(&self) -> tokio::sync::RwLockReadGuard<'_, SystemStatus> {
        self.system.0.read().await
    }
}

#[derive(Debug)]
pub struct LoadedWorkspaceState {
    pub(crate) workspace: WorkspaceInfo,
    pub(crate) members: WorkspaceRoots,
    /// The member that somebody named, or that was the only one loaded when others were added.
    /// Never set to stand for a choice nobody made.
    chosen: Option<CrateId>,
}

/// Why no crate is in focus.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FocusError {
    #[error("no crate is loaded")]
    NothingLoaded,
    #[error("several crates are loaded and none is chosen: {}", roots.iter().map(|root| root.display()).join(", "))]
    NotChosen { roots: Vec<PathBuf> },
}

impl LoadedWorkspaceState {
    pub fn from_member_roots(workspace_root: PathBuf, member_roots: Vec<PathBuf>) -> Self {
        let mut members = WorkspaceRoots::default();
        for root in member_roots {
            members.upsert(CrateInfo::from_root_path(root));
        }
        Self {
            workspace: WorkspaceInfo::from_root_path(workspace_root),
            members,
            chosen: None,
        }
    }

    pub fn member_roots(&self) -> Vec<PathBuf> {
        self.members
            .crates
            .iter()
            .map(|info| info.root_path.clone())
            .collect()
    }
}

#[derive(Debug, Clone)]
pub struct LoadedCrateState {
    pub info: CrateInfo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkspaceFreshness {
    Fresh,
    Stale,
}

#[derive(Debug, Default)]
pub struct SystemStatus {
    pub(crate) loaded_workspace: Option<LoadedWorkspaceState>,
    pub(crate) loaded_crates: BTreeMap<CrateId, LoadedCrateState>,
    pub(crate) crate_versions: HashMap<CrateId, u64>,
    pub(crate) crate_deps: HashMap<CrateId, Vec<CrateId>>,
    pub(crate) invalidated_crates: HashSet<CrateId>,
    pub(crate) workspace_freshness: HashMap<CrateId, WorkspaceFreshness>,
    pub(crate) no_workspace_tip_shown: bool,
    /// The members that the manifest has and the graph has not, or the other way round, as the user was told last.
    changed_members: Vec<PathBuf>,
    /// What does not parse, by the folder that was to be read. Search and edits are refused until it does.
    parse_failures: BTreeMap<PathBuf, ParseFailure>,
    /// When the last of them happened that the user was told to index again.
    told_failure_ms: Option<i64>,
    pub(crate) last_parse_success_ms: Option<i64>,
    pub(crate) pwd: PathBuf,
    pub(crate) extra_read_roots: Vec<PathBuf>,
    pub(crate) write_scope: Option<WriteScope>,
    pub(crate) write_denials: HashSet<String>,
}

#[derive(Debug, Clone)]
pub struct ParseFailure {
    pub target_dir: PathBuf,
    pub message: String,
    pub occurred_at_ms: i64,
    pub diagnostics: Vec<FlattenedParserDiagnostic>,
}

impl SystemStatus {
    pub fn new(crate_root: Option<PathBuf>) -> Self {
        let mut status = Self::default();
        if let Some(path) = crate_root {
            let id = status.load_standalone_crate(path);
            status.crate_versions.entry(id).or_insert(0);
        }
        status
    }

    pub fn loaded_workspace(&self) -> Option<&LoadedWorkspaceState> {
        self.loaded_workspace.as_ref()
    }

    pub fn loaded_workspace_root(&self) -> Option<PathBuf> {
        self.loaded_workspace
            .as_ref()
            .map(|loaded| loaded.workspace.root_path.clone())
    }

    pub fn loaded_workspace_member_roots(&self) -> Vec<PathBuf> {
        self.loaded_workspace
            .as_ref()
            .map(LoadedWorkspaceState::member_roots)
            .unwrap_or_default()
    }

    pub fn loaded_crate(&self, id: &CrateId) -> Option<&LoadedCrateState> {
        self.loaded_crates.get(id)
    }

    pub fn loaded_crate_roots(&self) -> Vec<PathBuf> {
        self.loaded_crates
            .values()
            .map(|lc| lc.info.root_path.clone())
            .collect()
    }

    pub fn has_loaded_crates(&self) -> bool {
        !self.loaded_crates.is_empty()
    }

    /// The crate that a command without a crate's name is about: the chosen one, or the only one.
    ///
    /// Search and file paths do not depend on it (ADR-023).
    pub fn focused_crate(&self) -> Result<&CrateInfo, FocusError> {
        let chosen = self
            .loaded_workspace
            .as_ref()
            .and_then(|loaded| loaded.chosen);
        if let Some(chosen) = chosen.and_then(|id| self.loaded_crates.get(&id)) {
            return Ok(&chosen.info);
        }
        let mut loaded = self.loaded_crates.values();
        match (loaded.next(), loaded.next()) {
            (None, _) => Err(FocusError::NothingLoaded),
            (Some(only), None) => Ok(&only.info),
            (Some(_), Some(_)) => Err(FocusError::NotChosen {
                roots: self.loaded_workspace_member_roots(),
            }),
        }
    }

    /// The root of [`Self::focused_crate`], if there is one.
    pub fn focused_crate_root(&self) -> Option<PathBuf> {
        let focused = self.focused_crate().ok();
        focused.map(|info| info.root_path.clone())
    }

    /// Set initial pwd at application start
    fn with_pwd(&mut self, pwd: PathBuf) {
        self.pwd = pwd
    }

    pub fn pwd(&self) -> &std::path::Path {
        self.pwd.as_path()
    }

    /// Update pwd and return true if changed
    pub fn set_pwd(&mut self, pwd: PathBuf) -> bool {
        if self.pwd != pwd {
            self.pwd = pwd;
            true
        } else {
            false
        }
    }

    /// Replaces what is loaded. `focused_root` is the crate that was chosen. If it is not the root of a member,
    /// such as the root of a workspace that is no package itself, none is.
    pub fn set_loaded_workspace(
        &mut self,
        workspace_root: PathBuf,
        member_roots: Vec<PathBuf>,
        focused_root: Option<PathBuf>,
    ) -> Option<CrateId> {
        let mut loaded_workspace =
            LoadedWorkspaceState::from_member_roots(workspace_root, member_roots);
        let member_ids: HashSet<_> = loaded_workspace
            .members
            .crates
            .iter()
            .map(|info| info.id)
            .collect();
        let focus_id = focused_root
            .as_ref()
            .and_then(|root| loaded_workspace.members.find_by_root_path(root))
            .map(|info| info.id);

        self.workspace_freshness
            .retain(|crate_id, _| member_ids.contains(crate_id));
        // A crate that is no longer loaded cannot hold up search and edits
        let members = &loaded_workspace.members;
        self.parse_failures
            .retain(|root, _| members.find_by_root_path(root).is_some());
        self.loaded_crates.clear();
        for info in &loaded_workspace.members.crates {
            self.crate_versions.entry(info.id).or_insert(0);
            self.workspace_freshness
                .insert(info.id, WorkspaceFreshness::Fresh);
            self.loaded_crates
                .insert(info.id, LoadedCrateState { info: info.clone() });
        }

        loaded_workspace.chosen = focus_id;
        self.loaded_workspace = Some(loaded_workspace);
        focus_id
    }

    pub fn set_extra_read_roots(&mut self, roots: Vec<PathBuf>) {
        self.extra_read_roots = roots;
    }

    pub fn set_write_scope(&mut self, scope: Option<WriteScope>) {
        self.write_scope = scope;
        self.write_denials.clear();
    }

    /// Chooses the crate at `root`. If it is a member of the loaded workspace, the others stay
    /// loaded. Otherwise, creates a standalone single-member workspace and replaces existing loaded state.
    pub fn set_focus_from_root(&mut self, root: PathBuf) -> CrateId {
        if let Some(loaded_workspace) = self.loaded_workspace.as_mut()
            && let Some(info) = loaded_workspace.members.find_by_root_path(&root)
        {
            let id = info.id;
            loaded_workspace.chosen = Some(id);
            self.crate_versions.entry(id).or_insert(0);
            self.loaded_crates
                .insert(id, LoadedCrateState { info: info.clone() });
            return id;
        }

        self.load_standalone_crate(root)
    }

    /// Loads a single crate as a standalone (no workspace) environment.
    /// Clears any previous loaded workspace and crate state.
    fn load_standalone_crate(&mut self, root: PathBuf) -> CrateId {
        let info = CrateInfo {
            id: CrateId::from_root_path(&root),
            name: root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "unknown".to_string()),
            namespace: CrateId::from_root_path(&root).uuid(),
            root_path: root.clone(),
        };
        let id = info.id;
        self.loaded_workspace = Some(LoadedWorkspaceState::from_member_roots(
            root,
            vec![info.root_path.clone()],
        ));
        self.loaded_crates.clear();
        self.loaded_crates.insert(id, LoadedCrateState { info });
        self.crate_versions.entry(id).or_insert(0);
        self.workspace_freshness
            .insert(id, WorkspaceFreshness::Fresh);
        id
    }

    /// Centralized mutation entry point. All `SystemStatus` state changes should
    /// flow through this method to ensure transitions are typed and auditable.
    pub fn apply(&mut self, mutation: super::events::SystemMutation) {
        use super::events::SystemMutation;
        match mutation {
            SystemMutation::LoadWorkspace {
                workspace_root,
                member_roots,
                focused_root,
            } => {
                self.set_loaded_workspace(workspace_root, member_roots, focused_root);
            }
            SystemMutation::LoadStandaloneCrate { crate_root } => {
                self.load_standalone_crate(crate_root);
            }
            SystemMutation::RecordParseSuccess => {
                self.record_parse_success();
            }
            SystemMutation::RecordParseFailure {
                target_dir,
                message,
            } => {
                self.record_parse_failure(target_dir, message);
            }
            SystemMutation::SetWorkspaceFreshness {
                crate_id,
                freshness,
            } => {
                self.set_workspace_freshness(crate_id, freshness);
            }
            SystemMutation::RecordIndexComplete { crate_id } => {
                self.record_index_complete(crate_id);
            }
            SystemMutation::InitPwd { pwd } => todo!(),
        }
    }

    pub fn set_crate_deps(&mut self, crate_id: CrateId, deps: Vec<CrateId>) {
        self.crate_deps.insert(crate_id, deps);
    }

    pub fn record_index_complete(&mut self, crate_id: CrateId) -> u64 {
        let dependents = self.dependents_of(crate_id);
        let version = self
            .crate_versions
            .entry(crate_id)
            .and_modify(|v| *v += 1)
            .or_insert(1);
        self.invalidated_crates.remove(&crate_id);
        for dependent in dependents {
            self.invalidated_crates.insert(dependent);
        }
        *version
    }

    /// Returns true if any loaded crate is stale or invalidated.
    pub fn any_loaded_crate_stale(&self) -> bool {
        self.loaded_crates.keys().any(|id| {
            self.invalidated_crates.contains(id)
                || self
                    .workspace_freshness
                    .get(id)
                    .is_some_and(|s| *s == WorkspaceFreshness::Stale)
        })
    }

    pub fn set_workspace_freshness(&mut self, crate_id: CrateId, freshness: WorkspaceFreshness) {
        self.workspace_freshness.insert(crate_id, freshness);
    }

    pub fn workspace_freshness(&self, crate_id: CrateId) -> Option<WorkspaceFreshness> {
        self.workspace_freshness.get(&crate_id).copied()
    }

    pub fn record_parse_failure(&mut self, target_dir: PathBuf, message: String) {
        self.record_parse_failure_with_diagnostics(target_dir, message, Vec::new());
    }

    pub fn record_parse_failure_with_diagnostics(
        &mut self,
        target_dir: PathBuf,
        message: String,
        diagnostics: Vec<FlattenedParserDiagnostic>,
    ) {
        let failure = ParseFailure {
            target_dir: target_dir.clone(),
            message,
            occurred_at_ms: Utc::now().timestamp_millis(),
            diagnostics,
        };
        self.parse_failures.insert(target_dir, failure);
    }

    /// All that is loaded was parsed.
    pub fn record_parse_success(&mut self) {
        self.parse_failures.clear();
        self.last_parse_success_ms = Some(Utc::now().timestamp_millis());
    }

    /// The loaded crate at `root` was parsed again. Failures of other loaded crates stay.
    pub fn record_crate_parsed(&mut self, root: &Path) {
        self.record_crate_current(root);
        let loaded = self.loaded_workspace_member_roots();
        self.parse_failures
            .retain(|failed, _| loaded.contains(failed));
        self.last_parse_success_ms = Some(Utc::now().timestamp_millis());
    }

    /// The graph has the crate at `root` as it is on disk.
    pub fn record_crate_current(&mut self, root: &Path) {
        self.parse_failures.remove(root);
        self.set_workspace_freshness(CrateId::from_root_path(root), WorkspaceFreshness::Fresh);
    }

    pub fn last_parse_failure(&self) -> Option<&ParseFailure> {
        let failures = self.parse_failures.values();
        failures.max_by_key(|failure| failure.occurred_at_ms)
    }

    fn dependents_of(&self, changed: CrateId) -> Vec<CrateId> {
        self.crate_deps
            .iter()
            .filter_map(|(crate_id, deps)| {
                if deps.contains(&changed) {
                    Some(*crate_id)
                } else {
                    None
                }
            })
            .collect()
    }

    pub fn derive_path_policy(&self, extra_read_roots: &[PathBuf]) -> Option<PathPolicy> {
        let mut roots = Vec::new();
        if let Some(ws) = self.loaded_workspace_root() {
            roots.push(ws);
        }
        roots.extend(self.loaded_workspace_member_roots());
        roots.extend(self.extra_read_roots.iter().cloned());
        roots.extend(extra_read_roots.iter().cloned());
        let mut seen = BTreeSet::new();
        roots.retain(|root| seen.insert(root.clone()));
        if roots.is_empty() {
            return None;
        }
        Some(PathPolicy {
            roots,
            symlink_policy: SymlinkPolicy::DenyCrossRoot,
            require_absolute: true,
        })
    }

    /// Workspace root for joining relative tool paths, plus the full read policy (workspace + members).
    pub fn tool_path_context(&self) -> Option<(PathBuf, PathPolicy)> {
        let primary_root = self
            .loaded_workspace_root()
            .or_else(|| self.focused_crate_root())?;
        let policy = self.derive_path_policy(&[])?;
        Some((primary_root, policy))
    }

    pub fn write_path_context(&self) -> Option<(PathBuf, PathPolicy, Option<WriteScope>)> {
        let (primary_root, policy) = self.tool_path_context()?;
        Some((primary_root, policy, self.write_scope.clone()))
    }

    pub fn note_write_denial(&mut self, key: String) -> bool {
        !self.write_denials.insert(key)
    }
}

/// Effects that must be dispatched after a transaction commits (lock released).
/// This pattern ensures no locks are held across await points.
#[derive(Debug, Clone)]
pub enum PostCommit {
    /// Emit PwdChanged event to update cached pwd in App and other components
    EmitPwdChanged(PathBuf),
    // Future effects can be added here:
    // EmitWorkspaceUpdated { workspace_ref: String },
    // EmitCrateFocusChanged { crate_id: CrateId },
}

/// The result of a transaction, containing the closure's return value and any
/// post-commit effects that must be dispatched.
///
/// This struct provides a cleaner API than the raw `(R, Vec<E>)` tuple and
/// scales nicely to other transaction types (ChatTxn, ConfigTxn, etc.).
#[derive(Debug)]
pub struct TxnOutcome<R, E> {
    /// The value returned by the transaction closure.
    pub result: R,
    /// Effects that must be dispatched after the lock is released.
    pub effects: Vec<E>,
}

impl<R, E> TxnOutcome<R, E> {
    /// Create a new outcome with the given result and effects.
    pub fn new(result: R, effects: Vec<E>) -> Self {
        Self { result, effects }
    }

    /// Map the result type while preserving effects.
    pub fn map<T>(self, f: impl FnOnce(R) -> T) -> TxnOutcome<T, E> {
        TxnOutcome {
            result: f(self.result),
            effects: self.effects,
        }
    }

    /// Returns true if there are any effects to dispatch.
    pub fn has_effects(&self) -> bool {
        !self.effects.is_empty()
    }

    /// Consume the outcome and return (result, effects).
    pub fn into_inner(self) -> (R, Vec<E>) {
        (self.result, self.effects)
    }
}

/// A transaction object for SystemStatus mutations.
///
/// # Compile-Time Safety
/// This struct intentionally has no async methods. It can only be used within a
/// synchronous `FnOnce` closure passed to `AppState::with_system_txn`. This
/// guarantees that the write lock is released before any await point.
///
/// # Pattern
/// ```rust,ignore
/// let (_, effects) = state.with_system_txn(|txn| {
///     txn.set_pwd(new_pwd);
/// }).await;
///
/// for effect in effects {
///     dispatch(effect).await; // Lock not held here!
/// }
/// ```
///
/// # Field Ordering Note
/// The `state` (guard) field is declared last so it's dropped last if the
/// whole struct is dropped normally. However, we prefer explicit `drop(txn)`
/// after extracting effects to make the lock release boundary unambiguous.
///
// TODO: Needs explicit clarity + tests around policy re:
// 1. deduping effects
// ```
// state.with_system_txn(|txn| {
//     txn.set_pwd("/a".into());
//     txn.set_pwd("/a".into());
// }); // both or just one?
// ```
// 2. coalescing effects
// state.with_system_txn(|txn| {
//     txn.set_pwd("/a".into());
//     txn.set_pwd("/b".into());
// }); // emit both or just one?
// ```
// 3. ordering guarantees
// ```
// state.with_system_txn(|txn| {
//     txn.load_workspace(root, members);
//     txn.set_pwd(root.join("crate_a"));
// }); // WorkspaceUpdated before PwdChanged?
// ```
// 4. partial failure after commit
// - e.g. receiver closed from sent event following txn
//  -> Q: stat changed, following op failed:
//      - log + continue?
//      - retry?
//      - reconcile(?) later
//      - treat as best-effort?
// 5. retry behavior
//  - Suppose persistence fails transiently, what happens?
//      - Do you retry?
//      - How many times?
//      - In-place?
//      - On a background worker?
//      - Does the effect need to be idempotent?
// - effect dispatch ownership
pub struct SystemTxn<'a> {
    effects: Vec<PostCommit>,
    // Private - can only be constructed by AppState::with_system_txn
    state: tokio::sync::RwLockWriteGuard<'a, SystemStatus>,
}

impl<'a> SystemTxn<'a> {
    /// Set the current working directory.
    ///
    /// Records a `PostCommit::EmitPwdChanged` effect if the path actually changed.
    pub fn set_pwd(&mut self, pwd: PathBuf) {
        if self.state.pwd() != pwd {
            self.state.set_pwd(pwd.clone());
            self.effects.push(PostCommit::EmitPwdChanged(pwd));
        }
    }

    /// Returns the current pwd without mutation.
    pub fn pwd(&self) -> &std::path::Path {
        self.state.pwd()
    }

    /// Returns true if any crates have been loaded.
    pub fn has_loaded_crates(&self) -> bool {
        self.state.has_loaded_crates()
    }

    /// Returns the loaded workspace root, when one is available.
    pub fn loaded_workspace_root(&self) -> Option<PathBuf> {
        self.state.loaded_workspace_root()
    }

    /// Returns a vector of all loaded crate IDs.
    pub fn loaded_crate_ids(&self) -> Vec<CrateId> {
        self.state.loaded_crates.keys().copied().collect()
    }

    /// Returns true if the "no workspace tip" has already been shown.
    pub fn no_workspace_tip_shown(&self) -> bool {
        self.state.no_workspace_tip_shown
    }

    /// Marks the "no workspace tip" as shown.
    pub fn mark_no_workspace_tip_shown(&mut self) {
        self.state.no_workspace_tip_shown = true;
    }

    /// Record a successful parse.
    pub fn record_parse_success(&mut self) {
        self.state.record_parse_success();
    }

    /// See [`SystemStatus::record_crate_parsed`].
    pub fn record_crate_parsed(&mut self, root: &Path) {
        self.state.record_crate_parsed(root);
    }

    /// See [`SystemStatus::record_crate_current`].
    pub fn record_crate_current(&mut self, root: &Path) {
        self.state.record_crate_current(root);
    }

    /// Record a parse failure.
    pub fn record_parse_failure(&mut self, target_dir: PathBuf, message: String) {
        self.state.record_parse_failure(target_dir, message);
    }

    /// Record a parse failure with nested parser diagnostics preserved.
    pub fn record_parse_failure_with_diagnostics(
        &mut self,
        target_dir: PathBuf,
        message: String,
        diagnostics: Vec<FlattenedParserDiagnostic>,
    ) {
        self.state
            .record_parse_failure_with_diagnostics(target_dir, message, diagnostics);
    }

    /// Set workspace freshness for a crate.
    pub fn set_workspace_freshness(&mut self, crate_id: CrateId, freshness: WorkspaceFreshness) {
        self.state.set_workspace_freshness(crate_id, freshness);
    }

    /// Record index completion for a crate, incrementing its version and marking
    /// dependent crates as invalidated.
    ///
    /// Returns the new version number for the crate.
    pub fn record_index_complete(&mut self, crate_id: CrateId) -> u64 {
        self.state.record_index_complete(crate_id)
    }

    /// Load a workspace with the given members and focused crate.
    pub fn set_loaded_workspace(
        &mut self,
        workspace_root: PathBuf,
        member_roots: Vec<PathBuf>,
        focused_root: Option<PathBuf>,
    ) {
        self.state
            .set_loaded_workspace(workspace_root, member_roots, focused_root);
    }

    pub fn set_extra_read_roots(&mut self, roots: Vec<PathBuf>) {
        self.state.set_extra_read_roots(roots);
    }

    pub fn set_write_scope(&mut self, scope: Option<WriteScope>) {
        self.state.set_write_scope(scope);
    }

    pub fn note_write_denial(&mut self, key: String) -> bool {
        self.state.note_write_denial(key)
    }

    /// Keeps `members` as those that changed. Returns whether they are the same as before.
    pub fn note_changed_members(&mut self, members: Vec<PathBuf>) -> bool {
        let is_same = self.state.changed_members == members;
        self.state.changed_members = members;
        is_same
    }

    /// A folder that is not loaded because it could not be parsed. Each failure is given once.
    pub fn take_unread_folder(&mut self) -> Option<PathBuf> {
        let state = &mut *self.state;
        let root = state.loaded_workspace_root();
        let members = state.loaded_workspace_member_roots();
        let failure = state.last_parse_failure()?;
        let is_loaded =
            root.as_ref() == Some(&failure.target_dir) || members.contains(&failure.target_dir);
        let when = Some(failure.occurred_at_ms);
        if is_loaded || state.told_failure_ms == when {
            return None;
        }
        let folder = failure.target_dir.clone();
        state.told_failure_ms = when;
        Some(folder)
    }

    /// Derive the path policy from the current workspace state.
    pub fn derive_path_policy(&self, extra_read_roots: &[PathBuf]) -> Option<PathPolicy> {
        self.state.derive_path_policy(extra_read_roots)
    }

    /// See [`SystemStatus::focused_crate_root`].
    pub fn focused_crate_root(&self) -> Option<PathBuf> {
        self.state.focused_crate_root()
    }

    /// Set focus to the crate with the given root path.
    ///
    /// If the crate is already in the loaded workspace, focuses it.
    /// Otherwise, creates a single-crate workspace for this crate.
    pub fn set_focus_from_root(&mut self, root: PathBuf) -> CrateId {
        self.state.set_focus_from_root(root)
    }

    /// Take ownership of the effects buffer.
    fn into_effects(self) -> Vec<PostCommit> {
        self.effects
    }
}

#[cfg(test)]
mod tests {
    use super::{FocusError, SystemStatus};
    use std::path::PathBuf;

    #[test]
    fn record_index_complete_marks_dependents_stale() {
        let mut status = SystemStatus::default();
        let root_a = std::env::temp_dir().join("ploke_test_crate_a");
        let root_b = std::env::temp_dir().join("ploke_test_crate_b");
        let id_a = status.set_focus_from_root(root_a);
        let id_b = status.set_focus_from_root(root_b);

        status.set_crate_deps(id_b, vec![id_a]);

        let version = status.record_index_complete(id_a);
        assert_eq!(version, 1);
        assert!(status.invalidated_crates.contains(&id_b));
        assert!(!status.invalidated_crates.contains(&id_a));
    }

    #[test]
    fn loaded_workspace_membership_populates_loaded_crates_and_path_policy() {
        let mut status = SystemStatus::default();
        let workspace_root = std::env::temp_dir().join("ploke_test_workspace");
        let member_a = workspace_root.join("crate_a");
        let member_b = workspace_root.join("nested/crate_b");

        let focused = status.set_loaded_workspace(
            workspace_root.clone(),
            vec![member_a.clone(), member_b.clone()],
            Some(member_b.clone()),
        );

        assert!(
            focused.is_some(),
            "focus should be set to a workspace member"
        );
        assert_eq!(status.loaded_workspace_root(), Some(workspace_root.clone()));
        assert_eq!(status.loaded_crates.len(), 2);
        assert_eq!(
            status.loaded_workspace_member_roots(),
            vec![member_a.clone(), member_b.clone()]
        );

        let policy = status
            .derive_path_policy(&[])
            .expect("loaded workspace should derive a path policy");
        assert_eq!(
            policy.roots,
            vec![workspace_root.clone(), member_a.clone(), member_b.clone()]
        );

        let (primary, tool_policy) = status
            .tool_path_context()
            .expect("tool path context should be available");
        assert_eq!(primary, workspace_root);
        assert_eq!(tool_policy.roots, policy.roots);
    }

    #[test]
    fn tool_path_context_preserves_extra_read_roots() {
        let mut status = SystemStatus::default();
        let workspace_root = std::env::temp_dir().join("ploke_test_workspace_extra_roots");
        let member = workspace_root.join("crate_a");
        let evidence = std::env::temp_dir().join("ploke_test_evidence_root");

        status.set_loaded_workspace(workspace_root.clone(), vec![member.clone()], Some(member));
        status.set_extra_read_roots(vec![evidence.clone()]);

        let (_primary, policy) = status
            .tool_path_context()
            .expect("tool path context should include extra read roots");
        assert!(
            policy.roots.contains(&evidence),
            "extra read roots must be visible to workspace tools"
        );
    }

    #[test]
    fn set_focus_from_root_preserves_existing_loaded_workspace_membership() {
        let mut status = SystemStatus::default();
        let workspace_root = std::env::temp_dir().join("ploke_test_workspace_focus");
        let member_a = workspace_root.join("crate_a");
        let member_b = workspace_root.join("crate_b");

        status.set_loaded_workspace(
            workspace_root,
            vec![member_a.clone(), member_b.clone()],
            Some(member_a.clone()),
        );
        let focused_id = status.set_focus_from_root(member_b.clone());

        let focused = status.focused_crate().expect("a crate was chosen");
        assert_eq!((focused.id, &focused.root_path), (focused_id, &member_b));
        assert!(
            status
                .loaded_workspace_member_roots()
                .iter()
                .any(|root| root == &member_a)
        );
        assert!(
            status
                .loaded_workspace_member_roots()
                .iter()
                .any(|root| root == &member_b)
        );
    }

    #[test]
    fn the_crate_in_focus_is_the_chosen_one() {
        let mut status = SystemStatus::default();
        assert_eq!(status.focused_crate(), Err(FocusError::NothingLoaded));

        let root = std::env::temp_dir().join("ploke_test_workspace_choice");
        let members = ["crate_a", "crate_b"].map(|name| root.join(name));
        // Whatever the order of their IDs, one of the two is not the first.
        for member in &members {
            status.set_loaded_workspace(root.clone(), members.to_vec(), Some(member.clone()));
            assert_eq!(status.focused_crate_root().as_ref(), Some(member));
        }
        for member in &members {
            status.set_focus_from_root(member.clone());
            assert_eq!(status.focused_crate_root().as_ref(), Some(member));
        }
    }

    #[test]
    fn no_crate_is_in_focus_until_one_of_several_is_chosen() {
        let mut status = SystemStatus::default();
        let root = std::env::temp_dir().join("ploke_test_workspace_no_choice");
        let members = ["crate_a", "crate_b"].map(|name| root.join(name));
        for not_a_member in [None, Some(root.clone())] {
            status.set_loaded_workspace(root.clone(), members.to_vec(), not_a_member);
            let roots = members.to_vec();
            assert_eq!(status.focused_crate(), Err(FocusError::NotChosen { roots }));
        }

        status.set_loaded_workspace(root.clone(), vec![members[1].clone()], None);
        assert_eq!(status.focused_crate_root().as_ref(), Some(&members[1]));
    }

    /// Compile-time demonstration that the transaction pattern prevents
    /// holding locks across await points.
    ///
    /// This test exists to ensure the API doesn't accidentally allow:
    /// ```compile_fail
    /// state.with_system_txn(|txn| {
    ///     txn.set_pwd(new_pwd);
    ///     async { some_async_fn().await }.await; // ERROR: await not allowed in sync closure
    /// })
    /// ```
    #[test]
    fn a_crate_that_is_no_longer_loaded_holds_nothing_up() {
        let root = PathBuf::from("/workspace");
        let [good, broken] = ["good", "broken"].map(|name| root.join(name));
        let mut status = SystemStatus::default();
        status.set_loaded_workspace(root.clone(), vec![good.clone(), broken.clone()], None);
        status.record_parse_failure(broken.clone(), "does not parse".into());

        status.record_crate_current(&good);
        assert!(status.last_parse_failure().is_some(), "it is still loaded");
        status.set_loaded_workspace(root.clone(), vec![good, broken.clone()], None);
        assert!(status.last_parse_failure().is_some(), "it is still loaded");
        status.set_loaded_workspace(root.clone(), vec![root.join("good")], None);
        assert!(status.last_parse_failure().is_none());
    }

    #[test]
    fn system_txn_pattern_prevents_await_in_closure() {
        use super::SystemTxn;
        // The type system ensures the closure is FnOnce(&mut SystemTxn) -> R,
        // which cannot contain await expressions. This is the compile-time safety.
        let _ = |txn: &mut SystemTxn<'_>| {
            txn.set_pwd(PathBuf::from("/test"));
            // Cannot await here - the closure is not async!
        };
    }
}
