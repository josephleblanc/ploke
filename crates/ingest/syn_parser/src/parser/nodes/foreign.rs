use serde::{Deserialize, Serialize};

use super::*;

/// A `type Name;` in an `extern` block. The graph has no node for it: it is a type of unknown size in
/// nightly Rust, and a struct that a macro writes under `#[wasm_bindgen]`.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct ForeignType {
    pub name: String,
    pub owner: ModuleNodeId,
    pub span: (usize, usize),
    pub cfgs: Vec<String>,
}
