use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::MacroCallOwner;

/// Code in the place of an item that the parser cannot name, so that the graph has no node for it: syntax of a newer
/// Rust, or what only an attribute macro turns into Rust, such as `const LIMIT: u8;` in an `impl`.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct UnreadItem {
    /// The code without its docs.
    pub text: String,
    /// From the folder of the package: `src/lib.rs`.
    pub file: PathBuf,
    /// Where the item belongs.
    pub owner: MacroCallOwner,
    pub span: (usize, usize),
    pub cfgs: Vec<String>,
}
