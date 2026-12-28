//! What happens to stored positions when a file changes outside ploke.
//!
//! Positions are byte offsets, so any change of bytes makes them wrong, including a new comment or `cargo fmt`.

use ploke_core::{EmbeddingData, WriteSnippetData};
use ploke_db::to_uuid;
use ploke_error::{Error, FatalError};
use ploke_tui::app_state::scan_paths_for_change_for_test;

use super::search_after_indexing::{Indexed, SOURCE};

const PLAIN: &str = "pub fn plain() -> &'static str {\n    \"zanzibar\"\n}";

impl Indexed {
    /// Puts a comment above the code. No token changes, but every byte offset does.
    fn add_comment(&self) -> String {
        let changed = format!("// a comment\n{SOURCE}");
        std::fs::write(&self.source_file, &changed).expect("write source");
        changed
    }

    fn stored(&self, name: &str) -> EmbeddingData {
        let script = format!(r#"?[id] := *function {{ id, name: "{name}" @ 'NOW' }}"#);
        let rows = self.state.db.raw_query(&script).expect("function").rows;
        assert_eq!(rows.len(), 1, "one function named {name}");
        let id = to_uuid(&rows[0][0]).expect("id");
        let mut nodes = self
            .state
            .db
            .get_snippet_nodes_ordered(vec![id])
            .expect("stored function");
        nodes.remove(0)
    }

    async fn read(&self, node: EmbeddingData) -> Result<String, Error> {
        let mut snippets = self
            .state
            .io_handle
            .get_snippets_batch(vec![node])
            .await
            .expect("io manager");
        snippets.remove(0)
    }
}

#[tokio::test]
async fn rescan_notices_a_new_comment() {
    let indexed = Indexed::new().await;
    indexed.add_comment();

    let (tx, rx) = tokio::sync::oneshot::channel();
    let paths = vec![indexed.source_file.clone()];
    scan_paths_for_change_for_test(&indexed.state, &indexed.event_bus, paths, tx)
        .await
        .expect("scan");

    let changed = rx.await.expect("scan result");
    assert_eq!(changed, Some(vec![indexed.source_file.clone()]));
    let code = indexed.read(indexed.stored("plain")).await.expect("read");
    assert_eq!(code, PLAIN);
}

#[tokio::test]
async fn reading_a_stale_position_is_refused() {
    let indexed = Indexed::new().await;
    let node = indexed.stored("plain");
    indexed.add_comment();

    let result = indexed.read(node).await;
    assert!(
        matches!(&result, Err(Error::Fatal(FatalError::ContentMismatch { path, .. })) if *path == indexed.source_file),
        "expected a content mismatch, got {result:?}"
    );
}

#[tokio::test]
async fn editing_a_stale_position_is_refused() {
    let indexed = Indexed::new().await;
    let node = indexed.stored("plain");
    let changed = indexed.add_comment();

    let edit = WriteSnippetData {
        id: node.id,
        name: node.name,
        file_path: node.file_path,
        expected_file_hash: node.file_hash,
        start_byte: node.start_byte,
        end_byte: node.end_byte,
        replacement: "pub fn plain() {}".to_string(),
        namespace: node.namespace,
    };
    let mut results = indexed
        .state
        .io_handle
        .write_snippets_batch(vec![edit])
        .await
        .expect("io manager");

    let result = results.remove(0);
    assert!(
        matches!(&result, Err(Error::Fatal(FatalError::ContentMismatch { path, .. })) if *path == indexed.source_file),
        "expected a content mismatch, got {result:?}"
    );
    let on_disk = std::fs::read_to_string(&indexed.source_file).expect("read source");
    assert_eq!(on_disk, changed, "a refused edit must leave the file alone");
}
