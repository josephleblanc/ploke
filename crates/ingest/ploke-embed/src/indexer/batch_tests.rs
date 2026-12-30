//! Which items a run embeds, in which order, and what it reads for that.
#![cfg(test)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use cozo::{DataValue, ScriptMutability};
use ploke_core::embeddings::EmbeddingSet;
use ploke_db::multi_embedding::db_ext::EmbeddingExt;
use ploke_db::{Database, NodeType, TypedEmbedData};
use ploke_io::IoManagerHandle;
use ploke_test_utils::{setup_db_full_crate, setup_db_full_multi_embedding};
use tokio::sync::{broadcast, watch};
use uuid::Uuid;

use super::{
    CozoBackend, EmbeddingProcessor, EmbeddingSource, IndexStatus, IndexerCommand, IndexerTask,
    read_all_snippets,
};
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
    let (_control, commands) = watch::channel(IndexerCommand::Resume);
    let result = task.run(Arc::new(progress), commands).await;
    let mut last = IndexStatus::Idle;
    while let Ok(report) = reports.try_recv() {
        last = report.status;
    }
    (result, last)
}

/// Each item with all its fields. `EmbeddingData` cannot be compared itself.
fn in_text(batch: &[TypedEmbedData]) -> Vec<String> {
    let of_kind = |part: &TypedEmbedData| {
        let ty = part.ty;
        let items = part.clone().into_items();
        items
            .map(move |item| format!("{ty:?} {item:?}"))
            .collect::<Vec<_>>()
    };
    batch.iter().flat_map(of_kind).collect()
}

/// Embeds everything in batches, and compares them with the items of each kind in one page.
///
/// The pages themselves are no batches to compare with: a page that has the module of a file is one item short, and
/// one that has nothing else ended the kind, so that the items after it stayed without an embedding.
async fn expect_all_in_batches(db: cozo::Db<cozo::MemStorage>, least: usize) {
    let task = task(db, EmbeddingProcessor::new_mock());
    let page = |ty| task.db.get_rel_with_cursor(ty, 100_000, Uuid::nil());
    let pages = NodeType::primary_and_assoc_nodes().map(|ty| page(ty).expect("a page"));
    let ids = pages.iter().flat_map(|part| part.clone().into_items());
    let ids = ids.map(|item| item.id()).collect::<Vec<_>>();
    let count = ids.len();
    let mut texts: BTreeMap<Uuid, String> = ids.into_iter().zip(in_text(&pages)).collect();
    assert_eq!(texts.len(), count, "an item is there twice");
    assert!(texts.len() > least * SIZE, "only {}", texts.len());

    // The kinds one after the other, and in each the files, so that a batch has to read few files
    let listed = task.db.list_pending().expect("listed");
    let kinds: Vec<_> = listed.chunk_by(|a, b| a.ty == b.ty).collect();
    let mut order = NodeType::primary_and_assoc_nodes().into_iter();
    assert!(kinds.iter().all(|kind| order.any(|ty| ty == kind[0].ty)));
    for kind in kinds {
        let files: BTreeSet<_> = kind.iter().map(|item| item.file).collect();
        let parts = kind.chunk_by(|a, b| a.file == b.file).count();
        assert_eq!(parts, files.len(), "{:?}", kind[0].ty);
    }
    let expected = listed.iter().map(|item| texts.remove(&item.id));
    let expected: Vec<_> = expected.map(|text| text.expect("in a page")).collect();
    assert_eq!(texts, BTreeMap::new(), "not listed");

    let mut pending = listed.into_iter();
    for (count, expected) in expected.chunks(SIZE).enumerate() {
        let batch = task.next_batch(&mut pending).expect("read");
        let batch = batch.expect("more items");
        assert_eq!(in_text(&batch), expected, "batch {count}");
        task.process_batch(batch, |_, _| {})
            .await
            .expect("embedded");
    }
    assert!(task.next_batch(&mut pending).expect("read").is_none());
}

#[tokio::test]
async fn batches_have_every_item_of_a_fixture() {
    expect_all_in_batches(fixture(), 20).await;
}

#[tokio::test]
async fn batches_have_every_item_of_a_package() {
    let db = setup_db_full_crate("ploke-error").expect("the package is stored");
    expect_all_in_batches(db, 10).await;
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
        let items = batch.into_iter().flat_map(TypedEmbedData::into_items);
        read.extend(items.map(|item| item.id()));
    }
    let listed: Vec<Uuid> = listed.into_iter().map(|item| item.id).collect();
    assert_eq!(read, listed);
}

/// Says that the file of some items is where there is none, so that their code cannot be read.
fn lose_a_file(db: &Database) -> BTreeSet<Uuid> {
    let listed = db.list_pending().expect("listed");
    let file = listed[0].file;
    let script = "?[owner_id, at, file_path, file_hash, file_docs, items, declared_by, namespace] :=
        *file_mod{owner_id, file_hash, file_docs, items, declared_by, namespace @ 'NOW'},
        owner_id = $file, at = 'ASSERT', file_path = '/no/such/file.rs'
        :put file_mod {owner_id, at => file_path, file_hash, file_docs, items, declared_by, namespace}";
    let file_id = DataValue::Uuid(cozo::UuidWrapper(file));
    let params = BTreeMap::from([("file".to_string(), file_id)]);
    db.run_script(script, params, ScriptMutability::Mutable)
        .expect("the path is changed");
    let lost = listed.iter().filter(|item| item.file == file);
    lost.map(|item| item.id).collect()
}

/// The model takes seconds. A rescan that is stored in that time removes the vectors of all items in a changed file, so
/// none may come back.
#[tokio::test]
async fn an_item_whose_file_changed_since_its_batch_was_read_gets_no_vector() {
    let task = task(fixture(), EmbeddingProcessor::new_mock());
    let mut listed = task.db.list_pending().expect("listed");
    let file = listed[0].file;
    let (mut changed, mut others): (Vec<_>, Vec<_>) =
        listed.drain(..).partition(|item| item.file == file);
    (changed.truncate(2), others.truncate(3));
    let items = changed.iter().chain(&others).copied().collect::<Vec<_>>();
    let batch = task.db.read_pending(&items).expect("read");

    let script = "?[owner_id, at, file_path, file_hash, file_docs, items, declared_by, namespace] :=
        *file_mod{owner_id, file_path, file_docs, items, declared_by, namespace @ 'NOW'},
        owner_id = $file, at = 'ASSERT', file_hash = $hash
        :put file_mod {owner_id, at => file_path, file_hash, file_docs, items, declared_by, namespace}";
    let params = BTreeMap::from([
        ("file".to_string(), DataValue::Uuid(cozo::UuidWrapper(file))),
        ("hash".to_string(), DataValue::Bytes(vec![1; 32])),
    ]);
    task.db
        .run_script(script, params, ScriptMutability::Mutable)
        .expect("the file changed");
    task.process_batch(batch, |_, _| {}).await.expect("done");
    let left = left(&task.db);
    assert!(changed.iter().all(|item| left.contains(&item.id)));
    assert!(others.iter().all(|item| !left.contains(&item.id)));
}

/// Embeds a fixture with a model that gives another vector each time it is asked, and checks that it was asked for each
/// text once. Returns the items of each text, and the number of the batch of each.
async fn each_text_is_asked_once(fixture: &'static str) -> BTreeMap<String, Vec<(Uuid, usize)>> {
    let uneven = EmbeddingProcessor::new(EmbeddingSource::Cozo(CozoBackend {
        endpoint: "mock://uneven".to_string(),
        dimensions: 384,
    }));
    let db = setup_db_full_multi_embedding(fixture).expect("the fixture is stored");
    let task = task(db, uneven);
    let mut texts = read_all_snippets(&task.db, &task.io).await.expect("texts");
    let listed = task.db.list_pending().expect("listed").into_iter();
    let places: Vec<Uuid> = listed.map(|item| item.id).collect();
    // The docs of files and impls are for word search, and have no vector
    texts.retain(|id, _| places.contains(id));
    assert_eq!(texts.len(), places.len());
    let batch_of = |id: &Uuid| places.iter().position(|item| item == id).unwrap() / SIZE;
    let mut groups: BTreeMap<&String, Vec<Uuid>> = BTreeMap::new();
    for (id, text) in &texts {
        groups.entry(text).or_default().push(*id);
    }

    let (result, _) = run(&task).await;
    result.expect("a run");
    let vectors = task.db.current_vectors(&texts.keys().copied().collect());
    let vectors = vectors.expect("vectors");
    assert_eq!(vectors.len(), texts.len());
    let mut different = BTreeSet::new();
    for (text, ids) in &groups {
        let first = &vectors[&ids[0]];
        assert!(ids.iter().all(|id| &vectors[id] == first), "{text}");
        different.insert(first.iter().map(|part| part.to_bits()).collect::<Vec<_>>());
    }
    assert_eq!(different.len(), groups.len(), "other texts, other vectors");
    let groups = groups.into_iter().map(|(text, ids)| {
        let ids = ids.into_iter().map(|id| (id, batch_of(&id)));
        (text.clone(), ids.collect())
    });
    groups.collect()
}

/// Asks for each text once in a run, over all its batches.
#[tokio::test]
async fn items_with_the_same_text_get_the_same_vector() {
    let groups = each_text_is_asked_once("fixture_nodes").await;
    let far = |items: &Vec<(Uuid, usize)>| items.iter().any(|(_, batch)| *batch != items[0].1);
    assert!(groups.values().any(far), "equal texts in one batch only");
}

/// `logical_mod_1` and `logical_mod_2` are both `shared_target.rs`.
#[tokio::test]
async fn the_text_of_a_file_with_two_modules_goes_to_the_model_once() {
    let groups = each_text_is_asked_once("fixture_spp_edge_cases").await;
    let mut shared = groups.iter();
    let shared = shared.find(|(text, _)| text.contains("fn item_in_shared_target"));
    assert_eq!(shared.expect("the function").1.len(), 2);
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

/// Starts a run of `task` that is told to pause before its first batch, and waits until it does.
async fn paused(
    task: &Arc<IndexerTask>,
) -> (
    watch::Sender<IndexerCommand>,
    tokio::task::JoinHandle<Result<(), EmbedError>>,
    broadcast::Receiver<super::IndexingStatus>,
) {
    let (progress, mut reports) = broadcast::channel(1000);
    let (control, commands) = watch::channel(IndexerCommand::Pause);
    let task = Arc::clone(task);
    let run = tokio::spawn(async move { task.run(Arc::new(progress), commands).await });
    while reports.recv().await.expect("a report").status != IndexStatus::Paused {}
    (control, run, reports)
}

async fn last(mut reports: broadcast::Receiver<super::IndexingStatus>) -> IndexStatus {
    let mut last = IndexStatus::Idle;
    while let Ok(report) = reports.recv().await {
        last = report.status;
    }
    last
}

#[tokio::test]
async fn a_paused_run_leaves_nothing_out_when_it_goes_on() {
    let task = Arc::new(task(fixture(), EmbeddingProcessor::new_mock()));
    let all = left(&task.db);
    let (control, run, reports) = paused(&task).await;
    assert_eq!(left(&task.db), all);
    control
        .send(IndexerCommand::Resume)
        .expect("the run hears it");
    run.await.expect("no panic").expect("the run ends");
    assert_eq!(last(reports).await, IndexStatus::Completed);
    assert_eq!(left(&task.db), BTreeSet::new());
}

/// The items of all runs were counted together, so that a later run which was cancelled counted as completed.
#[tokio::test]
async fn a_cancelled_run_is_reported_as_cancelled_also_after_another() {
    let task = Arc::new(task(fixture(), EmbeddingProcessor::new_mock()));
    run(&task).await.0.expect("the first run ends");
    let set = task.db.with_active_set(|set| set.clone()).expect("a set");
    let drop_vectors = format!("::remove {}", set.rel_name);
    let dropped = task.db.raw_query_mut(&drop_vectors);
    dropped.expect("the vectors are deleted");
    let made = task.db.ensure_vector_embedding_relation(&set);
    made.expect("an empty table");
    let all = left(&task.db);
    assert!(!all.is_empty());

    let (control, run, reports) = paused(&task).await;
    control
        .send(IndexerCommand::Cancel)
        .expect("the run hears it");
    run.await.expect("no panic").expect("the run ends");
    assert_eq!(last(reports).await, IndexStatus::Cancelled);
    assert_eq!(left(&task.db), all);
}

#[tokio::test]
async fn a_run_during_which_items_are_deleted_fails_and_says_why() {
    let task = Arc::new(task(fixture(), EmbeddingProcessor::new_mock()));
    let (control, run, reports) = paused(&task).await;
    let before = left(&task.db).len();
    let script = "?[id, at] := *function { id, at } :rm function { id, at }";
    let deleted = task.db.raw_query_mut(script);
    deleted.expect("the functions are deleted");
    let deleted = before - left(&task.db).len();
    assert!(deleted > 0);
    control
        .send(IndexerCommand::Resume)
        .expect("the run hears it");
    run.await.expect("no panic").expect_err("the run fails");
    let detail = format!("{deleted} items were deleted while indexing ran; run `/index` again");
    assert_eq!(last(reports).await, IndexStatus::Failed(detail));

    // The rest was embedded, so that nothing is missing in the next one.
    let (result, status) = self::run(&task).await;
    result.expect("the next run ends");
    assert_eq!(status, IndexStatus::Completed);
    assert_eq!(left(&task.db), BTreeSet::new());
}

/// Watches a run as the app does. Returns its result and what was reported as its failure.
async fn watched(task: &Arc<IndexerTask>) -> (Result<(), ploke_error::Error>, Vec<String>) {
    let (progress, mut reports) = broadcast::channel(1000);
    let progress_rx = progress.subscribe();
    let (_control, commands) = watch::channel(IndexerCommand::Resume);
    let callbacks = ploke_db::CallbackManager::new_bounded(Arc::clone(&task.db), 1000);
    let (manager, calls, _, shutdown) = callbacks.expect("callbacks");
    let counter = manager.clone_counter();
    let result = IndexerTask::index_workspace(
        Arc::clone(task),
        "a workspace".to_string(),
        Arc::new(progress),
        progress_rx,
        commands,
        std::thread::spawn(move || manager.run()),
        calls,
        counter,
        shutdown,
        Arc::clone(&task.turn).lock_owned().await,
    );
    let result = result.await;
    let mut failures = Vec::new();
    while let Ok(report) = reports.try_recv() {
        if let IndexStatus::Failed(detail) = report.status {
            failures.push(detail);
        }
    }
    (result, failures)
}

#[tokio::test]
async fn a_panic_in_a_run_is_reported_and_the_next_run_goes_on() {
    let mut task = Arc::new(task(fixture(), EmbeddingProcessor::new_mock()));
    let is_alone = "nobody else has the indexer";
    Arc::get_mut(&mut task).expect(is_alone).batch_size_override = Some(usize::MAX);
    let (result, failures) = watched(&task).await;
    result.expect_err("the run fails");
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(failures[0].contains("planted: in a run"), "{failures:?}");

    Arc::get_mut(&mut task).expect(is_alone).batch_size_override = Some(SIZE);
    let (result, failures) = watched(&task).await;
    result.expect("the run ends");
    assert_eq!(failures, Vec::<String>::new());
    assert_eq!(left(&task.db), BTreeSet::new());
}

/// It was only logged, and the user waited for a run that had ended.
#[tokio::test]
async fn an_error_before_the_first_batch_is_reported() {
    let task = Arc::new(task(fixture(), EmbeddingProcessor::new_mock()));
    let removed = task.db.raw_query_mut("::remove function");
    removed.expect("a table is removed");
    let (result, failures) = watched(&task).await;
    result.expect_err("the run fails");
    assert_eq!(failures.len(), 1, "{failures:?}");
}
