//! Which items a run embeds, in which order, and what it reads for that.
#![cfg(test)]

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use cozo::{DataValue, ScriptMutability};
use ploke_core::embeddings::EmbeddingSet;
use ploke_db::multi_embedding::db_ext::EmbeddingExt;
use ploke_db::{Database, NodeType, TypedEmbedData};
use ploke_io::IoManagerHandle;
use ploke_test_utils::{setup_db_full_crate, setup_db_full_multi_embedding};
use tokio::sync::{broadcast, mpsc};
use uuid::Uuid;

use super::{CozoBackend, EmbeddingProcessor, EmbeddingSource, IndexStatus, IndexerTask};
use crate::cancel_token::CancellationToken;
use crate::error::EmbedError;
use crate::runtime::EmbeddingRuntime;

/// So small that the batches of a fixture cross from one kind of item to the next.
const SIZE: usize = 7;

fn task(db: cozo::Db<cozo::MemStorage>, embedder: EmbeddingProcessor) -> IndexerTask {
    let db = Arc::new(Database::new(db));
    let set = db.active_embedding_set.clone();
    let runtime = Arc::new(EmbeddingRuntime::from_shared_set(set, embedder));
    let (token, handle) = CancellationToken::new();
    let io = IoManagerHandle::new();
    IndexerTask::new(db, io, runtime, token, handle, Some(SIZE))
}

fn fixture() -> cozo::Db<cozo::MemStorage> {
    setup_db_full_multi_embedding("fixture_nodes").expect("the fixture is stored")
}

/// An embedder that always fails, with vectors of the same length as the mock's.
fn failing() -> EmbeddingProcessor {
    EmbeddingProcessor::new(EmbeddingSource::Cozo(CozoBackend {
        endpoint: "no service".to_string(),
        dimensions: 384,
    }))
}

/// Runs the indexer. Returns its result and the last status it reported.
async fn run(task: &IndexerTask) -> (Result<(), EmbedError>, IndexStatus) {
    let (progress, mut reports) = broadcast::channel(1000);
    let (_control, commands) = mpsc::channel(1);
    let result = task.run(Arc::new(progress), commands).await;
    let mut last = IndexStatus::Idle;
    while let Ok(report) = reports.try_recv() {
        last = report.status;
    }
    (result, last)
}

/// The batches as they were made until 2026-12-29: for each batch, a query for each kind with a cursor.
fn batch_by_cursor(db: &Database, cursors: &mut HashMap<NodeType, Uuid>) -> Vec<TypedEmbedData> {
    let mut batch = Vec::new();
    let mut count = 0;
    for ty in NodeType::primary_and_assoc_nodes() {
        if count == SIZE {
            break;
        }
        let cursor = cursors.get(&ty).copied().unwrap_or(Uuid::nil());
        let nodes = db.get_rel_with_cursor(ty, SIZE - count, cursor);
        let nodes = nodes.expect("the query runs");
        if let Some(last) = nodes.v.last() {
            cursors.insert(ty, last.id);
            count += nodes.v.len();
            batch.push(nodes);
        }
    }
    batch
}

/// Each item with all its fields. `EmbeddingData` cannot be compared itself.
fn in_text(batch: &[TypedEmbedData]) -> Vec<String> {
    let of_kind = |part: &TypedEmbedData| {
        let ty = part.ty;
        let items = part.v.iter().map(move |data| format!("{ty:?} {data:?}"));
        items.collect::<Vec<_>>()
    };
    batch.iter().flat_map(of_kind).collect()
}

/// Embeds everything in batches, and compares each batch with that of the queries with a cursor.
async fn expect_same_batches(db: cozo::Db<cozo::MemStorage>, least: usize) {
    let task = task(db, EmbeddingProcessor::new_mock());
    let mut cursors = HashMap::new();
    let mut pending = task.db.list_pending().expect("listed").into_iter();
    let mut count = 0;
    loop {
        let expected = batch_by_cursor(&task.db, &mut cursors);
        let batch = task.next_batch(&mut pending).expect("read");
        let batch = batch.unwrap_or_default();
        assert_eq!(in_text(&batch), in_text(&expected), "batch {count}");
        if batch.is_empty() {
            break;
        }
        // The next queries leave out what is embedded.
        task.process_batch(batch, |_, _| {})
            .await
            .expect("embedded");
        count += 1;
    }
    assert!(count >= least, "only {count} batches");
}

#[tokio::test]
async fn batches_of_a_fixture_are_those_of_the_cursor() {
    expect_same_batches(fixture(), 20).await;
}

#[tokio::test]
async fn batches_of_a_package_are_those_of_the_cursor() {
    let db = setup_db_full_crate("ploke-error").expect("the package is stored");
    expect_same_batches(db, 10).await;
}

/// Reading all links for each batch made the time grow with the square of the crate.
#[tokio::test]
async fn links_are_read_once_in_a_run() {
    let task = task(fixture(), EmbeddingProcessor::new_mock());
    let listed = task.db.list_pending().expect("listed");
    let script = "::remove syntax_edge";
    task.db
        .run_script(script, BTreeMap::new(), ScriptMutability::Mutable)
        .expect("the links are gone");

    let mut pending = listed.clone().into_iter();
    let mut read = Vec::new();
    while let Some(batch) = task.next_batch(&mut pending).expect("read without links") {
        read.extend(batch.iter().flat_map(|part| part.v.iter().map(|d| d.id)));
    }
    let listed: Vec<Uuid> = listed.into_iter().map(|item| item.id).collect();
    assert_eq!(read, listed);
}

/// Says that the file of some items is where there is none, so that their code cannot be read.
fn lose_a_file(db: &Database) -> BTreeSet<Uuid> {
    let listed = db.list_pending().expect("listed");
    let file = listed[0].file;
    let script = "?[owner_id, at, file_path, file_hash, file_docs, items, namespace] :=
        *file_mod{owner_id, file_hash, file_docs, items, namespace @ 'NOW'},
        owner_id = $file, at = 'ASSERT', file_path = '/no/such/file.rs'
        :put file_mod {owner_id, at => file_path, file_hash, file_docs, items, namespace}";
    let file_id = DataValue::Uuid(cozo::UuidWrapper(file));
    let params = BTreeMap::from([("file".to_string(), file_id)]);
    db.run_script(script, params, ScriptMutability::Mutable)
        .expect("the path is changed");
    let lost = listed.iter().filter(|item| item.file == file);
    lost.map(|item| item.id).collect()
}

fn left(db: &Database) -> BTreeSet<Uuid> {
    let listed = db.list_pending().expect("listed");
    listed.into_iter().map(|item| item.id).collect()
}

#[tokio::test]
async fn a_skipped_item_is_asked_for_once_in_a_run_and_again_in_the_next() {
    let task = task(fixture(), EmbeddingProcessor::new_mock());
    let lost = lose_a_file(&task.db);
    let all = task.db.count_unembedded_nonfiles().expect("counted");
    assert!(!lost.is_empty() && lost.len() < all);

    let (result, status) = run(&task).await;
    result.expect("a run ends, though some items stay without an embedding");
    assert_eq!(status, IndexStatus::Completed);
    assert_eq!(left(&task.db), lost);
    let asked = || {
        task.total_processed
            .load(std::sync::atomic::Ordering::SeqCst)
    };
    assert_eq!(asked(), all);

    let (result, _) = run(&task).await;
    result.expect("the next run ends too");
    assert_eq!(asked(), all + lost.len(), "only what has no embedding");
}

/// Until 2026-12-29 the next run went on after the batch that failed, so that its items stayed
/// without an embedding, though the run was reported as completed.
#[tokio::test]
async fn a_run_after_a_failed_one_embeds_what_failed() {
    let task = task(fixture(), failing());
    let all = left(&task.db);
    let (result, status) = run(&task).await;
    assert!(matches!(result, Err(EmbedError::NotImplemented(_))));
    assert!(matches!(status, IndexStatus::Failed(_)), "{status:?}");
    assert_eq!(left(&task.db), all);

    task.embedding_runtime
        .activate(
            &task.db,
            EmbeddingSet::default(),
            Arc::new(EmbeddingProcessor::new_mock()),
        )
        .expect("the embedder is replaced");
    let (result, status) = run(&task).await;
    result.expect("the second run ends");
    assert_eq!(status, IndexStatus::Completed);
    assert_eq!(left(&task.db), BTreeSet::new());
}
