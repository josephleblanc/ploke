//! Embedding models that run on this computer. Without the feature `local_models`, only their settings are here: a config with
//! them is still read, and `EmbeddingProcessor::local` says that the build has none.

use serde::{Deserialize, Serialize};

#[cfg(feature = "local_models")]
mod embedder;
#[cfg(feature = "local_models")]
pub use embedder::{EmbeddingError, LocalEmbedder};

#[derive(Debug, Clone)]
pub struct EmbeddingConfig {
    pub model_id: String,
    pub revision: Option<String>,
    pub device_preference: DevicePreference,
    pub cuda_device_index: usize,
    pub allow_fallback: bool,
    pub approximate_gelu: bool,
    pub use_pth: bool,
    pub model_batch_size: usize,   // NEW: Configurable batch size
    pub max_length: Option<usize>, // NEW: Optional max length override
}

impl Default for EmbeddingConfig {
    fn default() -> Self {
        Self {
            model_id: "sentence-transformers/all-MiniLM-L6-v2".to_string(),
            revision: None,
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

#[derive(Debug, Clone, Copy, PartialEq, Default, Deserialize, Serialize)]
pub enum DevicePreference {
    #[default]
    Auto,
    ForceCpu,
    ForceGpu,
}
