#![allow(missing_docs)]
//! User configuration (migrated to llm types and router traits).
//! Focuses on persistence, embedding/editing, and re-exports for router defaults.

use lazy_static::lazy_static;
use ploke_embed::{
    config::{CozoConfig, HuggingFaceConfig, LocalModelConfig, OpenAIConfig},
    indexer::{CozoBackend, EmbeddingProcessor, EmbeddingSource},
    local::{DevicePreference, EmbeddingConfig as LocalEmbeddingConfig},
    providers::{hugging_face::HuggingFaceBackend, openai::OpenAIBackend},
};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::time::Duration;

// llm types and router defaults
use crate::llm::ProviderSlug;
pub use crate::llm::registry::user_prefs::ModelRegistryStrictness;
use crate::llm::router_only::default_model;
use crate::llm::router_only::openrouter::OpenRouter;
use crate::llm::{Router as _, registry::user_prefs::RegistryPrefs};
use crate::tools::ToolVerbosity;
use ploke_rag::{MmrConfig, RetrievalStrategy, RrfConfig};

lazy_static! {
    // Parsed from llm OpenRouter BASE_URL
    pub static ref OPENROUTER_URL: Url =
        Url::parse(OpenRouter::BASE_URL).expect("Invalid OpenRouter base URL");
}

pub fn openrouter_url() -> reqwest::Url {
    OPENROUTER_URL.clone()
}

pub const PLOKE_WORKSPACE_REGISTRY_PATH_ENV: &str = "PLOKE_WORKSPACE_REGISTRY_PATH";

#[derive(Debug, Clone, Deserialize, Serialize, Copy, PartialEq, Eq, Default)]
pub enum CommandStyle {
    NeoVim,
    #[default]
    Slash,
}

#[derive(Debug, Clone, Deserialize, Serialize, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum VerbosityLevel {
    #[default]
    Info,
    Debug,
    Warn,
    Error,
}

#[derive(Debug, Clone, Deserialize, Serialize, Copy, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MessageVerbosity {
    User {
        max_len: Option<u32>,
        syntax_highlighting: bool,
    },
    Assistant {
        max_len: Option<u32>,
        syntax_highlighting: bool,
        truncate_prev_messages: bool,
        truncated_len: Option<u32>,
    },
    SysInfo {
        max_len: Option<u32>,
        verbosity: VerbosityLevel,
    },
    System {
        max_len: Option<u32>,
        verbosity: VerbosityLevel,
        display_init: bool,
    },
}

#[derive(Debug, Clone, Deserialize, Serialize, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum MessageVerbosityProfile {
    #[default]
    Minimal,
    Normal,
    Verbose,
    Custom,
}

impl MessageVerbosityProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::Normal => "normal",
            Self::Verbose => "verbose",
            Self::Custom => "custom",
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct MessageVerbosityProfiles {
    #[serde(default = "default_message_verbosity_minimal")]
    pub minimal: Vec<MessageVerbosity>,
    #[serde(default = "default_message_verbosity_normal")]
    pub normal: Vec<MessageVerbosity>,
    #[serde(default = "default_message_verbosity_verbose")]
    pub verbose: Vec<MessageVerbosity>,
    #[serde(default = "default_message_verbosity_custom")]
    pub custom: Vec<MessageVerbosity>,
}

impl Default for MessageVerbosityProfiles {
    fn default() -> Self {
        Self {
            minimal: default_message_verbosity_minimal(),
            normal: default_message_verbosity_normal(),
            verbose: default_message_verbosity_verbose(),
            custom: default_message_verbosity_custom(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct UserConfig {
    // llm registry preferences (profiles, strictness, router prefs)
    #[serde(default)]
    pub registry: RegistryPrefs,
    #[serde(default)]
    pub command_style: CommandStyle,
    #[serde(default)]
    pub tool_verbosity: ToolVerbosity,
    /// Conversation presentation profiles used by the TUI renderer only.
    /// This is never used to alter model-facing prompt construction.
    #[serde(default)]
    pub message_verbosity_profiles: MessageVerbosityProfiles,
    /// Selected conversation verbosity profile for UI rendering only.
    /// Backwards-compatible alias keeps older configs loading.
    #[serde(
        default = "default_message_verbosity_profile",
        alias = "message_verbosity_default_profile"
    )]
    pub default_verbosity: MessageVerbosityProfile,
    #[serde(default)]
    pub embedding: EmbeddingConfig,
    /// Local embedding execution parameters (device/batch tuning).
    #[serde(default)]
    pub embedding_local: LocalEmbeddingTuning,
    #[serde(default)]
    pub editing: EditingConfig,
    #[serde(default)]
    pub ploke_editor: Option<String>,
    #[serde(default)]
    pub context_management: CtxPrefs,
    #[serde(default)]
    pub tooling: ToolingConfig,
    /// Chat/tool loop behavior and retry/timeouts.
    #[serde(default)]
    pub chat_policy: ChatPolicy,
    /// Retrieval/fusion preferences (advanced).
    #[serde(default)]
    pub rag: RagUserConfig,
    /// Default token limit for tool-initiated LLM requests.
    #[serde(default = "default_token_limit")]
    pub token_limit: u32,
    /// Tool retry count when the model misfires.
    #[serde(default = "default_tool_retries")]
    pub tool_retries: u32,
    /// Request timeout for chat HTTP calls (seconds).
    #[serde(default = "default_llm_timeout_secs")]
    pub llm_timeout_secs: u64,
}

impl Default for UserConfig {
    fn default() -> Self {
        toml::from_str("").expect("UserConfig defaults should deserialize")
    }
}

/// Tooling-specific configuration values.
///
/// Timeouts are in seconds. A value of `0` disables the timeout for that command.
///
/// ```rust
/// use ploke_tui::user_config::ToolingConfig;
///
/// let cfg = ToolingConfig {
///     cargo_check_timeout_secs: 120,
///     cargo_test_timeout_secs: 900,
///     create_file_extensions: vec!["rs".to_string(), "md".to_string()],
/// };
/// assert_eq!(cfg.cargo_check_timeout_secs, 120);
/// ```
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ToolingConfig {
    #[serde(default = "default_cargo_check_timeout_secs")]
    pub cargo_check_timeout_secs: u64,
    #[serde(default = "default_cargo_test_timeout_secs")]
    pub cargo_test_timeout_secs: u64,
    /// Allowed file extensions for create_file (e.g. ["rs", "md"]). Use "*" or "any" to allow all.
    #[serde(default = "default_create_file_extensions")]
    pub create_file_extensions: Vec<String>,
}

impl Default for ToolingConfig {
    fn default() -> Self {
        Self {
            cargo_check_timeout_secs: default_cargo_check_timeout_secs(),
            cargo_test_timeout_secs: default_cargo_test_timeout_secs(),
            create_file_extensions: default_create_file_extensions(),
        }
    }
}

fn default_cargo_check_timeout_secs() -> u64 {
    60
}

fn default_cargo_test_timeout_secs() -> u64 {
    600
}

fn default_create_file_extensions() -> Vec<String> {
    vec![
        "rs".to_string(),
        "md".to_string(),
        "txt".to_string(),
        "toml".to_string(),
        "yaml".to_string(),
        "yml".to_string(),
        "json".to_string(),
        "ini".to_string(),
        "cfg".to_string(),
    ]
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CtxPrefs {
    #[serde(default)]
    pub strategy: CtxStrategy,
    #[serde(default = "default_ctx_mode")]
    pub mode: CtxMode,
    #[serde(default = "default_ctx_mode_config")]
    pub modes: CtxModeConfig,
    #[serde(default = "default_max_leased_tokens")]
    pub max_leased_tokens: usize,
}

#[derive(Debug, Clone, Deserialize, Serialize, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CtxMode {
    Off,
    Light,
    Heavy,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CtxModeProfile {
    pub top_k: usize,
    pub per_part_max_tokens: usize,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CtxModeConfig {
    pub light: CtxModeProfile,
    pub heavy: CtxModeProfile,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub enum CtxStrategy {
    /// Automatically prunes context items after turns to live runs out.
    Automatic(u16),
    /// Asks LLM to repin context items after turns to live runs out.
    Ask(u16),
    /// Never unpins context items - only manual command from user clears context.
    Unlimited,
}

pub const DEFAULT_CONTEXT_TURNS_TO_LIVE: u16 = 15;

impl Default for CtxStrategy {
    fn default() -> Self {
        Self::Automatic(DEFAULT_CONTEXT_TURNS_TO_LIVE)
    }
}

impl Default for CtxPrefs {
    fn default() -> Self {
        Self {
            strategy: CtxStrategy::default(),
            mode: default_ctx_mode(),
            modes: default_ctx_mode_config(),
            max_leased_tokens: default_max_leased_tokens(),
        }
    }
}

impl CtxPrefs {
    pub fn validated(self) -> Self {
        let max_leased_tokens = self.max_leased_tokens.clamp(128, 200_000);
        Self {
            strategy: self.strategy,
            mode: self.mode,
            modes: self.modes.validated(),
            max_leased_tokens,
        }
    }

    pub fn mode_profile(&self) -> Option<&CtxModeProfile> {
        match self.mode {
            CtxMode::Off => None,
            CtxMode::Light => Some(&self.modes.light),
            CtxMode::Heavy => Some(&self.modes.heavy),
        }
    }
}

impl Default for CtxMode {
    fn default() -> Self {
        CtxMode::Light
    }
}

impl CtxModeProfile {
    fn validated(self) -> Self {
        let top_k = self.top_k.clamp(1, 200);
        let per_part_max_tokens = self.per_part_max_tokens.clamp(32, 4096);
        Self {
            top_k,
            per_part_max_tokens,
        }
    }
}

impl CtxModeConfig {
    fn validated(self) -> Self {
        Self {
            light: self.light.validated(),
            heavy: self.heavy.validated(),
        }
    }
}

impl UserConfig {
    pub fn load_embedding_processor(&self) -> Result<EmbeddingProcessor, color_eyre::eyre::Error> {
        let processor = match self.embedding {
            EmbeddingConfig {
                local: Some(ref local_config),
                ..
            } => {
                let embedder_config = LocalEmbeddingConfig {
                    model_id: local_config.model_id.clone(),
                    revision: None,
                    device_preference: self.embedding_local.device_preference,
                    cuda_device_index: self.embedding_local.cuda_device_index,
                    allow_fallback: self.embedding_local.allow_fallback,
                    approximate_gelu: self.embedding_local.approximate_gelu,
                    use_pth: self.embedding_local.use_pth,
                    model_batch_size: self.embedding_local.model_batch_size.max(1),
                    max_length: self.embedding_local.max_length,
                };
                EmbeddingProcessor::local(embedder_config)?
            }
            EmbeddingConfig {
                hugging_face: Some(ref hf),
                ..
            } => EmbeddingProcessor::new(EmbeddingSource::HuggingFace(HuggingFaceBackend::new(hf))),
            EmbeddingConfig {
                openai: Some(ref openai),
                ..
            } => EmbeddingProcessor::new(EmbeddingSource::OpenAI(OpenAIBackend::new(openai))),
            EmbeddingConfig {
                cozo: Some(ref cozo),
                ..
            } => EmbeddingProcessor::new(EmbeddingSource::Cozo(CozoBackend::new(cozo))),
            _ => {
                let embedder_config = LocalEmbeddingConfig {
                    model_id: "sentence-transformers/all-MiniLM-L6-v2".to_string(),
                    revision: None,
                    device_preference: self.embedding_local.device_preference,
                    cuda_device_index: self.embedding_local.cuda_device_index,
                    allow_fallback: self.embedding_local.allow_fallback,
                    approximate_gelu: self.embedding_local.approximate_gelu,
                    use_pth: self.embedding_local.use_pth,
                    model_batch_size: self.embedding_local.model_batch_size.max(1),
                    max_length: self.embedding_local.max_length,
                };
                EmbeddingProcessor::unnamed(embedder_config)?
            }
        };
        Ok(processor)
    }

    /// Save the configuration to the specified path.
    /// Note: API keys are not stored in this config (llm resolves keys from env via Router).
    pub fn save_to_path(
        &self,
        path: &std::path::Path,
        _redact_keys: bool,
    ) -> color_eyre::Result<()> {
        let toml_str = toml::to_string_pretty(self)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let dir = path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
        use std::io::Write as _;
        tmp.write_all(toml_str.as_bytes())?;
        tmp.flush()?;
        tmp.as_file().sync_all()?;
        tmp.persist(path)?;
        Ok(())
    }

    /// Load configuration from the specified path.
    pub fn load_from_path(path: &std::path::Path) -> color_eyre::Result<UserConfig> {
        let content = std::fs::read_to_string(path)?;
        let cfg: UserConfig = toml::from_str(&content)?;
        Ok(cfg)
    }

    /// Default config.toml path: ~/.config/ploke/config.toml
    pub fn default_config_path() -> std::path::PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join("ploke")
            .join("config.toml")
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct WorkspaceRegistry {
    #[serde(default = "default_workspace_registry_version")]
    pub version: u32,
    #[serde(default)]
    pub entries: Vec<WorkspaceRegistryEntry>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct WorkspaceRegistryEntry {
    pub workspace_id: String,
    pub workspace_name: String,
    pub workspace_root: std::path::PathBuf,
    pub snapshot_file: std::path::PathBuf,
    /// The crate that was chosen, if one was.
    pub focused_root: Option<std::path::PathBuf>,
    pub member_roots: Vec<std::path::PathBuf>,
    pub active_embedding_set_rel: Option<String>,
}

fn default_workspace_registry_version() -> u32 {
    1
}

impl Default for WorkspaceRegistry {
    fn default() -> Self {
        Self {
            version: Self::VERSION,
            entries: Vec::new(),
        }
    }
}

impl WorkspaceRegistry {
    /// Before 2, `focused_root` of a workspace with several members was the first by hash of its path.
    pub const VERSION: u32 = 2;

    pub fn load_from_path(path: &std::path::Path) -> color_eyre::Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let content = std::fs::read_to_string(path)?;
        let mut registry: Self = toml::from_str(&content)?;
        if registry.version < Self::VERSION {
            let several = |entry: &&mut WorkspaceRegistryEntry| entry.member_roots.len() > 1;
            for entry in registry.entries.iter_mut().filter(several) {
                entry.focused_root = None;
            }
            registry.version = Self::VERSION;
        }
        Ok(registry)
    }

    pub fn save_to_path(&self, path: &std::path::Path) -> color_eyre::Result<()> {
        let toml_str = toml::to_string_pretty(self)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let dir = path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
        use std::io::Write as _;
        tmp.write_all(toml_str.as_bytes())?;
        tmp.flush()?;
        tmp.as_file().sync_all()?;
        tmp.persist(path)?;
        Ok(())
    }

    pub fn default_registry_path() -> std::path::PathBuf {
        if let Some(path) =
            std::env::var_os(PLOKE_WORKSPACE_REGISTRY_PATH_ENV).filter(|path| !path.is_empty())
        {
            return std::path::PathBuf::from(path);
        }

        std::env::var_os("XDG_CONFIG_HOME")
            .filter(|path| !path.is_empty())
            .map(std::path::PathBuf::from)
            .or_else(dirs::config_dir)
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join("ploke")
            .join("workspaces.toml")
    }

    pub fn upsert(&mut self, entry: WorkspaceRegistryEntry) {
        if let Some(existing) = self
            .entries
            .iter_mut()
            .find(|existing| existing.workspace_id == entry.workspace_id)
        {
            *existing = entry;
        } else {
            self.entries.push(entry);
            self.entries
                .sort_by(|a, b| a.workspace_name.cmp(&b.workspace_name));
        }
    }
}

// Embedding configuration (unchanged)
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
/// Embedding backend configuration. Exactly one provider should be set.
pub struct EmbeddingConfig {
    pub local: Option<LocalModelConfig>,
    pub hugging_face: Option<HuggingFaceConfig>,
    pub openai: Option<OpenAIConfig>,
    pub cozo: Option<CozoConfig>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
/// Local embedding execution tuning (advanced).
pub struct LocalEmbeddingTuning {
    pub device_preference: DevicePreference,
    pub cuda_device_index: usize,
    pub allow_fallback: bool,
    pub approximate_gelu: bool,
    pub use_pth: bool,
    pub model_batch_size: usize,
    pub max_length: Option<usize>,
}

impl Default for LocalEmbeddingTuning {
    fn default() -> Self {
        Self {
            device_preference: DevicePreference::Auto,
            cuda_device_index: 0,
            allow_fallback: true,
            approximate_gelu: false,
            use_pth: false,
            model_batch_size: 8,
            max_length: None,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
/// Agent-specific editing controls used by proposal workflows.
pub struct EditingAgentConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_agent_min_confidence")]
    pub min_confidence: f32,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
/// Editing UI and agent behavior configuration.
pub struct EditingConfig {
    #[serde(default)]
    pub auto_confirm_edits: bool,
    #[serde(default)]
    pub agent: EditingAgentConfig,
}

fn default_agent_min_confidence() -> f32 {
    0.8
}

/// Chat/tool loop policy (timeouts, retries, limits).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ChatPolicy {
    #[serde(default = "default_tool_call_timeout_secs")]
    pub tool_call_timeout_secs: u64,
    #[serde(default = "default_tool_call_chain_limit")]
    pub tool_call_chain_limit: usize,
    /// Maximum consecutive calls to one tool within a session. `None` disables
    /// the guard. Calls are counted in provider order, and the batch that
    /// reaches the limit is allowed to settle before the session exhausts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_streak_limit: Option<usize>,
    #[serde(default)]
    pub tool_loop_mode: ToolLoopMode,
    #[serde(default)]
    pub retry_without_tools_on_404: bool,
    #[serde(default = "default_chat_timeout_strategy")]
    pub timeout_strategy: ChatTimeoutStrategy,
    #[serde(default = "default_timeout_base_secs")]
    pub timeout_base_secs: u64,
    #[serde(default = "default_error_retry_limit")]
    pub error_retry_limit: u32,
    #[serde(default = "default_length_retry_limit")]
    pub length_retry_limit: u32,
    #[serde(default = "default_malformed_retry_limit")]
    pub malformed_retry_limit: u32,
    #[serde(default = "default_repair_attempt_limit")]
    pub repair_attempt_limit: u32,
    #[serde(default = "default_length_continue_prompt")]
    pub length_continue_prompt: String,
    #[serde(default = "default_malformed_retry_prompt")]
    pub malformed_retry_prompt: String,
    #[serde(default)]
    pub tool_replay: ToolReplayPolicy,
}

impl Default for ChatPolicy {
    fn default() -> Self {
        Self {
            tool_call_timeout_secs: default_tool_call_timeout_secs(),
            tool_call_chain_limit: default_tool_call_chain_limit(),
            tool_streak_limit: None,
            tool_loop_mode: ToolLoopMode::default(),
            retry_without_tools_on_404: false,
            timeout_strategy: default_chat_timeout_strategy(),
            timeout_base_secs: default_timeout_base_secs(),
            error_retry_limit: default_error_retry_limit(),
            length_retry_limit: default_length_retry_limit(),
            malformed_retry_limit: default_malformed_retry_limit(),
            repair_attempt_limit: default_repair_attempt_limit(),
            length_continue_prompt: default_length_continue_prompt(),
            malformed_retry_prompt: default_malformed_retry_prompt(),
            tool_replay: ToolReplayPolicy::default(),
        }
    }
}

impl ChatPolicy {
    /// Clamp invalid values while preserving user intent.
    pub fn validated(self) -> Self {
        let tool_call_timeout_secs = self.tool_call_timeout_secs.clamp(5, 600);
        let tool_call_chain_limit = self.tool_call_chain_limit.clamp(1, 500);
        let tool_streak_limit = self.tool_streak_limit.map(|limit| limit.clamp(1, 500));
        let timeout_base_secs = self.timeout_base_secs.clamp(5, 600);
        let error_retry_limit = self.error_retry_limit.min(10);
        let length_retry_limit = self.length_retry_limit.min(5);
        let malformed_retry_limit = self.malformed_retry_limit.min(5);
        let repair_attempt_limit = self.repair_attempt_limit.clamp(1, 500);
        let timeout_strategy = self.timeout_strategy.validated();
        Self {
            tool_call_timeout_secs,
            tool_call_chain_limit,
            tool_streak_limit,
            tool_loop_mode: self.tool_loop_mode,
            retry_without_tools_on_404: self.retry_without_tools_on_404,
            timeout_strategy,
            timeout_base_secs,
            error_retry_limit,
            length_retry_limit,
            malformed_retry_limit,
            repair_attempt_limit,
            length_continue_prompt: self.length_continue_prompt,
            malformed_retry_prompt: self.malformed_retry_prompt,
            tool_replay: self.tool_replay.validated(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ToolLoopMode {
    #[default]
    Auto,
    Gated,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ToolReplayPolicy {
    #[serde(default = "default_tool_replay_max_file_lines")]
    pub max_file_lines: usize,
}

impl Default for ToolReplayPolicy {
    fn default() -> Self {
        Self {
            max_file_lines: default_tool_replay_max_file_lines(),
        }
    }
}

impl ToolReplayPolicy {
    fn validated(self) -> Self {
        Self {
            max_file_lines: self.max_file_lines.clamp(20, 2_000),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub enum ChatTimeoutStrategy {
    Backoff { attempts: Option<usize> },
    FixedRetry { attempts: usize },
    Strict,
}

impl Default for ChatTimeoutStrategy {
    fn default() -> Self {
        ChatTimeoutStrategy::FixedRetry { attempts: 3 }
    }
}

impl ChatTimeoutStrategy {
    fn validated(self) -> Self {
        match self {
            ChatTimeoutStrategy::Backoff { attempts } => ChatTimeoutStrategy::Backoff {
                attempts: attempts.map(|a| a.min(10)),
            },
            ChatTimeoutStrategy::FixedRetry { attempts } => ChatTimeoutStrategy::FixedRetry {
                attempts: attempts.clamp(0, 10),
            },
            ChatTimeoutStrategy::Strict => ChatTimeoutStrategy::Strict,
        }
    }
}

/// Retrieval/fusion preferences exposed to users.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RagUserConfig {
    #[serde(default = "default_top_k")]
    pub top_k: usize,
    #[serde(default = "default_rag_per_part_max_tokens")]
    pub per_part_max_tokens: usize,
    #[serde(default)]
    pub strategy: RetrievalStrategyUser,
    #[serde(default = "default_bm25_timeout_ms")]
    pub bm25_timeout_ms: u64,
    #[serde(default = "default_bm25_retry_backoff_ms")]
    pub bm25_retry_backoff_ms: Vec<u64>,
    #[serde(default)]
    pub strict_bm25_by_default: bool,
    #[serde(default)]
    pub rrf: RrfConfig,
    #[serde(default)]
    pub mmr: Option<MmrConfig>,
}

impl Default for RagUserConfig {
    fn default() -> Self {
        Self {
            top_k: default_top_k(),
            per_part_max_tokens: default_rag_per_part_max_tokens(),
            strategy: RetrievalStrategyUser::default(),
            bm25_timeout_ms: default_bm25_timeout_ms(),
            bm25_retry_backoff_ms: default_bm25_retry_backoff_ms(),
            strict_bm25_by_default: false,
            rrf: RrfConfig::default(),
            mmr: None,
        }
    }
}

impl RagUserConfig {
    pub fn validated(self) -> Self {
        let top_k = self.top_k.clamp(1, 200);
        let per_part_max_tokens = self.per_part_max_tokens.clamp(32, 4096);
        let bm25_timeout_ms = self.bm25_timeout_ms.clamp(10, 5_000);
        let bm25_retry_backoff_ms = if self.bm25_retry_backoff_ms.is_empty() {
            default_bm25_retry_backoff_ms()
        } else {
            self.bm25_retry_backoff_ms
        };
        let rrf = RrfConfig {
            k: self.rrf.k.clamp(1.0, 2000.0),
            weight_bm25: self.rrf.weight_bm25.clamp(0.0, 10.0),
            weight_dense: self.rrf.weight_dense.clamp(0.0, 10.0),
        };
        let mmr = self.mmr.map(|m| MmrConfig {
            lambda: m.lambda.clamp(0.0, 1.0),
            sim_metric: m.sim_metric,
            candidate_pool: m.candidate_pool.clamp(1, 500),
        });
        Self {
            top_k,
            per_part_max_tokens,
            strategy: self.strategy,
            bm25_timeout_ms,
            bm25_retry_backoff_ms,
            strict_bm25_by_default: self.strict_bm25_by_default,
            rrf,
            mmr,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub enum RetrievalStrategyUser {
    Dense,
    Sparse {
        strict: bool,
    },
    Hybrid {
        rrf: RrfConfig,
        mmr: Option<MmrConfig>,
    },
}

impl Default for RetrievalStrategyUser {
    fn default() -> Self {
        RetrievalStrategyUser::Hybrid {
            rrf: RrfConfig::default(),
            mmr: None,
        }
    }
}

impl RetrievalStrategyUser {
    pub fn to_runtime(&self) -> RetrievalStrategy {
        match self {
            RetrievalStrategyUser::Dense => RetrievalStrategy::Dense,
            RetrievalStrategyUser::Sparse { strict } => RetrievalStrategy::Sparse {
                strict: Some(*strict),
            },
            RetrievalStrategyUser::Hybrid { rrf, mmr } => RetrievalStrategy::Hybrid {
                rrf: *rrf,
                mmr: *mmr,
            },
        }
    }
}

fn default_tool_call_timeout_secs() -> u64 {
    30
}

fn default_message_verbosity_minimal() -> Vec<MessageVerbosity> {
    vec![
        MessageVerbosity::User {
            max_len: Some(1_024),
            syntax_highlighting: false,
        },
        MessageVerbosity::Assistant {
            max_len: Some(2_048),
            syntax_highlighting: false,
            truncate_prev_messages: true,
            truncated_len: Some(512),
        },
        MessageVerbosity::SysInfo {
            max_len: Some(220),
            verbosity: VerbosityLevel::Info,
        },
        MessageVerbosity::System {
            max_len: Some(220),
            verbosity: VerbosityLevel::Warn,
            display_init: false,
        },
    ]
}

fn default_message_verbosity_normal() -> Vec<MessageVerbosity> {
    vec![
        MessageVerbosity::User {
            max_len: None,
            syntax_highlighting: true,
        },
        MessageVerbosity::Assistant {
            max_len: None,
            syntax_highlighting: true,
            truncate_prev_messages: false,
            truncated_len: None,
        },
        MessageVerbosity::SysInfo {
            max_len: None,
            verbosity: VerbosityLevel::Info,
        },
        MessageVerbosity::System {
            max_len: Some(1_024),
            verbosity: VerbosityLevel::Warn,
            display_init: false,
        },
    ]
}

fn default_message_verbosity_verbose() -> Vec<MessageVerbosity> {
    vec![
        MessageVerbosity::User {
            max_len: None,
            syntax_highlighting: true,
        },
        MessageVerbosity::Assistant {
            max_len: None,
            syntax_highlighting: true,
            truncate_prev_messages: false,
            truncated_len: None,
        },
        MessageVerbosity::SysInfo {
            max_len: None,
            verbosity: VerbosityLevel::Debug,
        },
        MessageVerbosity::System {
            max_len: None,
            verbosity: VerbosityLevel::Debug,
            display_init: true,
        },
    ]
}

fn default_message_verbosity_custom() -> Vec<MessageVerbosity> {
    default_message_verbosity_normal()
}

fn default_message_verbosity_profile() -> MessageVerbosityProfile {
    MessageVerbosityProfile::Minimal
}

fn default_ctx_mode() -> CtxMode {
    CtxMode::Light
}

fn default_ctx_mode_config() -> CtxModeConfig {
    let light = CtxModeProfile {
        top_k: default_top_k(),
        per_part_max_tokens: default_rag_per_part_max_tokens(),
    };
    let heavy = CtxModeProfile {
        top_k: light.top_k.saturating_mul(3),
        per_part_max_tokens: light.per_part_max_tokens.saturating_mul(3),
    };
    CtxModeConfig { light, heavy }
}

fn default_tool_call_chain_limit() -> usize {
    100
}

fn default_tool_replay_max_file_lines() -> usize {
    200
}

fn default_chat_timeout_strategy() -> ChatTimeoutStrategy {
    ChatTimeoutStrategy::FixedRetry { attempts: 3 }
}

fn default_timeout_base_secs() -> u64 {
    30
}

fn default_error_retry_limit() -> u32 {
    2
}

fn default_length_retry_limit() -> u32 {
    1
}

fn default_malformed_retry_limit() -> u32 {
    1
}

fn default_repair_attempt_limit() -> u32 {
    4
}

fn default_length_continue_prompt() -> String {
    "Continue from where you left off. Do not repeat prior text.".to_string()
}

fn default_malformed_retry_prompt() -> String {
    "Your previous reply was rejected as a malformed function call: the provider \
     returned Python-style code (for example `print(default_api.<tool>(...))`) instead \
     of a structured tool call. Respond again with a single valid STRUCTURED tool call \
     using strict JSON arguments. Do not emit Python, code-interpreter text, or \
     `print(...)` wrappers. If your previous call targeted a symbol that may not exist, \
     re-verify the target against the available symbols before editing."
        .to_string()
}

fn default_top_k() -> usize {
    15
}

fn default_rag_per_part_max_tokens() -> usize {
    256
}

fn default_bm25_timeout_ms() -> u64 {
    250
}

fn default_bm25_retry_backoff_ms() -> Vec<u64> {
    vec![50, 100]
}

fn default_token_limit() -> u32 {
    8_196
}

fn default_tool_retries() -> u32 {
    2
}

fn default_max_leased_tokens() -> usize {
    2_048
}

fn default_llm_timeout_secs() -> u64 {
    ploke_llm::LLM_TIMEOUT_SECS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_state::core::RuntimeConfig;

    #[cfg(not(feature = "local_models"))]
    #[test]
    fn a_config_with_a_local_model_is_refused_by_a_build_without_them() {
        let mut config = UserConfig::default();
        config
            .load_embedding_processor()
            .expect("nothing was chosen");
        config.embedding.local = Some(LocalModelConfig {
            model_id: "sentence-transformers/all-MiniLM-L6-v2".into(),
        });
        let error = config.load_embedding_processor().expect_err("no model");
        assert!(error.to_string().contains("`local_models`"), "{error}");
    }

    /// A registry with a workspace of two members and one of a single member, each with a focus.
    fn registry_text(version: u32) -> String {
        let entry = |name: &str, members: &str| {
            format!(
                r#"
                [[entries]]
                workspace_id = "{name}"
                workspace_name = "{name}"
                workspace_root = "/{name}"
                snapshot_file = "/{name}.sqlite"
                focused_root = "/{name}/a"
                member_roots = [{members}]
                "#
            )
        };
        let two = entry("two", r#""/two/a", "/two/b""#);
        let one = entry("one", r#""/one/a""#);
        format!("version = {version}\n{two}{one}")
    }

    #[test]
    fn a_focus_nobody_chose_is_dropped_from_an_old_registry() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("registry.toml");
        let focus_after_load = |version| {
            std::fs::write(&path, registry_text(version)).expect("write registry");
            let registry = WorkspaceRegistry::load_from_path(&path).expect("load registry");
            assert_eq!(registry.version, WorkspaceRegistry::VERSION);
            let entries = registry.entries.into_iter();
            entries.map(|entry| entry.focused_root).collect::<Vec<_>>()
        };
        let [two, one] = ["/two/a", "/one/a"].map(|root| Some(std::path::PathBuf::from(root)));

        assert_eq!(focus_after_load(1), [None, one.clone()]);
        assert_eq!(focus_after_load(2), [two, one]);
    }

    #[test]
    fn toml_round_trip_defaults() {
        let toml = r#"
            command_style = "Slash"
            token_limit = 5000
            tool_retries = 3
            llm_timeout_secs = 40

            [chat_policy]
            tool_call_timeout_secs = 45
            tool_call_chain_limit = 50
            tool_loop_mode = "gated"
            retry_without_tools_on_404 = true
            timeout_base_secs = 20
            error_retry_limit = 4
            length_retry_limit = 2
            length_continue_prompt = "go on"
            timeout_strategy = { FixedRetry = { attempts = 2 } }
            tool_replay = { max_file_lines = 120 }

            [rag]
            top_k = 20
            per_part_max_tokens = 160
            bm25_timeout_ms = 300
            bm25_retry_backoff_ms = [50, 100]
            strict_bm25_by_default = true
            strategy = { Hybrid = { rrf = { k = 40.0, weight_bm25 = 1.0, weight_dense = 2.0 }, mmr = { lambda = 0.7, sim_metric = { Cosine = {} }, candidate_pool = 30 } } }

            [context_management]
            mode = "light"
            max_leased_tokens = 2400

            [context_management.modes.light]
            top_k = 20
            per_part_max_tokens = 160

            [context_management.modes.heavy]
            top_k = 60
            per_part_max_tokens = 480
        "#;

        let cfg: UserConfig = toml::from_str(toml).expect("toml parses");
        assert_eq!(cfg.tool_retries, 3);
        assert_eq!(cfg.chat_policy.tool_call_chain_limit, 50);
        assert_eq!(cfg.chat_policy.tool_loop_mode, ToolLoopMode::Gated);
        assert_eq!(cfg.chat_policy.tool_replay.max_file_lines, 120);
        assert_eq!(cfg.rag.top_k, 20);
        assert_eq!(cfg.rag.per_part_max_tokens, 160);
        assert_eq!(cfg.context_management.mode, CtxMode::Light);
        assert_eq!(cfg.context_management.modes.light.top_k, 20);
        assert_eq!(cfg.context_management.max_leased_tokens, 2400);

        let serialized = toml::to_string(&cfg).expect("serialize");
        assert!(serialized.contains("tool_retries"));
    }

    #[test]
    fn default_user_config_uses_serde_llm_timeout_default() {
        let cfg = UserConfig::default();
        assert_eq!(cfg.llm_timeout_secs, ploke_llm::LLM_TIMEOUT_SECS);
    }

    #[test]
    fn runtime_config_preserves_default_llm_timeout() {
        let runtime_cfg: RuntimeConfig = UserConfig::default().into();
        assert_eq!(runtime_cfg.llm_timeout_secs, ploke_llm::LLM_TIMEOUT_SECS);
    }

    #[test]
    fn chat_policy_validation_clamps_tool_replay_limits() {
        let validated = ChatPolicy {
            tool_replay: ToolReplayPolicy { max_file_lines: 5 },
            ..ChatPolicy::default()
        }
        .validated();
        assert_eq!(validated.tool_replay.max_file_lines, 20);

        let validated = ChatPolicy {
            tool_replay: ToolReplayPolicy {
                max_file_lines: 10_000,
            },
            ..ChatPolicy::default()
        }
        .validated();
        assert_eq!(validated.tool_replay.max_file_lines, 2_000);
    }

    #[test]
    fn chat_policy_validation_clamps_optional_tool_streak_limit() {
        let disabled = ChatPolicy::default().validated();
        assert_eq!(disabled.tool_streak_limit, None);

        let low = ChatPolicy {
            tool_streak_limit: Some(0),
            ..ChatPolicy::default()
        }
        .validated();
        assert_eq!(low.tool_streak_limit, Some(1));

        let high = ChatPolicy {
            tool_streak_limit: Some(1_000),
            ..ChatPolicy::default()
        }
        .validated();
        assert_eq!(high.tool_streak_limit, Some(500));
    }

    #[test]
    fn chat_policy_tool_streak_limit_round_trips_through_toml() {
        let enabled = ChatPolicy {
            tool_streak_limit: Some(15),
            ..ChatPolicy::default()
        };
        let text = toml::to_string(&enabled).expect("serialize chat policy");
        let decoded: ChatPolicy = toml::from_str(&text).expect("deserialize chat policy");
        assert_eq!(decoded.tool_streak_limit, Some(15));

        let disabled = toml::to_string(&ChatPolicy::default()).expect("serialize default policy");
        assert!(!disabled.contains("tool_streak_limit"));
    }
}
