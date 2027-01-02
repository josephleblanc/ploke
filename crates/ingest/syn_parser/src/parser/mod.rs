pub mod bodies;
pub mod channel;
pub mod code;
pub mod diagnostics;
#[cfg_attr(not(feature = "expand_macros"), allow(dead_code))]
pub(crate) mod expand;
pub mod graph; // Make these public
pub mod macro_records;
pub mod nodes;
pub mod relations;
pub mod std_source;
pub mod type_nodes;
pub mod type_slots;
pub mod types;
pub mod utils;
pub mod visibility;
pub mod visitor;

// Re-export key items
pub use self::channel::{ParserMessage, create_parser_channel};
pub use self::expand::{
    BuildFeatures, BuiltFile, BuiltPackage, BuiltText, KnownPackages, Lost, ScriptProblem,
    TokenStream, TokenTree, Unfollowed, UnreadFile, Unrecorded, is_standard,
};
pub use self::graph::{CodeGraph, ParsedCodeGraph};
pub use self::utils::ExtractSpan;
pub use self::visitor::analyze_files_parallel;
