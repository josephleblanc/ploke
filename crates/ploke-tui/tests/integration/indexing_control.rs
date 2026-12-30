//! Runs of the indexer that are cancelled, paused, follow one another or fail, and what can be searched after them.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use ploke_core::RetrievalScope;
use ploke_db::multi_embedding::db_ext::EmbeddingExt;
use ploke_embed::config::CozoConfig;
use ploke_embed::indexer::{CozoBackend, EmbeddingProcessor, EmbeddingSource, IndexStatus};
use ploke_tui::app_state::IndexTargetDir;
use ploke_tui::app_state::handlers::indexing::{cancel, index_workspace, pause, resume};
use ploke_tui::{AppEvent, EventPriority};
use tokio::task::JoinHandle;

use crate::search_after_indexing::Indexed;

const EVERYWHERE: RetrievalScope = RetrievalScope::LoadedWorkspace;

/// Starts to index the package, and returns when that waits for its turn.
async fn start(indexed: &Indexed) -> JoinHandle<()> {
    let (state, event_bus) = (Arc::clone(&indexed.state), Arc::clone(&indexed.event_bus));
    let target = Some(IndexTargetDir::new(indexed.root()));
    let run = tokio::spawn(async move {
        index_workspace(&state, &event_bus, target, true).await;
    });
    for _ in 0..1000 {
        if said(indexed, "Indexing...").await > 0 {
            return run;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("nothing is indexed after 10 s");
}

async fn said(indexed: &Indexed, text: &str) -> usize {
    let chat = indexed.state.chat.0.read().await;
    let messages = chat.messages.values();
    messages.filter(|message| message.content == text).count()
}

fn left(indexed: &Indexed) -> usize {
    let left = indexed.state.db.count_unembedded_nonfiles();
    left.expect("counted")
}

#[tokio::test]
async fn a_cancelled_run_stops_and_the_next_goes_on() {
    let indexed = Indexed::new().await.with_new_state();
    let mut reports = indexed.event_bus.index_subscriber();
    let task = Arc::clone(indexed.state.indexer_task.as_ref().expect("an indexer"));
    let turn = task.turn.lock().await;
    let run = start(&indexed).await;
    cancel(&indexed.state, &indexed.event_bus).await;
    // Too late: it is cancelled
    resume(&indexed.state, &indexed.event_bus).await;
    drop(turn);
    run.await.expect("no panic");

    let mut last = None;
    while let Ok(report) = reports.try_recv() {
        last = Some(report.status);
    }
    assert_eq!(last, Some(IndexStatus::Cancelled));
    assert!(left(&indexed) > 0);
    assert_eq!(
        indexed.keyword_hits("zanzibar", EVERYWHERE).await,
        ["plain"]
    );

    indexed.index(true).await;
    assert_eq!(left(&indexed), 0);
}

#[tokio::test]
async fn a_paused_run_waits_until_it_is_resumed() {
    let indexed = Indexed::new().await.with_new_state();
    let mut reports = indexed.event_bus.index_subscriber();
    let task = Arc::clone(indexed.state.indexer_task.as_ref().expect("an indexer"));
    let turn = task.turn.lock().await;
    let run = start(&indexed).await;
    pause(&indexed.state, &indexed.event_bus).await;
    drop(turn);
    while reports.recv().await.expect("a report").status != IndexStatus::Paused {}
    let all = left(&indexed);
    assert!(all > 0);

    resume(&indexed.state, &indexed.event_bus).await;
    run.await.expect("no panic");
    assert_eq!(left(&indexed), 0);
}

fn told(events: &mut tokio::sync::broadcast::Receiver<AppEvent>) -> Vec<String> {
    let mut told = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let AppEvent::Error(error) = event {
            told.push(error.message);
        }
    }
    told
}

/// Not indexed yet, with a limit of 200 ms.
async fn watched() -> Indexed {
    let mut indexed = Indexed::new().await.with_new_state();
    let state = Arc::get_mut(&mut indexed.state).expect("nobody else has the state");
    let task = state.indexer_task.as_mut().expect("an indexer");
    let task = Arc::get_mut(task).expect("nobody else has the indexer");
    task.watch_limit = Duration::from_millis(200);
    indexed
}

/// The run keeps its turn, so that the next one does not embed the same items beside it.
#[tokio::test]
async fn a_run_that_hangs_is_told_and_keeps_its_turn() {
    let mut indexed = watched().await;
    let state = Arc::get_mut(&mut indexed.state).expect("nobody else has the state");
    let task = state.indexer_task.as_mut().expect("an indexer");
    // A keyword service that never answers
    let (keywords, unread) = tokio::sync::mpsc::channel(8);
    Arc::get_mut(task).expect("nobody else").bm25_tx = Some(keywords);
    let task = Arc::clone(task);
    // As the app does: a run that nobody listens to ends with an error.
    let _reports = indexed.event_bus.index_subscriber();
    let mut events = indexed.event_bus.subscribe(EventPriority::Background);
    let run = start(&indexed).await;
    let ended = tokio::time::timeout(Duration::from_secs(20), run).await;
    ended.expect("it is watched no longer").expect("no panic");
    let told = told(&mut events);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("The run itself goes on"), "{told:?}");
    assert!(task.turn.try_lock().is_err());

    drop(unread);
    let next = tokio::time::timeout(Duration::from_secs(20), task.turn.lock()).await;
    next.expect("the run ends");
}

#[tokio::test]
async fn a_paused_run_may_wait_longer_than_the_limit() {
    let indexed = watched().await;
    let mut reports = indexed.event_bus.index_subscriber();
    let mut events = indexed.event_bus.subscribe(EventPriority::Background);
    let task = Arc::clone(indexed.state.indexer_task.as_ref().expect("an indexer"));
    let turn = task.turn.lock().await;
    let run = start(&indexed).await;
    pause(&indexed.state, &indexed.event_bus).await;
    drop(turn);
    while reports.recv().await.expect("a report").status != IndexStatus::Paused {}
    tokio::time::sleep(Duration::from_millis(600)).await;
    resume(&indexed.state, &indexed.event_bus).await;
    run.await.expect("no panic");
    assert_eq!(told(&mut events), Vec::<String>::new());
    assert_eq!(left(&indexed), 0);
}

#[tokio::test]
async fn two_runs_at_once_embed_each_item_once() {
    let indexed = Indexed::new().await.with_new_state();
    let task = Arc::clone(indexed.state.indexer_task.as_ref().expect("an indexer"));
    let turn = task.turn.lock().await;
    let (first, second) = (start(&indexed).await, start(&indexed).await);
    while said(&indexed, "Indexing...").await < 2 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    drop(turn);
    first.await.expect("no panic");
    second.await.expect("no panic");
    assert_eq!(left(&indexed), 0);
    let set = indexed.state.db.with_active_set(|set| set.clone());
    let all = indexed
        .state
        .db
        .count_embeddings_for_set(&set.expect("a set"));
    let all = all.expect("counted");
    assert!(all > 0);
    assert_eq!(task.total_processed.load(Ordering::SeqCst), all);
}

#[tokio::test]
async fn words_are_found_though_the_embedder_fails() {
    let indexed = Indexed::new().await.with_new_state();
    let set = indexed.state.db.with_active_set(|set| set.clone());
    let failing = EmbeddingSource::Cozo(CozoBackend::new(&CozoConfig { api_key: None }));
    let failing = Arc::new(EmbeddingProcessor::new(failing));
    let embedder = &indexed.state.embedder;
    let changed = embedder.activate(&indexed.state.db, set.expect("a set"), failing);
    changed.expect("the embedder is replaced");
    indexed.index(true).await;
    assert!(left(&indexed) > 0);
    assert_eq!(
        indexed.keyword_hits("zanzibar", EVERYWHERE).await,
        ["plain"]
    );
}

#[tokio::test]
async fn to_cancel_nothing_is_answered() {
    let indexed = Indexed::new().await;
    cancel(&indexed.state, &indexed.event_bus).await;
    assert_eq!(said(&indexed, "Nothing is being indexed.").await, 1);
}
