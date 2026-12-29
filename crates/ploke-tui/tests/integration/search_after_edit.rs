//! Search by meaning after an edit: an item is found by the code that it has now, not by what it had before.

use std::path::PathBuf;
use std::sync::Arc;

use ploke_core::RetrievalScope;
use ploke_core::embeddings::{
    EmbeddingModelId, EmbeddingProviderSlug, EmbeddingSet, EmbeddingShape,
};
use ploke_embed::indexer::EmbeddingProcessor;
use ploke_tui::app_state::scan_paths_for_change_for_test;

use super::search_after_indexing::{Indexed, SOURCE};

const OLD: &str = "pub fn plain() -> &'static str {\n    \"zanzibar\"\n}";
const NEW: &str = "pub fn plain() -> &'static str {\n    \"madagascar\"\n}";
const GLOW: &str = "pub fn glow(&self) -> &'static str {\n        \"tungsten\"\n    }";

impl Indexed {
    /// Writes these files in `src`, and does what the app does then.
    async fn edit(&self, files: &[(&str, &str)]) {
        let path = |name: &str| self.root().join("src").join(name);
        for (name, text) in files {
            std::fs::write(path(name), text).expect("write source");
        }
        let paths: Vec<PathBuf> = files.iter().map(|(name, _)| path(name)).collect();
        let (sender, receiver) = tokio::sync::oneshot::channel();
        scan_paths_for_change_for_test(&self.state, &self.event_bus, paths, sender)
            .await
            .expect("scan");
        receiver.await.expect("scan result").expect("changed files");
        self.index(false).await;
    }

    /// The code of the items that search by meaning returns for `code`. Made-up vectors of different texts are so far
    /// apart that it returns only items that were embedded with the same text.
    async fn found_by(&self, code: &str) -> Vec<String> {
        let rag = self.state.rag.as_ref().expect("rag service");
        let hits = rag
            .search(code, 10, RetrievalScope::LoadedWorkspace)
            .await
            .expect("search");
        let ids = hits.into_iter().map(|(id, _)| id).collect();
        let nodes = self.state.db.get_snippet_nodes_ordered(ids).expect("nodes");
        let snippets = self.state.io_handle.get_snippets_batch(nodes).await;
        let snippets = snippets.expect("io manager").into_iter();
        snippets.collect::<Result<_, _>>().expect("the code")
    }

    fn use_model(&self, model: &str) -> EmbeddingSet {
        let before = self.state.db.with_active_set(|set| set.clone()).unwrap();
        let set = EmbeddingSet::new(
            EmbeddingProviderSlug::new_from_str("test"),
            EmbeddingModelId::new_from_str(model),
            EmbeddingShape::new_dims_default(384),
        );
        self.activate(set);
        before
    }

    fn activate(&self, set: EmbeddingSet) {
        let embedder = Arc::new(EmbeddingProcessor::new_mock());
        let runtime = &self.state.embedder;
        runtime
            .activate(&self.state.db, set, embedder)
            .expect("another model");
    }
}

#[tokio::test]
async fn an_edited_item_is_found_by_its_new_code_only() {
    let indexed = Indexed::new().await;
    assert_eq!(indexed.found_by(OLD).await, [OLD]);

    let edited = SOURCE.replace("zanzibar", "madagascar");
    indexed.edit(&[("lib.rs", &edited)]).await;

    assert_eq!(indexed.found_by(OLD).await, [""; 0]);
    assert_eq!(indexed.found_by(NEW).await, [NEW]);
    // Embedded again with the file, though its code is the same
    assert_eq!(indexed.found_by(GLOW).await, [GLOW]);
}

#[tokio::test]
async fn a_deleted_item_is_not_found() {
    let indexed = Indexed::new().await;
    indexed.edit(&[("lib.rs", &SOURCE.replace(OLD, ""))]).await;
    assert_eq!(indexed.found_by(OLD).await, [""; 0]);
}

#[tokio::test]
async fn a_moved_item_is_found_once() {
    let lib = format!("pub mod other;\n{SOURCE}");
    let indexed = Indexed::with_files(&[("lib.rs", &lib), ("other.rs", "pub struct Vase;")]).await;
    let other = format!("pub struct Vase;\n{NEW}");
    let moved = [("lib.rs", &*lib.replace(OLD, "")), ("other.rs", &*other)];
    indexed.edit(&moved).await;

    assert_eq!(indexed.found_by(OLD).await, [""; 0]);
    assert_eq!(indexed.found_by(NEW).await, [NEW]);
}

#[tokio::test]
async fn an_edit_replaces_the_vectors_of_every_model() {
    let indexed = Indexed::new().await;
    let first = indexed.use_model("second");
    indexed.index(false).await;
    assert_eq!(indexed.found_by(OLD).await, [OLD]);

    let edited = SOURCE.replace("zanzibar", "madagascar");
    indexed.edit(&[("lib.rs", &edited)]).await;
    assert_eq!(indexed.found_by(OLD).await, [""; 0]);
    assert_eq!(indexed.found_by(NEW).await, [NEW]);

    indexed.activate(first);
    assert_eq!(indexed.found_by(OLD).await, [""; 0]);
    indexed.index(false).await;
    assert_eq!(indexed.found_by(OLD).await, [""; 0]);
    assert_eq!(indexed.found_by(NEW).await, [NEW]);
}
