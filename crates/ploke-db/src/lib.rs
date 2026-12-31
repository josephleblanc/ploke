//! High-performance text retrieval from code graph database
#![allow(unused_variables, unused_imports, dead_code)]

extern crate self as ploke_db;

pub mod bm25_index;
#[cfg(feature = "body_uses")]
pub mod code_uses;
mod database;
mod error;
pub mod get_by_id;
pub mod helpers;
mod index;
mod item_docs;
mod item_text;
pub mod macro_calls;
pub mod neighbors;
pub mod observability;
pub mod one_text;
pub mod package_links;
mod query;
mod result;
mod store_crate;
mod store_member;
pub(crate) mod utils;

pub mod tool_query;
pub mod type_graph;

pub mod multi_embedding;

pub use database::RestoredEmbeddingSet;
pub use database::{
    CrateContextRow, Database, NamespaceExportArtifact, NamespaceImportConflictReport,
    NamespaceImportError, NamespaceImportResult, NamespaceRemovalResult, QueryContext,
    TypedEmbedData, to_usize, to_uuid,
};
pub use error::DbError;
pub use store_member::{ReadPackage, StoreCrateError, StoredMembers};
pub use index::hnsw::{
    SearchHit, SimilarArgs, create_index, create_index_for_set, create_index_primary,
    create_index_primary_with_index, create_index_warn, hnsw_all_types, hnsw_of_type,
    replace_index_warn, search_similar, search_similar_args,
};
pub use observability::{
    CodeEditProposal, ConversationTurn, ObservabilityStore, ToolCallDone, ToolCallReq, ToolStatus,
    Validity,
};
pub use ploke_error::PrettyDebug;
pub use query::{
    QueryBuilder,
    builder::FieldValue,
    builder::NodeType,
    callbacks::{Callback, CallbackManager},
};

pub use result::typed_rows;

pub use result::{CodeSnippet, QueryResult, ResultFormatter};
pub use type_graph::{
    TypeContainmentEdge, TypeContainmentKind, TypeContextCandidate, TypeContextOptions,
    TypeContextRelation, TypeContextSeed, TypeLinkGap, TypeRelationKind, TypeTargetPath,
    TypeUseCoordinate, TypeUseRole, TypeUseRoot,
};
