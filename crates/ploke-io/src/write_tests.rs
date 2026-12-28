use crate::handle::IoManagerHandle;
use crate::{Diff, NsWriteSnippetData, PatchApplyOptions};
use ploke_core::file_hash::{FileHash, LargeFilePolicy};
use ploke_core::{CreateFileData, CreateFileResult, OnExists};
use ploke_core::{PROJECT_NAMESPACE_UUID, WriteSnippetData};
use ploke_error::{Error as PlokeError, FatalError};
use std::fs;
use tempfile::tempdir;
use uuid::Uuid;

const SIMPLE_NS_PATCH_DIFF: &str = r#"--- a/notes.txt
+++ b/notes.txt
@@ -1,3 +1,3 @@
 alpha
-beta
+delta
 gamma
"#;

fn compute_hash(content: &str) -> FileHash {
    FileHash::from_bytes(content.as_bytes())
}

#[tokio::test]
async fn test_create_file_success_and_hash() {
    let dir = tempdir().unwrap();
    let file_path = dir.path().join("new_file.rs");
    let content = "fn created() { let x = 1; }\n".to_string();

    let req = CreateFileData {
        id: Uuid::new_v4(),
        name: "new_file.rs".to_string(),
        file_path: file_path.clone(),
        content: content.clone(),
        namespace: PROJECT_NAMESPACE_UUID,
        on_exists: OnExists::Error,
        create_parents: false,
    };

    let handle = IoManagerHandle::new();
    let res = handle.create_file(req).await.unwrap();
    let out = res.expect("create should succeed");

    // Verify content on disk
    let disk = fs::read_to_string(&file_path).unwrap();
    assert_eq!(disk, content);

    // Verify hash matches recomputed
    let recomputed = compute_hash(&disk);
    assert_eq!(out.new_file_hash, recomputed);

    handle.shutdown().await;
}

#[tokio::test]
async fn test_create_file_exists_error_policy() {
    let dir = tempdir().unwrap();
    let file_path = dir.path().join("exists.rs");
    let content = "fn a() {}\n";
    fs::write(&file_path, content).unwrap();

    let req = CreateFileData {
        id: Uuid::new_v4(),
        name: "exists.rs".to_string(),
        file_path: file_path.clone(),
        content: content.to_string(),
        namespace: PROJECT_NAMESPACE_UUID,
        on_exists: OnExists::Error,
        create_parents: false,
    };

    let handle = IoManagerHandle::new();
    let res = handle.create_file(req).await.unwrap();
    assert!(res.is_err(), "expected AlreadyExists error");
    handle.shutdown().await;
}

#[tokio::test]
async fn test_write_splice_and_hash_recompute() {
    let dir = tempdir().unwrap();
    let file_path = dir.path().join("splice.rs");
    let initial = "fn foo() {}\n";
    fs::write(&file_path, initial).unwrap();

    let namespace = PROJECT_NAMESPACE_UUID;
    let expected = compute_hash(initial);

    let start = initial.find("foo").unwrap();
    let end = start + "foo".len();

    let req = WriteSnippetData {
        id: Uuid::new_v4(),
        name: "test_node".to_string(),
        file_path: file_path.clone(),
        expected_file_hash: expected,
        start_byte: start,
        end_byte: end,
        replacement: "bar".to_string(),
        namespace,
    };

    let handle = IoManagerHandle::new();
    let results = handle.write_snippets_batch(vec![req]).await.unwrap();
    assert_eq!(results.len(), 1);
    let wr = results
        .into_iter()
        .next()
        .unwrap()
        .expect("write should succeed");

    let new_content = fs::read_to_string(&file_path).unwrap();
    assert_eq!(new_content, "fn bar() {}\n");

    // Verify returned hash matches recomputed hash from file content
    let recomputed = compute_hash(&new_content);
    assert_eq!(wr.new_file_hash, recomputed);

    handle.shutdown().await;
}

#[tokio::test]
async fn test_write_invalid_range() {
    let dir = tempdir().unwrap();
    let file_path = dir.path().join("range.rs");
    let initial = "fn a() {}\n";
    fs::write(&file_path, initial).unwrap();

    let namespace = PROJECT_NAMESPACE_UUID;
    let expected = compute_hash(initial);

    // Invalid: end beyond length
    let req = WriteSnippetData {
        id: Uuid::new_v4(),
        name: "range_node".to_string(),
        file_path: file_path.clone(),
        expected_file_hash: expected,
        start_byte: 0,
        end_byte: initial.len() + 10,
        replacement: "x".to_string(),
        namespace,
    };

    let handle = IoManagerHandle::new();
    let results = handle.write_snippets_batch(vec![req]).await.unwrap();
    assert!(results[0].is_err(), "expected OutOfRange error");

    handle.shutdown().await;
}

#[tokio::test]
async fn test_write_batch_ns_applies_patch_and_returns_new_hash() {
    let dir = tempdir().unwrap();
    let file_path = dir.path().join("notes.txt");
    fs::write(&file_path, "alpha\nbeta\ngamma\n").unwrap();

    let expected_hash =
        crate::actor::read_and_compute_hash(&file_path, LargeFilePolicy::Skip, u64::MAX)
            .expect("hash file")
            .expect("hash outcome");

    let req = NsWriteSnippetData {
        id: Uuid::new_v4(),
        file_path: file_path.clone(),
        expected_file_hash: Some(expected_hash),
        namespace: PROJECT_NAMESPACE_UUID,
        diff: Diff::from(SIMPLE_NS_PATCH_DIFF.to_string()),
        options: PatchApplyOptions::default(),
        large_file_policy: LargeFilePolicy::Skip,
    };

    let handle = IoManagerHandle::new();
    let results = handle.write_batch_ns(vec![req]).await.unwrap();
    assert_eq!(results.len(), 1);
    let write_result = results
        .into_iter()
        .next()
        .unwrap()
        .expect("ns patch should succeed");

    let new_content = fs::read_to_string(&file_path).unwrap();
    assert_eq!(new_content, "alpha\ndelta\ngamma\n");
    assert_ne!(write_result.new_file_hash, expected_hash);

    handle.shutdown().await;
}

#[tokio::test]
async fn test_write_roots_enforcement() {
    let root_dir = tempdir().unwrap();
    let outside_dir = tempdir().unwrap();

    // File outside the configured root
    let file_path = outside_dir.path().join("outside.rs");
    let initial = "fn z() {}\n";
    fs::write(&file_path, initial).unwrap();

    let namespace = PROJECT_NAMESPACE_UUID;
    let expected = compute_hash(initial);

    let req = WriteSnippetData {
        id: Uuid::new_v4(),
        name: "outside_node".to_string(),
        file_path: file_path.clone(),
        expected_file_hash: expected,
        start_byte: 0,
        end_byte: initial.len(),
        replacement: "fn z() { let _ = 1; }\n".to_string(),
        namespace,
    };

    // Build handle with roots restricted to root_dir
    let handle = crate::builder::IoManagerBuilder::default()
        .with_roots([root_dir.path().to_path_buf()])
        .build();

    let results = handle.write_snippets_batch(vec![req]).await.unwrap();
    assert!(
        results[0].is_err(),
        "expected write to be rejected due to path outside configured roots"
    );

    handle.shutdown().await;
}

#[tokio::test]
async fn test_write_refuses_a_result_that_does_not_parse() {
    let dir = tempdir().unwrap();
    let file_path = dir.path().join("broken.rs");
    let initial = "fn a() {}\n";
    fs::write(&file_path, initial).unwrap();

    let req = WriteSnippetData {
        id: Uuid::new_v4(),
        name: "a".to_string(),
        file_path: file_path.clone(),
        expected_file_hash: compute_hash(initial),
        start_byte: 0,
        end_byte: initial.len(),
        replacement: "fn {".to_string(),
        namespace: PROJECT_NAMESPACE_UUID,
    };

    let handle = IoManagerHandle::new();
    let results = handle.write_snippets_batch(vec![req]).await.unwrap();
    assert!(matches!(
        &results[0],
        Err(PlokeError::Fatal(FatalError::SyntaxError(..)))
    ));
    assert_eq!(fs::read_to_string(&file_path).unwrap(), initial);

    handle.shutdown().await;
}

#[tokio::test]
async fn test_write_refuses_a_file_with_a_new_comment() {
    let dir = tempdir().unwrap();
    let file_path = dir.path().join("comment.rs");
    let indexed = "fn a() {}\nfn b() {}\n";
    let changed = "// 9bytes\nfn a() {}\nfn b() {}\n";
    fs::write(&file_path, changed).unwrap();

    // `b` as it was indexed. After the comment, those bytes hold `a`.
    let req = WriteSnippetData {
        id: Uuid::new_v4(),
        name: "b".to_string(),
        file_path: file_path.clone(),
        expected_file_hash: compute_hash(indexed),
        start_byte: indexed.find("fn b").unwrap(),
        end_byte: indexed.len(),
        replacement: "fn b() { a() }\n".to_string(),
        namespace: PROJECT_NAMESPACE_UUID,
    };
    assert_eq!(&changed[req.start_byte..req.end_byte], "fn a() {}\n");

    let handle = IoManagerHandle::new();
    let results = handle.write_snippets_batch(vec![req]).await.unwrap();
    assert!(matches!(
        &results[0],
        Err(PlokeError::Fatal(FatalError::ContentMismatch { path, .. })) if *path == file_path
    ));
    assert_eq!(fs::read_to_string(&file_path).unwrap(), changed);

    handle.shutdown().await;
}
