#![cfg(test)]

use std::{
    collections::BTreeMap,
    ops::Deref,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize},
    },
    time::Duration,
};

use cozo::{CallbackOp, DataValue, MemStorage, NamedRows, UuidWrapper};
use itertools::Itertools;
use ploke_core::RetrievalScope;
use ploke_db::{
    CallbackManager, Database, DbError, NodeType, TypedEmbedData,
    bm25_index::{self, Bm25Indexer, bm25_service::Bm25Cmd},
    hnsw_all_types,
};
use ploke_error::Error;
use ploke_io::IoManagerHandle;
use ploke_test_utils::init_test_tracing_with_target;
use ploke_test_utils::{setup_db_full, setup_db_full_crate, setup_db_full_multi_embedding};
use tokio::{
    sync::{
        Mutex,
        broadcast::{self, error::TryRecvError},
        mpsc,
    },
    time::{self, Instant},
};
use tracing::{Level, level_filters::LevelFilter};
use tracing_subscriber::{EnvFilter, filter, fmt, prelude::*};

use ploke_core::{ContentKey, EmbeddingData, TrackingHash};
use uuid::Uuid;

use crate::{
    cancel_token::CancellationToken,
    error::EmbedError,
    indexer::{
        EmbeddingProcessor, EmbeddingSource, IndexStatus, IndexerTask, IndexingStatus,
        split_batch_by_content_cache,
    },
    local::{EmbeddingConfig, EmbeddingError, LocalEmbedder},
    runtime::EmbeddingRuntime,
};

fn sample_embedding_data(id: Uuid, content_key: Option<ContentKey>) -> EmbeddingData {
    EmbeddingData::builder()
        .id(id)
        .name("test_fn")
        .file_path("src/lib.rs")
        .file_tracking_hash(TrackingHash(Uuid::new_v4()))
        .start_byte(0)
        .end_byte(1)
        .node_tracking_hash(TrackingHash(Uuid::new_v4()))
        .namespace(Uuid::new_v4())
        .content_key(content_key)
        .build()
        .expect("valid test embedding data")
}

#[test]
fn split_batch_treats_missing_content_key_as_cache_miss() -> Result<(), EmbedError> {
    let id = Uuid::new_v4();
    let types = vec![NodeType::Function];
    let data = vec![sample_embedding_data(id, None)];
    let hits = std::collections::HashMap::new();

    let split = split_batch_by_content_cache(types, data, &hits, 4)?;

    assert!(split.cache_hit_updates.is_empty());
    assert_eq!(split.miss_types.len(), 1);
    assert_eq!(split.miss_data.len(), 1);
    assert_eq!(split.miss_data[0].id, id);
    assert!(split.miss_data[0].content_key.is_none());
    Ok(())
}

#[test]
fn split_batch_reuses_cached_vector_on_content_key_hit() -> Result<(), EmbedError> {
    let hit_id = Uuid::new_v4();
    let miss_id = Uuid::new_v4();
    let hit_key = ContentKey(Uuid::new_v4());
    let miss_key = ContentKey(Uuid::new_v4());
    let cached_vector = vec![1.0, 2.0, 3.0, 4.0];

    let types = vec![NodeType::Function, NodeType::Struct];
    let data = vec![
        sample_embedding_data(hit_id, Some(hit_key)),
        sample_embedding_data(miss_id, Some(miss_key)),
    ];
    let hits = std::collections::HashMap::from([(hit_key, cached_vector.clone())]);

    let split = split_batch_by_content_cache(types, data, &hits, 4)?;

    assert_eq!(split.cache_hit_updates.len(), 1);
    assert_eq!(split.cache_hit_updates[0].0, hit_id);
    assert_eq!(split.cache_hit_updates[0].1, vec![1.0_f32, 2.0, 3.0, 4.0]);
    assert_eq!(split.miss_data.len(), 1);
    assert_eq!(split.miss_data[0].id, miss_id);
    Ok(())
}

#[test]
fn split_batch_rejects_cached_vector_with_wrong_dims() {
    let id = Uuid::new_v4();
    let key = ContentKey(Uuid::new_v4());
    let types = vec![NodeType::Function];
    let data = vec![sample_embedding_data(id, Some(key))];
    let hits = std::collections::HashMap::from([(key, vec![1.0, 2.0])]);

    match split_batch_by_content_cache(types, data, &hits, 4) {
        Err(EmbedError::DimensionMismatch {
            expected: 4,
            actual: 2,
        }) => {}
        other => panic!("expected dimension mismatch, got {other:?}"),
    }
}

#[test]
fn shutdown_callback_manager_ignores_dropped_receiver() {
    let (shutdown, receiver) = crossbeam_channel::bounded(1);
    drop(receiver);

    super::shutdown_callback_manager(&shutdown);
}

/// Gate long-running tests behind per-test env flags.
/// Set `PLOKE_EMBED_RUN_<TEST_NAME>=1` to enable a specific test.
fn should_run(test_name: &str) -> bool {
    let var = format!("PLOKE_EMBED_RUN_{}", test_name.to_ascii_uppercase());
    match std::env::var(var) {
        Ok(v) => matches!(v.as_str(), "1" | "true" | "TRUE"),
        Err(_) => false,
    }
}

#[tokio::test]
async fn mock_embedder_returns_vectors_without_provider() -> Result<(), EmbedError> {
    let processor = EmbeddingProcessor::new_mock();

    let embeddings = processor
        .generate_embeddings(vec!["alpha".to_string(), "beta".to_string()])
        .await?;

    assert_eq!(embeddings.len(), 2);
    assert_eq!(embeddings[0].len(), processor.dimensions());
    assert_eq!(embeddings[1].len(), processor.dimensions());
    assert_ne!(embeddings[0], embeddings[1]);
    Ok(())
}

pub fn init_test_tracing(
    level: impl Into<LevelFilter> + Into<Level> + Copy,
) -> tracing::subscriber::DefaultGuard {
    use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

    let filter = tracing_subscriber::filter::Targets::new()
        .with_target("ploke", level)
        .with_target("ploke-db", level)
        .with_target("ploke-embed", level)
        .with_target("ploke-io", level)
        .with_target("ploke-transform", level)
        .with_target("transform_functions", level)
        .with_target("cozo", tracing::Level::ERROR);

    let fmt = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_file(true)
        .with_line_number(true)
        .with_target(false)
        .with_level(true)
        .without_time()
        .pretty();

    // Build a subscriber and set it as the *default for the current scope only*
    tracing_subscriber::registry()
        .with(filter)
        .with(fmt)
        .set_default()
}

#[tokio::test]
// NOTE: passing
async fn test_next_batch_only() -> Result<(), Error> {
    if !should_run("test_next_batch_only") {
        eprintln!("skipping test_next_batch_only (set PLOKE_EMBED_RUN_TEST_NEXT_BATCH_ONLY=1)");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch("fixture_nodes").await
}
#[tokio::test]
#[ignore = "requires further improvement of syn_parser"]
// FIX: failing on step:
// INFO  Parse: build module tree
//    at crates/test-utils/src/lib.rs:65
async fn test_batch_file_dir_detection() -> Result<(), Error> {
    let _guard = init_test_tracing(Level::TRACE);
    test_next_batch("file_dir_detection").await
}
#[tokio::test]
// NOTE: passing
async fn test_batch_attributes() -> Result<(), Error> {
    if !should_run("test_batch_attributes") {
        eprintln!("skipping test_batch_attributes (set PLOKE_EMBED_RUN_TEST_BATCH_ATTRIBUTES=1)");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch("fixture_attributes").await
}
#[tokio::test]
// NOTE: passing
async fn test_batch_cyclic_types() -> Result<(), Error> {
    if !should_run("test_batch_cyclic_types") {
        eprintln!(
            "skipping test_batch_cyclic_types (set PLOKE_EMBED_RUN_TEST_BATCH_CYCLIC_TYPES=1)"
        );
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch("fixture_cyclic_types").await
}
#[tokio::test]
// NOTE: passing
async fn test_batch_edge_cases() -> Result<(), Error> {
    if !should_run("test_batch_edge_cases") {
        eprintln!("skipping test_batch_edge_cases (set PLOKE_EMBED_RUN_TEST_BATCH_EDGE_CASES=1)");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch("fixture_edge_cases").await
}
#[tokio::test]
// INFO: passing
async fn test_batch_generics() -> Result<(), Error> {
    if !should_run("test_batch_generics") {
        eprintln!("skipping test_batch_generics (set PLOKE_EMBED_RUN_TEST_BATCH_GENERICS=1)");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch("fixture_generics").await
}
#[tokio::test]
// INFO: passing
async fn test_batch_macros() -> Result<(), Error> {
    if !should_run("test_batch_macros") {
        eprintln!("skipping test_batch_macros (set PLOKE_EMBED_RUN_TEST_BATCH_MACROS=1)");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch("fixture_macros").await
}
#[tokio::test]
// NOTE: passing
async fn test_batch_path_resolution() -> Result<(), Error> {
    if !should_run("test_batch_path_resolution") {
        eprintln!(
            "skipping test_batch_path_resolution (set PLOKE_EMBED_RUN_TEST_BATCH_PATH_RESOLUTION=1)"
        );
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch("fixture_path_resolution").await
}
#[tokio::test]
#[ignore = "requires further improvement of syn_parser"]
// WARN: failing (dependent upon other improvements in cfg?)
async fn test_batch_spp_edge_cases_cfg() -> Result<(), Error> {
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch("fixture_spp_edge_cases").await
}
#[tokio::test]
#[ignore = "requires further improvement of syn_parser"]
// WARN: failing (dependent upon other improvements)
async fn test_batch_spp_edge_cases_no_cfg() -> Result<(), Error> {
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch("fixture_spp_edge_cases_no_cfg").await
}
#[tokio::test]
// NOTE: passing
async fn test_batch_tracking_hash() -> Result<(), Error> {
    if !should_run("test_batch_tracking_hash") {
        eprintln!(
            "skipping test_batch_tracking_hash (set PLOKE_EMBED_RUN_TEST_BATCH_TRACKING_HASH=1)"
        );
        return Ok(());
    }
    let _guard = init_test_tracing(Level::DEBUG);
    test_next_batch("fixture_tracking_hash").await
}
#[tokio::test]
// NOTE: passing
async fn test_batch_types() -> Result<(), Error> {
    if !should_run("test_batch_types") {
        eprintln!("skipping test_batch_types (set PLOKE_EMBED_RUN_TEST_BATCH_TYPES=1)");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch("fixture_types").await
}
async fn test_full() -> Result<(), Error> {
    let _guard = init_test_tracing(Level::ERROR);
    let start = Instant::now();
    let mut results = Vec::new();
    results.push(test_next_batch("fixture_nodes").await);
    results.push(test_next_batch("duplicate_name_fixture_1").await);
    results.push(test_next_batch("duplicate_name_fixture_2").await);
    results.push(test_next_batch("example_crate").await);
    // results.push(test_next_batch("file_dir_detection").await);
    results.push(test_next_batch("fixture_attributes").await);
    results.push(test_next_batch("fixture_conflation").await);
    results.push(test_next_batch("fixture_cyclic_types").await);
    results.push(test_next_batch("fixture_edge_cases").await);
    results.push(test_next_batch("fixture_generics").await);
    results.push(test_next_batch("fixture_macros").await);
    results.push(test_next_batch("fixture_path_resolution").await);
    // results.push(test_next_batch("fixture_spp_edge_cases").await);
    // results.push(test_next_batch("fixture_spp_edge_cases_no_cfg").await);
    results.push(test_next_batch("fixture_tracking_hash").await);
    results.push(test_next_batch("fixture_types").await);

    let time_taken = Instant::now().duration_since(start);
    for (i, res) in results.clone().into_iter().enumerate() {
        match res {
            Ok(_) => eprintln!("{: ^2} + Succeed!", i),
            Err(e) => {
                eprintln!("{: <2} - Error!\n{}", i, e);
            }
        }
    }
    eprintln!("Total Time Taken: {}", time_taken.as_secs());
    for res in results {
        res?;
    }
    Ok(())
}

async fn setup_local_model_config(
    fixture: &'static str,
) -> Result<LocalEmbedder, ploke_error::Error> {
    let cozo_db = setup_db_full(fixture)?;
    let db = Arc::new(Database::new(cozo_db));
    let io = IoManagerHandle::new();

    let model = LocalEmbedder::new(EmbeddingConfig::default())?;
    Ok(model)
}

async fn setup_local_model_embedding_processor() -> Result<EmbeddingProcessor, ploke_error::Error> {
    let model = setup_local_model_config("fixture_nodes").await?;
    let source = EmbeddingSource::Local(model);
    Ok(EmbeddingProcessor { source })
}

#[tokio::test]
async fn test_local_model_config() -> Result<(), ploke_error::Error> {
    setup_local_model_config("fixture_nodes").await?;
    Ok(())
}

#[tokio::test]
async fn test_local_model_embedding_processor() -> Result<(), ploke_error::Error> {
    setup_local_model_embedding_processor().await?;
    Ok(())
}

// The test does the following:
//  1. Initializes tracing for the test.
//  2. Sets up a test database using `setup_db_full("fixture_nodes")`.
//  3. Creates an `IoManagerHandle`.
//  4. Creates a `LocalEmbedder` for embeddings.
//  5. Creates an `EmbeddingProcessor` with the `LocalEmbedder`.
//  6. Creates a `CancellationToken` and its handle.
//  7. Creates an `IndexerTask` with the database, I/O handle, embedding processor, cancellation token, and a batch size of 100.
//  8. Creates a broadcast channel for progress and an mpsc channel for control commands.
//  9. Spawns the `IndexerTask::run` in a separate tokio task.
//  10. Then it waits for the indexing to complete by listening to progress updates and the task handle.
// async fn test_next_batch(fixture: &'static str) -> Result<(), ploke_error::Error> {
// let _guard = init_test_tracing(Level::ERROR);
async fn test_next_batch(fixture: &'static str) -> Result<(), ploke_error::Error> {
    tracing::info!("Starting test_next_batch: {fixture}");

    let cozo_db = setup_db_full(fixture)?;
    let db = Arc::new(Database::new(cozo_db));
    let total_count = db.count_unembedded_nonfiles()?;
    let io = IoManagerHandle::new();

    let model = LocalEmbedder::new(EmbeddingConfig::default())?;
    let source = EmbeddingSource::Local(model);
    let embedding_runtime = Arc::new(EmbeddingRuntime::from_shared_set(
        Arc::clone(&db.active_embedding_set),
        EmbeddingProcessor { source },
    ));

    let (cancellation_token, cancel_handle) = CancellationToken::new();
    let batch_size = 8;

    let (callback_manager, db_callbacks, unreg_codes_arc, shutdown) =
        CallbackManager::new_bounded(Arc::clone(&db), 1000)?;
    let counter = callback_manager.clone_counter();

    let bm25_cmd = bm25_index::bm25_service::start(Arc::clone(&db), 0.0)?;

    let idx_tag = IndexerTask::new(
        Arc::clone(&db),
        io,
        Arc::clone(&embedding_runtime),
        cancellation_token,
        cancel_handle,
        Some(batch_size),
    )
    .with_bm25_tx(bm25_cmd.clone());
    let (progress_tx_nonarc, mut progress_rx) = broadcast::channel(1000);
    let progress_tx_arc = Arc::new(progress_tx_nonarc);
    let (control_tx, control_rx) = mpsc::channel(4);

    let callback_handler = std::thread::spawn(move || callback_manager.run());
    let mut idx_handle =
        tokio::spawn(async move { idx_tag.run(progress_tx_arc, control_rx).await });

    let received_completed = AtomicBool::new(false);
    let callback_closed = AtomicBool::new(false);
    let start = Instant::now();
    let timeout = Duration::from_secs(1200); // Increased timeout

    let all_results = Arc::new(Mutex::new(Vec::new()));

    loop {
        match db_callbacks.try_recv() {
            Ok(c) => match c {
                Ok((call, new, old)) => {
                    log_stuff(call, new.clone(), old, Arc::clone(&counter));
                    all_results.lock().await.push(new.to_owned());
                }
                Err(e) => {
                    tracing::debug!("[in IndexerTask.run db_callback | {e}")
                }
            },
            Err(e) => {
                if e.is_disconnected() {
                    tracing::debug!("[in IndexerTask.run db_callback | {e}");
                    break;
                }
            }
        };
        tokio::select! {
            biased;

            status = progress_rx.recv() => {
                match status {
                    Ok(status) => {
                        match status.status {
                            IndexStatus::Failed(s)=>{
                                tracing::debug!("Indexing failed with message: {}\nErrors: {:?}",
                                    s,status.errors);
                                panic!("Indexing failed with message: {}\nErrors: {:?}",s,status.errors);
                            }
                            IndexStatus::Idle => {todo!()},
                            IndexStatus::Running => {},
                            IndexStatus::Paused => {todo!()},
                            IndexStatus::Completed => {
                                tracing::debug!("Progress: {:?}", status);
                                received_completed.store(true, std::sync::atomic::Ordering::SeqCst);
                                if callback_handler.is_finished() {
                                    callback_closed.store(true, std::sync::atomic::Ordering::Relaxed);
                                    tracing::info!("Callback Handler is Finished: {:?}", callback_handler);
                                    callback_handler.join().expect("Callback errror - not finished")?;
                                    break;
                                } else {
                                    tracing::warn!("Sending shutdown signal to CallbackManager.");
                                    super::shutdown_callback_manager(&shutdown);
                                    // break;
                                }
                            },
                            IndexStatus::Cancelled => {
                                tracing::debug!("Cancelled Task | Progress: {:?}", status);
                                break;
                            },
                        }
                    }
                    Err(e) => {
                        tracing::debug!("Received Error: {:?}", e);
                    }, // Channel closed
                }
            }

            res = &mut idx_handle => {
                if callback_handler.is_finished() {
                    callback_closed.store(true, std::sync::atomic::Ordering::Relaxed);
                    tracing::info!("Callback Handler is Finished: {:?}", callback_handler);
                    callback_handler.join().expect("Callback errror - not finished")?;
                    break;
                } else {
                    tracing::warn!("Sending shutdown signal to CallbackManager.");
                    super::shutdown_callback_manager(&shutdown);
                    // break;
                }
                let task_result = res.expect("Task panicked");
                task_result?; // Propagate any errors
                break;
            }


            _ = tokio::time::sleep(Duration::from_millis(100)) => {
                if start.elapsed() > timeout {
                    panic!("Test timed out without completion signal");
                }
            }
        }
    }
    if idx_handle.is_finished() {
        tracing::info!("Indexer Handle is Finished: {:?}", idx_handle);
        // inner result
    } else {
        tracing::error!("Indexer Handle did not finish.")
    }
    let all_pending_rows = db.get_pending_test()?;
    let total_rows = all_results.lock_owned().await;
    let mut not_found = Vec::new();
    let mut found = Vec::new();
    total_rows
        .clone()
        .into_iter()
        .flat_map(|nr| nr.rows)
        .enumerate()
        .map(|(i, r)| (i, r[0].clone(), r[2].clone()))
        .for_each(|(i, idx, name)| {
            let is_found = all_pending_rows.rows.iter().any(|r| r[0] == idx);
            tracing::trace!("row {: <2}: {} | {:?} {:?}", i, is_found, idx, name);
            let node_data = (i, idx, name);
            if is_found {
                found.push(node_data);
            } else {
                not_found.push(node_data);
            }
        });
    for (i, name, idx) in not_found.iter() {
        tracing::trace!(target: "dbg_rows", "row not found {: <2} | {:?} {: >30}", i, name, idx);
    }
    for (i, name, idx) in all_pending_rows
        .rows
        .iter()
        .enumerate()
        .map(|(i, r)| (i, r[0].clone(), r[2].clone()))
    {
        tracing::trace!(target: "dbg_rows","row found {: <2} | {:?} {: >30}", i, name, idx);
    }
    if !callback_closed.load(std::sync::atomic::Ordering::Relaxed) {
        tracing::warn!("CallbackManager not closed?");
    }
    let inner = counter.load(std::sync::atomic::Ordering::SeqCst);
    for (i, idx, name) in not_found.iter() {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let name_str = name.get_str().expect("name must be a string");
        tracing::info!("using bm25 to find name: {name_str}");
        bm25_cmd
            .send(Bm25Cmd::Search {
                query: name_str.to_string(),
                top_k: 2,
                scope: RetrievalScope::LoadedWorkspace,
                resp: tx,
            })
            .await
            .expect("Channel should be open");
        let ret = rx.await.expect("Must return result for correctly indexed item. This should always happen after the dense vector embedding.");
        tracing::debug!("return of bm25 search: {:?}", ret);
        if let DataValue::Uuid(UuidWrapper(uuid_id)) = idx {
            let ret_id = ret.iter().find(|(bm_id, bm_score)| bm_id == uuid_id);
            assert!(ret_id.is_some());
            tracing::debug!("found id: {ret_id:?}");
        } else {
            panic!("The idx must be a uuid")
        }
    }
    tracing::info!(
        "updated rows: {}, pending db callback: {}",
        not_found.len(),
        found.len()
    );
    tracing::info!(
        "Ending test_next_batch: {fixture}: total count {inner}, counter {total_count} | {inner}/{total_count}"
    );
    assert!(
        total_count == counter.load(std::sync::atomic::Ordering::SeqCst),
        // received_completed.load(std::sync::atomic::Ordering::SeqCst),
        "Indexer completed without sending completion status: Miscount: {inner}/{total_count}"
    );
    Ok(())
}
fn log_row(r: Vec<DataValue>) {
    for (i, row) in r.iter().enumerate() {
        tracing::info!("{}: {:?}", i, row);
    }
}
fn log_stuff(call: CallbackOp, new: NamedRows, old: NamedRows, counter: Arc<AtomicUsize>) {
    let new_count = new.rows.len();
    let last_count = counter.fetch_add(new_count, std::sync::atomic::Ordering::Relaxed);
    let header = new.headers.clone();
    let (i, first_row) = new
        .clone()
        .into_iter()
        .enumerate()
        .next()
        .map(|(i, mut r)| {
            r.pop();
            (i, r)
        })
        .unwrap_or_else(|| (0, vec![]));
    let (j, last_row) = new
        .clone()
        .into_iter()
        .enumerate()
        .next_back()
        .map(|(j, mut r)| {
            r.pop();
            (j, r)
        })
        .unwrap_or_else(|| (0, vec![]));
    tracing::trace!(
        "| call_op: {} | new_rows: {}, old_rows: {} | {}{:=^20}\n{:?}\n{:=^20}\n{:=^10}\n{:?}\n{:=^20}\n{:=^10}\n{:?}",
        call,
        new.rows.len(),
        old.rows.len(),
        "",
        "Header",
        header.join("|"),
        "FirstRow",
        i,
        first_row,
        "LastRow number ",
        j,
        last_row,
    );
    tracing::trace!(
        "{:=^80}\n{:=^30}ATOMIC COUNTER: {:?}\n{:=^30}{:=^80}",
        "",
        "",
        counter,
        "",
        ""
    );
}

async fn test_next_batch_ss(target_crate: &'static str) -> Result<(), ploke_error::Error> {
    tracing::info!("Starting test_next_batch: {target_crate}");

    let cozo_db = if target_crate.starts_with("fixture") {
        setup_db_full_multi_embedding(target_crate)
    } else if target_crate.starts_with("crates") {
        let crate_name = target_crate.trim_start_matches("crates/");
        setup_db_full_crate(crate_name)
    } else {
        return Err(ploke_error::Error::Fatal(
            ploke_error::FatalError::SyntaxError(
                "Incorrect usage of test_next_batch_ss test input.".to_string(),
            ),
        ));
    }?;
    let db = Arc::new(Database::new(cozo_db));
    let total_count = db.count_unembedded_nonfiles()?;
    let io = IoManagerHandle::new();

    let model = LocalEmbedder::new(EmbeddingConfig::default())?;
    let source = EmbeddingSource::Local(model);
    let embedding_runtime = Arc::new(EmbeddingRuntime::from_shared_set(
        Arc::clone(&db.active_embedding_set),
        EmbeddingProcessor { source },
    ));

    let (cancellation_token, cancel_handle) = CancellationToken::new();
    let batch_size = 8;

    let (callback_manager, db_callbacks, unreg_codes_arc, shutdown) =
        CallbackManager::new_bounded(Arc::clone(&db), 1000)?;
    let counter = callback_manager.clone_counter();

    let bm25_cmd = bm25_index::bm25_service::start(Arc::clone(&db), 0.0)?;
    let mut idx_tag = IndexerTask::new(
        Arc::clone(&db),
        io,
        Arc::clone(&embedding_runtime),
        cancellation_token,
        cancel_handle,
        Some(batch_size),
    )
    .with_bm25_tx(bm25_cmd.clone());
    let (progress_tx_nonarc, mut progress_rx) = broadcast::channel(1000);
    let progress_tx_arc = Arc::new(progress_tx_nonarc);
    let (control_tx, control_rx) = mpsc::channel(4);

    let callback_handler = std::thread::spawn(move || callback_manager.run());
    let mut idx_handle =
        tokio::spawn(async move { idx_tag.run(progress_tx_arc, control_rx).await });

    let received_completed = AtomicBool::new(false);
    let callback_closed = AtomicBool::new(false);
    let start = Instant::now();
    let timeout = Duration::from_secs(1200); // Increased timeout

    let all_results = Arc::new(Mutex::new(Vec::new()));

    loop {
        match db_callbacks.try_recv() {
            Ok(c) => match c {
                Ok((call, new, old)) => {
                    log_stuff(call, new.clone(), old, Arc::clone(&counter));
                    all_results.lock().await.push(new.to_owned());
                }
                Err(e) => {
                    tracing::debug!("[in IndexerTask.run db_callback | {e}")
                }
            },
            Err(e) => {
                if e.is_disconnected() {
                    tracing::debug!("[in IndexerTask.run db_callback | {e}");
                    break;
                }
            }
        };
        tokio::select! {
            biased;

            status = progress_rx.recv() => {
                match status {
                    Ok(status) => {
                        match status.status {
                            IndexStatus::Failed(s)=>{
                                tracing::debug!("Indexing failed with message: {}\nErrors: {:?}",
                                    s,status.errors);
                                panic!("Indexing failed with message: {}\nErrors: {:?}",s,status.errors);
                            }
                            IndexStatus::Idle => {todo!()},
                            IndexStatus::Running => {},
                            IndexStatus::Paused => {todo!()},
                            IndexStatus::Completed => {
                                tracing::debug!("Progress: {:?}", status);
                                received_completed.store(true, std::sync::atomic::Ordering::SeqCst);
                                if callback_handler.is_finished() {
                                    callback_closed.store(true, std::sync::atomic::Ordering::Relaxed);
                                    tracing::info!("Callback Handler is Finished: {:?}", callback_handler);
                                    callback_handler.join().expect("Callback errror - not finished")?;
                                    break;
                                } else {
                                    tracing::warn!("Sending shutdown signal to CallbackManager.");
                                    super::shutdown_callback_manager(&shutdown);
                                    // break;
                                }
                            },
                            IndexStatus::Cancelled => {
                                tracing::debug!("Cancelled Task | Progress: {:?}", status);
                                break;
                            },
                        }
                    }
                    Err(e) => {
                        tracing::debug!("Received Error: {:?}", e);
                    }, // Channel closed
                }
            }

            res = &mut idx_handle => {
                if callback_handler.is_finished() {
                    callback_closed.store(true, std::sync::atomic::Ordering::Relaxed);
                    tracing::info!("Callback Handler is Finished: {:?}", callback_handler);
                    callback_handler.join().expect("Callback errror - not finished")?;
                    break;
                } else {
                    tracing::warn!("Sending shutdown signal to CallbackManager.");
                    super::shutdown_callback_manager(&shutdown);
                    // break;
                }
                let task_result = res.expect("Task panicked");
                task_result?; // Propagate any errors
                break;
            }


            _ = tokio::time::sleep(Duration::from_millis(100)) => {
                if start.elapsed() > timeout {
                    panic!("Test timed out without completion signal");
                }
            }
        }
    }
    if idx_handle.is_finished() {
        tracing::info!("Indexer Handle is Finished: {:?}", idx_handle);
        // inner result
    } else {
        tracing::error!("Indexer Handle did not finish.")
    }
    let all_pending_rows = db.get_pending_test()?;
    let total_rows = all_results.lock_owned().await;
    let mut not_found = Vec::new();
    let mut found = Vec::new();
    total_rows
        .clone()
        .into_iter()
        .flat_map(|nr| nr.rows)
        .enumerate()
        .map(|(i, r)| (i, r[0].clone(), r[1].clone()))
        .for_each(|(i, idx, name)| {
            let is_found = all_pending_rows.rows.iter().any(|r| r[0] == idx);
            tracing::trace!("row {: <2}: {} | {:?} {: >30}", i, is_found, name, idx);
            let node_data = (i, name, idx);
            if is_found {
                found.push(node_data);
            } else {
                not_found.push(node_data);
            }
        });
    let k = 2;
    let ef = 2;
    // tracing::info!("{:?}", query_embedding);
    for (i, name, idx) in not_found.iter() {
        tracing::trace!(target: "dbg_rows", "row not found {: <2} | {:?} {: >30}", i, name, idx);
    }
    let mut test_vec: Vec<Vec<f32>> = Vec::new();
    for (i, name, idx) in all_pending_rows
        .rows
        .iter()
        .enumerate()
        .map(|(i, r)| (i, r[0].clone(), r[1].clone()))
    {
        tracing::trace!(target: "dbg_rows","row found {: <2} | {:?} {: >30}", i, name, idx);
    }
    use ploke_db::multi_embedding::{hnsw_ext::HnswExt, schema::EmbeddingSetExt};

    let db_ret = ploke_db::create_index_warn(&db);
    // TODO:active-embedding-set 2025-12-15
    // update the active embedding set functions to correctly use Arc<RwLock<>> within these
    // functions.
    let active_embedding_set = db.with_active_set(|set| set.clone())?;
    let is_hnsw_registered = db.is_hnsw_index_registered(&active_embedding_set)?;
    tracing::info!(?is_hnsw_registered);
    assert!(
        is_hnsw_registered,
        "expect hnsw registered after embedding process finished"
    );

    if !callback_closed.load(std::sync::atomic::Ordering::Relaxed) {
        tracing::warn!("CallbackManager not closed?");
    }
    match hnsw_all_types(&db, k, ef) {
        Ok(indexed_count) => {
            tracing::info!("db_ret = {:?}", indexed_count);
        }
        Err(w) if w.is_warning() => {
            tracing::warn!("No index found for unknown rel");
        }
        Err(e) => {
            tracing::error!("{}", e.to_string());
        }
    };
    let inner = counter.load(std::sync::atomic::Ordering::SeqCst);
    tracing::info!(
        "updated rows: {}, pending db callback: {}",
        not_found.len(),
        found.len()
    );
    tracing::info!(
        "Ending test_next_batch: {target_crate}: total count {inner}, counter {total_count} | {inner}/{total_count}"
    );
    assert!(
        total_count == counter.load(std::sync::atomic::Ordering::SeqCst),
        // received_completed.load(std::sync::atomic::Ordering::SeqCst),
        "Indexer completed without sending completion status: Miscount: {inner}/{total_count}"
    );
    // .filter_map(|r| r.last().map(|c| c.get_slice().unwrap()))
    // .collect::<Vec<f32>>();
    // ploke_db::(&db, &query_embedding, k, ef);
    Ok(())
}

#[tokio::test]
#[ignore = "long-running; run periodically to validate BM25 index path"]
async fn test_index_bm25() -> Result<(), Error> {
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("fixture_nodes").await?;

    Ok(())
}

#[tokio::test]
#[ignore = "long-running; run periodically to cover full crate"]
async fn test_batch_ss_nodes() -> Result<(), Error> {
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("fixture_nodes").await
}

// #[ignore = "requires further improvement of syn_parser"]
// FIX: failing on step:
// INFO  Parse: build module tree
//    at crates/test-utils/src/lib.rs:65
#[tokio::test]
#[ignore = "temporary ignore, need to inverstigate failure further"]
async fn test_batch_ss_file_dir_detection() -> Result<(), Error> {
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("file_dir_detection").await
}
#[tokio::test]
// NOTE: passing
async fn test_batch_ss_attributes() -> Result<(), Error> {
    if std::env::var("RUN_LONG_TESTS").is_err() {
        eprintln!("Skipping long-running test. Set RUN_LONG_TESTS=1 to run.");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("fixture_attributes").await
}
#[tokio::test]
// NOTE: passing
async fn test_batch_ss_cyclic_types() -> Result<(), Error> {
    if std::env::var("RUN_LONG_TESTS").is_err() {
        eprintln!("Skipping long-running test. Set RUN_LONG_TESTS=1 to run.");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("fixture_cyclic_types").await
}
#[tokio::test]
// NOTE: passing
async fn test_batch_ss_edge_cases() -> Result<(), Error> {
    if std::env::var("RUN_LONG_TESTS").is_err() {
        eprintln!("Skipping long-running test. Set RUN_LONG_TESTS=1 to run.");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("fixture_edge_cases").await
}
#[tokio::test]
// INFO: passing
async fn test_batch_ss_generics() -> Result<(), Error> {
    if std::env::var("RUN_LONG_TESTS").is_err() {
        eprintln!("Skipping long-running test. Set RUN_LONG_TESTS=1 to run.");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("fixture_generics").await
}
#[tokio::test]
// INFO: passing
async fn test_batch_ss_macros() -> Result<(), Error> {
    if std::env::var("RUN_LONG_TESTS").is_err() {
        eprintln!("Skipping long-running test. Set RUN_LONG_TESTS=1 to run.");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("fixture_macros").await
}
#[tokio::test]
// NOTE: passing
async fn test_batch_ss_path_resolution() -> Result<(), Error> {
    if std::env::var("RUN_LONG_TESTS").is_err() {
        eprintln!("Skipping long-running test. Set RUN_LONG_TESTS=1 to run.");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("fixture_path_resolution").await
}
#[tokio::test]
#[ignore = "requires further improvement of syn_parser"]
// WARN: failing (dependent upon other improvements in cfg?)
async fn test_batch_ss_spp_edge_cases_cfg() -> Result<(), Error> {
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("fixture_spp_edge_cases").await
}
#[tokio::test]
#[ignore = "requires further improvement of syn_parser"]
// WARN: failing (dependent upon other improvements)
async fn test_batch_ss_spp_edge_cases_no_cfg() -> Result<(), Error> {
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("fixture_spp_edge_cases_no_cfg").await
}
#[tokio::test]
// NOTE: passing
async fn test_batch_ss_tracking_hash() -> Result<(), Error> {
    if std::env::var("RUN_LONG_TESTS").is_err() {
        eprintln!("Skipping long-running test. Set RUN_LONG_TESTS=1 to run.");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("fixture_tracking_hash").await
}
#[tokio::test]
// NOTE: passing
async fn test_batch_ss_types() -> Result<(), Error> {
    if std::env::var("RUN_LONG_TESTS").is_err() {
        eprintln!("Skipping long-running test. Set RUN_LONG_TESTS=1 to run.");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("fixture_types").await
}
// ------- test on own crates -------
#[tokio::test]
// NOTE: passing - takes about 800 seconds
async fn test_batch_ss_syn() -> Result<(), Error> {
    if std::env::var("RUN_LONG_TESTS").is_err() {
        eprintln!("Skipping long-running test. Set RUN_LONG_TESTS=1 to run.");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("crates/ingest/syn_parser").await
}
#[tokio::test]
// NOTE: passing - takes about 575 seconds
async fn test_batch_ss_transform() -> Result<(), Error> {
    if std::env::var("RUN_LONG_TESTS").is_err() {
        eprintln!("Skipping long-running test. Set RUN_LONG_TESTS=1 to run.");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("crates/ingest/ploke-transform").await
}
#[tokio::test]
// NOTE: passing - takes about 260 seconds
// - embedded 83/83
async fn test_batch_ss_embed() -> Result<(), Error> {
    if std::env::var("RUN_LONG_TESTS").is_err() {
        eprintln!("Skipping long-running test. Set RUN_LONG_TESTS=1 to run.");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("crates/ingest/ploke-embed").await
}
#[tokio::test]
// NOTE: passing - takes about 98 seconds
// - embedded 28/28
async fn test_batch_ss_core() -> Result<(), Error> {
    if std::env::var("RUN_LONG_TESTS").is_err() {
        eprintln!("Skipping long-running test. Set RUN_LONG_TESTS=1 to run.");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("crates/ploke-core").await
}
#[tokio::test]
// NOTE: passing - takes about 258 seconds
// - embedded 74/74
async fn test_batch_ss_db() -> Result<(), Error> {
    if std::env::var("RUN_LONG_TESTS").is_err() {
        eprintln!("Skipping long-running test. Set RUN_LONG_TESTS=1 to run.");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("crates/ploke-db").await
}
#[tokio::test]
// NOTE: passing - takes about 30 seconds
// - embedded 10/10
async fn test_batch_ss_error() -> Result<(), Error> {
    if std::env::var("RUN_LONG_TESTS").is_err() {
        eprintln!("Skipping long-running test. Set RUN_LONG_TESTS=1 to run.");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("crates/ploke-error").await
}
#[tokio::test]
// NOTE: passing - takes about 159 seconds
// - embedded 33/33
async fn test_batch_ss_io() -> Result<(), Error> {
    if std::env::var("RUN_LONG_TESTS").is_err() {
        eprintln!("Skipping long-running test. Set RUN_LONG_TESTS=1 to run.");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("crates/ploke-io").await
}
#[tokio::test]
// NOTE: passing - takes about 1.06 seconds
// - embedded 2/2
async fn test_batch_ss_rag() -> Result<(), Error> {
    if std::env::var("RUN_LONG_TESTS").is_err() {
        eprintln!("Skipping long-running test. Set RUN_LONG_TESTS=1 to run.");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("crates/ploke-rag").await
}
#[tokio::test]
// NOTE: passing - takes about 413.18 seconds
// - embedded 132/132
async fn test_batch_ss_tui() -> Result<(), Error> {
    if std::env::var("RUN_LONG_TESTS").is_err() {
        eprintln!("Skipping long-running test. Set RUN_LONG_TESTS=1 to run.");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("crates/ploke-tui").await
}
#[tokio::test]
// NOTE: passing - takes about 43.71 seconds <-- probably wrong
// - embedded 9/9
async fn test_batch_ss_ty_mcp() -> Result<(), Error> {
    if std::env::var("RUN_LONG_TESTS").is_err() {
        eprintln!("Skipping long-running test. Set RUN_LONG_TESTS=1 to run.");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("crates/ploke-ty-mcp").await
}
#[tokio::test]
// NOTE: passing - takes about 76.80 seconds
// - embedded 17/17
async fn test_batch_ss_test_utils() -> Result<(), Error> {
    if std::env::var("RUN_LONG_TESTS").is_err() {
        eprintln!("Skipping long-running test. Set RUN_LONG_TESTS=1 to run.");
        return Ok(());
    }
    let _guard = init_test_tracing(Level::ERROR);
    test_next_batch_ss("crates/test-utils").await
}

async fn run_cache_aware_indexer(
    db: &Arc<Database>,
    cache: Arc<ploke_db::multi_embedding::ContentEmbeddingCache>,
) -> Result<(), EmbedError> {
    let io = IoManagerHandle::new();
    let embedding_runtime = Arc::new(EmbeddingRuntime::from_shared_set(
        Arc::clone(&db.active_embedding_set),
        EmbeddingProcessor::new_mock(),
    ));
    let (cancellation_token, cancel_handle) = CancellationToken::new();
    let indexer = IndexerTask::new(
        Arc::clone(db),
        io,
        embedding_runtime,
        cancellation_token,
        cancel_handle,
        Some(8),
    )
    .with_content_cache(cache);

    let num_not_proc = db.count_unembedded_nonfiles()?;
    let mut processed = 0usize;
    while let Some(batch) = indexer.next_batch(num_not_proc).await? {
        let node_count = batch.iter().fold(0, |acc, typed| acc + typed.v.len());
        indexer.process_batch(batch, |_, _| {}).await?;
        processed += node_count;
        if processed >= num_not_proc {
            break;
        }
    }
    Ok(())
}

fn first_content_key_row(db: &Database) -> Result<(Uuid, ContentKey), EmbedError> {
    let rows =
        db.raw_query("?[node_id, content_key] := *node_content_key { node_id, content_key }")?;
    let row = rows
        .rows
        .first()
        .ok_or_else(|| EmbedError::NotImplemented("expected node_content_key rows".into()))?;
    let node_id = ploke_db::to_uuid(&row[0])?;
    let content_key = ploke_db::to_uuid(&row[1])?;
    Ok((node_id, ContentKey(content_key)))
}

fn sample_node_vectors(db: &Database) -> Result<Vec<(Uuid, Vec<f32>)>, EmbedError> {
    use cozo::Vector;
    use ploke_db::multi_embedding::schema::EmbeddingSetExt;

    let set = db.with_active_set(|active| active.clone())?;
    let script = format!(
        "?[node_id, vector] := *{} {{ node_id, embedding_set_id, vector }} :limit 3",
        set.rel_name()
    );
    let rows = db.raw_query(&script)?;
    rows.rows
        .iter()
        .map(|row| {
            let node_id = ploke_db::to_uuid(&row[0])?;
            let vector = match &row[1] {
                DataValue::Vec(Vector::F32(values)) => values.iter().copied().collect(),
                other => {
                    return Err(EmbedError::NotImplemented(format!(
                        "unexpected embedding vector: {other:?}"
                    )));
                }
            };
            Ok((node_id, vector))
        })
        .collect()
}

/// Deterministic offline gate for the edit -> retract -> re-index cycle.
///
/// This replaces the flaky live `prototype1-step` loop gate (which depended on OpenRouter and a
/// SQLite starting-db snapshot) with a fully offline reproduction over a `FixtureDb` and the mock
/// embedder. It drives the real indexer pipeline (`next_batch` -> `process_batch`), the production
/// `retract_embedded_files` path, and the re-index finalization stat queries.
///
/// It guards against the regression where re-index finalization stat queries
/// (`count_complete_embeddings`) bound the temporal embedding relation incorrectly and reported 0
/// after a retract+reindex cycle. Before the fix this asserts unequal counts and fails; after the
/// fix the cycle completes, retracted nodes are recomputed, unchanged content is reused from the
/// content cache, and the stat queries agree.
#[tokio::test]
async fn reindex_after_retract_recomputes_changed_reuses_unchanged() -> Result<(), EmbedError> {
    use ploke_db::multi_embedding::ContentEmbeddingCache;
    use ploke_db::multi_embedding::db_ext::EmbeddingExt as _;

    super::reset_mock_embed_snippet_calls();
    let cache_path = std::env::temp_dir().join(format!(
        "ploke-retract-reindex-gate-{}.cozo.sqlite",
        Uuid::new_v4()
    ));
    let cache = Arc::new(ContentEmbeddingCache::open(&cache_path)?);

    let db = Arc::new(Database::new(
        setup_db_full_multi_embedding("fixture_nodes")
            .expect("fixture_nodes multi-embedding setup should succeed"),
    ));
    let active_set = db.with_active_set(|set| set.clone())?;

    // Cold seed: embed every unembedded node, populating both the DB and the content cache.
    let initial_unembedded = db.count_unembedded_nonfiles()?;
    assert!(
        initial_unembedded > 0,
        "fixture should have unembedded nodes"
    );
    run_cache_aware_indexer(&db, Arc::clone(&cache)).await?;
    assert_eq!(
        db.count_unembedded_nonfiles()?,
        0,
        "cold seed should embed every unembedded node"
    );

    let seeded_complete = db.count_complete_embeddings(&active_set)?;
    let seeded_rows = db.count_embeddings_for_set(&active_set)?;
    assert!(
        seeded_complete > 0,
        "cold seed should record complete embeddings"
    );
    assert_eq!(
        seeded_complete, seeded_rows,
        "after cold seed the complete-embedding stat must match the embedded-row count"
    );

    // Edit a file: retract every primary node embedding under one file module, exactly as the
    // production scan-for-change path does before re-indexing.
    let file_mod_id = db
        .get_file_data()?
        .first()
        .map(|file| file.id)
        .ok_or_else(|| {
            EmbedError::NotImplemented("fixture should have at least one file".into())
        })?;
    let mut retracted_any = false;
    for node_ty in NodeType::primary_nodes() {
        let res = db
            .retract_embedded_files(file_mod_id, node_ty)
            .map_err(EmbedError::from)?;
        retracted_any |= !res.rows.is_empty();
    }
    assert!(
        retracted_any,
        "retracting a seeded file should remove embedding rows"
    );

    let after_retract_rows = db.count_embeddings_for_set(&active_set)?;
    assert!(
        after_retract_rows < seeded_rows,
        "retraction must drop embedded rows ({after_retract_rows} < {seeded_rows})"
    );
    // The finalization stat query must agree with the raw row count (pre-fix it returned 0).
    assert_eq!(
        db.count_complete_embeddings(&active_set)?,
        after_retract_rows,
        "complete-embedding stat must track retraction, not panic or report 0"
    );
    let pending_after_retract = db.count_unembedded_nonfiles()?;
    assert!(
        pending_after_retract > 0,
        "retracted nodes should become pending again ({pending_after_retract})"
    );

    // Re-index: the retracted nodes share their content_key (content unchanged), so the indexer
    // should reuse cached vectors without calling the embedder.
    super::reset_mock_embed_snippet_calls();
    run_cache_aware_indexer(&db, Arc::clone(&cache)).await?;

    assert_eq!(
        db.count_unembedded_nonfiles()?,
        0,
        "re-index must complete with no remaining unembedded nodes"
    );
    let reindexed_rows = db.count_embeddings_for_set(&active_set)?;
    assert_eq!(
        reindexed_rows, seeded_rows,
        "re-index must restore every embedding row"
    );
    assert_eq!(
        db.count_complete_embeddings(&active_set)?,
        reindexed_rows,
        "complete-embedding stat must equal the embedded-row count after re-index"
    );
    assert_eq!(
        super::mock_embed_snippet_calls(),
        0,
        "unchanged content must be reused from the content cache during re-index"
    );

    let _ = std::fs::remove_file(cache_path);
    Ok(())
}

#[tokio::test]
async fn content_cache_cold_seed_embeds_all_warm_seed_reuses_vectors() -> Result<(), EmbedError> {
    use ploke_db::multi_embedding::ContentEmbeddingCache;

    super::reset_mock_embed_snippet_calls();
    let cache_path = std::env::temp_dir().join(format!(
        "ploke-w7-content-cache-{}.cozo.sqlite",
        Uuid::new_v4()
    ));
    let cache = Arc::new(ContentEmbeddingCache::open(&cache_path)?);

    let cold_db = Arc::new(Database::new(
        setup_db_full_multi_embedding("fixture_nodes")
            .expect("fixture_nodes multi-embedding setup should succeed"),
    ));
    let initial_unembedded = cold_db.count_unembedded_nonfiles()?;
    assert!(
        initial_unembedded > 0,
        "fixture should have unembedded nodes"
    );
    let edited_template = cold_db
        .get_unembedded_node_data(1, 0)
        .expect("expected at least one embeddable node")
        .into_iter()
        .next()
        .expect("expected typed embed batch");

    run_cache_aware_indexer(&cold_db, Arc::clone(&cache)).await?;
    assert_eq!(cold_db.count_unembedded_nonfiles()?, 0);
    let cold_embed_calls = super::mock_embed_snippet_calls();
    assert_eq!(
        cold_embed_calls, initial_unembedded,
        "cold cache should embed every unembedded node"
    );

    let cold_vectors = sample_node_vectors(&cold_db)?;
    assert!(
        cold_vectors
            .iter()
            .all(|(_, vector)| vector.iter().any(|value| *value != 0.0)),
        "mock vectors should be deterministic and non-zero"
    );

    super::reset_mock_embed_snippet_calls();
    let warm_db = Arc::new(Database::new(
        setup_db_full_multi_embedding("fixture_nodes")
            .expect("fixture_nodes multi-embedding setup should succeed"),
    ));
    assert_eq!(warm_db.count_unembedded_nonfiles()?, initial_unembedded);
    run_cache_aware_indexer(&warm_db, Arc::clone(&cache)).await?;
    assert_eq!(warm_db.count_unembedded_nonfiles()?, 0);
    assert_eq!(
        super::mock_embed_snippet_calls(),
        0,
        "warm cache should reuse vectors without calling the embedder"
    );

    let warm_vectors = sample_node_vectors(&warm_db)?;
    assert_eq!(
        cold_vectors, warm_vectors,
        "warm-run vectors should match cold-run cache hits"
    );

    let (edited_node_id, _old_key) = first_content_key_row(&warm_db)?;
    let mut edited_item = edited_template.clone();
    edited_item.v[0].id = edited_node_id;
    edited_item.v[0].content_key = Some(ContentKey(Uuid::new_v4()));
    let io = IoManagerHandle::new();
    let embedding_runtime = Arc::new(EmbeddingRuntime::from_shared_set(
        Arc::clone(&warm_db.active_embedding_set),
        EmbeddingProcessor::new_mock(),
    ));
    let (cancellation_token, cancel_handle) = CancellationToken::new();
    let indexer = IndexerTask::new(
        Arc::clone(&warm_db),
        io,
        embedding_runtime,
        cancellation_token,
        cancel_handle,
        Some(8),
    )
    .with_content_cache(Arc::clone(&cache));

    super::reset_mock_embed_snippet_calls();
    indexer.process_batch(vec![edited_item], |_, _| {}).await?;
    assert_eq!(
        super::mock_embed_snippet_calls(),
        1,
        "edited content key should miss cache and invoke embedder once"
    );

    let _ = std::fs::remove_file(cache_path);
    Ok(())
}

/// Live, real-provider proof that content-keyed dense embedding reuse works end to end.
///
/// Unlike the mock-based gates above, this hits the REAL OpenRouter embeddings API through the
/// production `IndexerTask` + `ContentEmbeddingCache` path. It is `#[ignore]`d (real spend) and
/// additionally no-ops unless `OPENROUTER_API_KEY` is present and `OPENROUTER_EMBEDDINGS_URL` is
/// unset, so it only runs when explicitly invoked with `--ignored`.
///
/// Run with:
/// `OPENROUTER_API_KEY=... cargo test -p ploke-embed --features live_api_tests \
///   live_content_keyed_embedding_reuse_end_to_end -- --ignored --nocapture`
mod live_content_key_reuse {
    use std::collections::{HashMap, HashSet};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use cozo::{DataValue, Vector};
    use ploke_core::embeddings::{
        EmbeddingModelId, EmbeddingProviderSlug, EmbeddingSet, EmbeddingShape,
    };
    use ploke_core::{ContentKey, RetrievalScope};
    use ploke_db::{Database, NodeType};
    use ploke_db::multi_embedding::ContentEmbeddingCache;
    use ploke_db::multi_embedding::db_ext::EmbeddingExt as _;
    use ploke_db::multi_embedding::hnsw_ext::HnswExt as _;
    use ploke_db::multi_embedding::schema::EmbeddingSetExt as _;
    use ploke_io::IoManagerHandle;
    use ploke_test_utils::{
        fixtures_crates_dir, setup_db_full_multi_embedding,
        setup_db_full_multi_embedding_at_path,
    };
    use uuid::Uuid;

    use crate::cancel_token::CancellationToken;
    use crate::config::{OpenRouterConfig, TruncatePolicy};
    use crate::error::EmbedError;
    use crate::indexer::{EmbeddingProcessor, EmbeddingSource, IndexerTask};
    use crate::providers::openrouter::OpenRouterBackend;
    use crate::runtime::EmbeddingRuntime;

    const FIXTURE: &str = "fixture_tracking_hash";
    const MODEL: &str = "mistralai/codestral-embed-2505";
    const DIMS: usize = 1536;

    fn live_gate_satisfied() -> bool {
        let key_ok = std::env::var("OPENROUTER_API_KEY")
            .ok()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        let url_unset = std::env::var("OPENROUTER_EMBEDDINGS_URL").is_err();
        key_ok && url_unset
    }

    fn openrouter_processor() -> EmbeddingProcessor {
        let cfg = OpenRouterConfig {
            model: MODEL.to_string(),
            dimensions: Some(DIMS),
            request_dimensions: None,
            snippet_batch_size: 100,
            max_in_flight: 2,
            requests_per_second: None,
            max_attempts: 4,
            initial_backoff_ms: 500,
            max_backoff_ms: 10_000,
            input_type: Some("code-snippet".into()),
            provider_order: None,
            allow_fallbacks: None,
            timeout_secs: 40,
            truncate_policy: TruncatePolicy::Truncate,
        };
        EmbeddingProcessor::new(EmbeddingSource::OpenRouter(
            OpenRouterBackend::new(&cfg).expect("OpenRouter backend init"),
        ))
    }

    fn openrouter_set() -> EmbeddingSet {
        EmbeddingSet::new(
            EmbeddingProviderSlug::new_from_str("openrouter"),
            EmbeddingModelId::new_from_str(MODEL),
            EmbeddingShape::new_dims_default(DIMS as u32),
        )
    }

    /// Build a runtime over the DB's shared active-set handle and activate the OpenRouter set so
    /// the DB vector relation and the runtime agree (production hot-swap path).
    fn activate_openrouter(db: &Arc<Database>) -> Result<Arc<EmbeddingRuntime>, EmbedError> {
        let runtime = Arc::new(EmbeddingRuntime::from_shared_set(
            Arc::clone(&db.active_embedding_set),
            openrouter_processor(),
        ));
        runtime.activate(db, openrouter_set(), Arc::new(openrouter_processor()))?;
        Ok(runtime)
    }

    /// Drive the production indexer (`next_batch` -> `process_batch`) to completion against a real
    /// provider runtime and the supplied persistent content cache.
    async fn run_real_index(
        db: &Arc<Database>,
        runtime: Arc<EmbeddingRuntime>,
        cache: Arc<ContentEmbeddingCache>,
    ) -> Result<(), EmbedError> {
        let io = IoManagerHandle::new();
        let (cancellation_token, cancel_handle) = CancellationToken::new();
        let indexer = IndexerTask::new(
            Arc::clone(db),
            io,
            runtime,
            cancellation_token,
            cancel_handle,
            Some(64),
        )
        .with_content_cache(cache);

        let total = db.count_unembedded_nonfiles()?;
        let mut processed = 0usize;
        while let Some(batch) = indexer.next_batch(total).await? {
            let node_count = batch.iter().fold(0, |acc, typed| acc + typed.v.len());
            indexer.process_batch(batch, |_, _| {}).await?;
            processed += node_count;
            if processed >= total {
                break;
            }
        }
        Ok(())
    }

    /// Content keys of the nodes pending embedding, enumerated through the exact
    /// `get_rel_with_cursor` path the indexer's `next_batch` draws from (which populates
    /// `content_key`). Fails loudly if any pending node lacks a content key, since that would
    /// otherwise force a real provider call on the warm run.
    fn unembedded_content_keys(db: &Database) -> Result<Vec<ContentKey>, EmbedError> {
        let mut keys = Vec::new();
        for node_type in NodeType::primary_nodes() {
            let batch = db
                .get_rel_with_cursor(node_type, 100_000, Uuid::nil())
                .map_err(EmbedError::from)?;
            for emb in batch.v {
                let key = emb.content_key.ok_or_else(|| {
                    EmbedError::NotImplemented(format!(
                        "pending node {} ({}) has no content key",
                        emb.id, emb.name
                    ))
                })?;
                keys.push(key);
            }
        }
        Ok(keys)
    }

    fn db_content_keys(db: &Database) -> Result<HashSet<ContentKey>, EmbedError> {
        let rows = db.raw_query("?[content_key] := *node_content_key { content_key }")?;
        let mut keys = HashSet::new();
        for row in rows.rows {
            keys.insert(ContentKey(ploke_db::to_uuid(&row[0])?));
        }
        Ok(keys)
    }

    /// Map every stored node vector back to its content key for cross-run vector comparison.
    fn db_vectors_by_content_key(
        db: &Database,
        set: &EmbeddingSet,
    ) -> Result<HashMap<ContentKey, Vec<f32>>, EmbedError> {
        let script = format!(
            "?[content_key, vector] := *node_content_key {{ node_id, content_key }}, \
             *{} {{ node_id, vector }}",
            set.rel_name()
        );
        let rows = db.raw_query(&script)?;
        let mut out = HashMap::new();
        for row in rows.rows {
            let key = ContentKey(ploke_db::to_uuid(&row[0])?);
            let vector = match &row[1] {
                DataValue::Vec(Vector::F32(values)) => values.iter().copied().collect(),
                other => {
                    return Err(EmbedError::NotImplemented(format!(
                        "unexpected embedding vector: {other:?}"
                    )));
                }
            };
            out.insert(key, vector);
        }
        Ok(out)
    }

    fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dst)?;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            let from = entry.path();
            let to = dst.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                copy_dir_recursive(&from, &to)?;
            } else {
                std::fs::copy(&from, &to)?;
            }
        }
        Ok(())
    }

    fn vectors_equal(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x == y)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore = "live OpenRouter embedding spend; run explicitly with --ignored"]
    async fn live_content_keyed_embedding_reuse_end_to_end() -> Result<(), EmbedError> {
        if !live_gate_satisfied() {
            eprintln!(
                "SKIP live_content_keyed_embedding_reuse_end_to_end: set OPENROUTER_API_KEY and \
                 unset OPENROUTER_EMBEDDINGS_URL to run the real-provider proof"
            );
            return Ok(());
        }

        let set = openrouter_set();
        let cache_path = std::env::temp_dir().join(format!(
            "ploke-live-content-key-reuse-{}.cozo.sqlite",
            Uuid::new_v4()
        ));
        let _ = std::fs::remove_file(&cache_path);
        let cache = Arc::new(ContentEmbeddingCache::open(&cache_path)?);
        eprintln!("[live] cold content cache: {}", cache_path.display());

        // ---------- Criterion 1: COLD index with real embeddings populates the cache ----------
        let cold_db = Arc::new(Database::new(
            setup_db_full_multi_embedding(FIXTURE)
                .expect("cold fixture multi-embedding setup"),
        ));
        let cold_runtime = activate_openrouter(&cold_db)?;
        let cold_unembedded = cold_db.count_unembedded_nonfiles()?;
        assert!(cold_unembedded > 0, "fixture must have unembedded nodes");

        run_real_index(&cold_db, Arc::clone(&cold_runtime), Arc::clone(&cache)).await?;
        assert_eq!(
            cold_db.count_unembedded_nonfiles()?,
            0,
            "cold real index must embed every node"
        );

        // The embedded universe is the set of content keys that actually received a stored vector
        // (not every node_content_key row: file/module-scoped nodes carry content keys but are not
        // embedded as non-file nodes).
        let cold_embedded = db_vectors_by_content_key(&cold_db, &set)?;
        let embedded_universe: Vec<ContentKey> = cold_embedded.keys().copied().collect();
        assert!(
            !embedded_universe.is_empty(),
            "cold run must embed at least one content-keyed node"
        );
        let cold_cache_hits = cache.get_batch(&set, &embedded_universe)?;
        assert_eq!(
            cold_cache_hits.len(),
            embedded_universe.len(),
            "every embedded content key must be present in the cache after the cold run"
        );
        for (key, vector) in &cold_cache_hits {
            assert_eq!(vector.len(), DIMS, "cached vector for {key:?} must be 1536-d");
            assert!(
                vector.iter().any(|v| *v != 0.0),
                "cached vector for {key:?} must contain real non-zero values"
            );
        }
        let cold_cache_count = cold_cache_hits.len();
        let cold_keys = db_content_keys(&cold_db)?;
        assert!(cache_path.exists(), "content cache file must exist on disk");
        eprintln!(
            "[live] PASS criterion 1: cold embedded {} nodes; cache has {} real 1536-d vectors \
             ({} total content keys parsed)",
            cold_unembedded,
            cold_cache_count,
            cold_keys.len()
        );

        // ---------- Criterion 2: WARM index at a DIFFERENT absolute root reuses with 0 calls ----
        let warm_root = std::env::temp_dir().join(format!("ploke-live-warm-root-{}", Uuid::new_v4()));
        copy_dir_recursive(&fixtures_crates_dir().join(FIXTURE), &warm_root.join(FIXTURE))
            .expect("copy fixture crate to second root");
        let warm_db = Arc::new(Database::new(
            setup_db_full_multi_embedding_at_path(&warm_root.join(FIXTURE))
                .expect("warm fixture multi-embedding setup at second root"),
        ));
        let warm_runtime = activate_openrouter(&warm_db)?;
        let warm_unembedded = warm_db.count_unembedded_nonfiles()?;
        assert!(warm_unembedded > 0, "warm db must start unembedded");

        let warm_keys = db_content_keys(&warm_db)?;
        assert_eq!(
            warm_keys, cold_keys,
            "content keys must be identical across absolute roots (path-independent reuse)"
        );
        // Airtight 'zero provider calls' precondition: enumerate EXACTLY the nodes the warm indexer
        // will process (the same `get_unembedded_node_data` path `next_batch` draws from) and assert
        // every one already has its content key cached. With no misses, `process_batch` never calls
        // the provider.
        let warm_to_embed = unembedded_content_keys(&warm_db)?;
        assert!(
            !warm_to_embed.is_empty(),
            "warm db must have nodes pending embedding"
        );
        let warm_precache_hits = cache.get_batch(&set, &warm_to_embed)?;
        assert_eq!(
            warm_precache_hits.len(),
            warm_to_embed.len(),
            "every warm node pending embedding must be a cache hit before indexing \
             (=> zero provider calls): {}/{} cached",
            warm_precache_hits.len(),
            warm_to_embed.len()
        );

        run_real_index(&warm_db, Arc::clone(&warm_runtime), Arc::clone(&cache)).await?;
        assert_eq!(
            warm_db.count_unembedded_nonfiles()?,
            0,
            "warm index must finish fully embedded purely from cache"
        );
        // Cache universe must be unchanged: warm embedded the same content-key set as cold.
        let warm_cache_after = cache.get_batch(&set, &embedded_universe)?;
        assert_eq!(
            warm_cache_after.len(),
            cold_cache_count,
            "warm run must not change the embedded cache universe"
        );
        // Reused vectors must match the cold-run vectors exactly.
        let cold_vectors = db_vectors_by_content_key(&cold_db, &set)?;
        let warm_vectors = db_vectors_by_content_key(&warm_db, &set)?;
        assert_eq!(
            warm_vectors.len(),
            cold_vectors.len(),
            "warm db must store one vector per content key"
        );
        for (key, warm_vec) in &warm_vectors {
            let cold_vec = cold_vectors
                .get(key)
                .expect("warm content key must exist in cold run");
            assert!(
                vectors_equal(warm_vec, cold_vec),
                "reused vector for {key:?} must exactly match the cold-run vector"
            );
        }
        eprintln!(
            "[live] PASS criterion 2: warm root {} reused {} vectors, 0 new cache rows, exact match",
            warm_root.display(),
            warm_vectors.len()
        );

        // ---------- Criterion 3: editing ONE item's content key incurs exactly one real embed ----
        // Capture a real, fully-populated embeddable node (valid file path + byte span) from a
        // fresh DB, then simulate an edit by giving it a brand-new content key. Processing only
        // that one item must miss the cache and trigger exactly one real provider embedding.
        let edit_db = Arc::new(Database::new(
            setup_db_full_multi_embedding(FIXTURE).expect("edit fixture setup"),
        ));
        let edit_runtime = activate_openrouter(&edit_db)?;
        let mut edited_batch = edit_db
            .get_unembedded_node_data(1, 0)?
            .into_iter()
            .next()
            .expect("expected at least one embeddable node");
        let edited_key = ContentKey(Uuid::new_v4());
        edited_batch.v.truncate(1);
        edited_batch.v[0].content_key = Some(edited_key);

        assert!(
            cache
                .get_batch(&set, &[edited_key])?
                .is_empty(),
            "freshly-minted edited content key must be absent from the cache"
        );

        let io = IoManagerHandle::new();
        let (cancel_token, cancel_handle) = CancellationToken::new();
        let edit_indexer = IndexerTask::new(
            Arc::clone(&edit_db),
            io,
            Arc::clone(&edit_runtime),
            cancel_token,
            cancel_handle,
            Some(8),
        )
        .with_content_cache(Arc::clone(&cache));
        edit_indexer
            .process_batch(vec![edited_batch], |_, _| {})
            .await?;

        let edited_hit = cache.get_batch(&set, &[edited_key])?;
        assert_eq!(
            edited_hit.len(),
            1,
            "edited content key must be embedded and cached exactly once"
        );
        assert!(
            edited_hit
                .get(&edited_key)
                .is_some_and(|v| v.len() == DIMS && v.iter().any(|x| *x != 0.0)),
            "edited item must receive a real non-zero 1536-d vector"
        );
        // Unchanged items remain reusable: the cold universe is still fully cached and unchanged.
        let after_edit_universe =
            cache.get_batch(&set, &cold_keys.iter().copied().collect::<Vec<_>>())?;
        assert_eq!(
            after_edit_universe.len(),
            cold_cache_count,
            "unchanged content keys must remain cached and reusable after the edit"
        );
        eprintln!(
            "[live] PASS criterion 3: edited key {edited_key:?} triggered exactly one real embed; \
             unchanged items still reuse"
        );

        // ---------- Criterion 4: real edit->retract->reindex completes with NO Cozo panic --------
        let active_set = cold_db.with_active_set(|s| s.clone())?;
        let seeded_rows = cold_db.count_embeddings_for_set(&active_set)?;
        let file_id = cold_db
            .get_file_data()?
            .first()
            .map(|file| file.id)
            .expect("fixture must contain at least one file");
        let mut retracted_any = false;
        for node_ty in NodeType::primary_nodes() {
            let res = cold_db
                .retract_embedded_files(file_id, node_ty)
                .map_err(EmbedError::from)?;
            retracted_any |= !res.rows.is_empty();
        }
        assert!(retracted_any, "retracting a seeded file must drop embedding rows");

        let after_retract_rows = cold_db.count_embeddings_for_set(&active_set)?;
        assert!(
            after_retract_rows < seeded_rows,
            "retraction must reduce embedded rows ({after_retract_rows} < {seeded_rows})"
        );
        // The finalization stat query is the one that previously panicked with
        // `Expected Uuid, found Validity`; it must agree with the raw row count.
        assert_eq!(
            cold_db.count_complete_embeddings(&active_set)?,
            after_retract_rows,
            "complete-embedding stat must track retraction without a Cozo Validity panic"
        );
        assert!(
            cold_db.count_unembedded_nonfiles()? > 0,
            "retracted nodes must become pending again"
        );

        // Reindex: content is unchanged so every retracted node reuses its cached vector.
        run_real_index(&cold_db, Arc::clone(&cold_runtime), Arc::clone(&cache)).await?;
        assert_eq!(
            cold_db.count_unembedded_nonfiles()?,
            0,
            "reindex after retract must complete with no remaining unembedded nodes"
        );
        let reindexed_rows = cold_db.count_embeddings_for_set(&active_set)?;
        assert_eq!(
            reindexed_rows, seeded_rows,
            "reindex must restore every embedding row"
        );
        assert_eq!(
            cold_db.count_complete_embeddings(&active_set)?,
            reindexed_rows,
            "complete-embedding stat must equal the embedded-row count after reindex"
        );
        eprintln!(
            "[live] PASS criterion 4: retract({seeded_rows}->{after_retract_rows}) + reindex(->{reindexed_rows}) \
             completed with no Cozo Validity panic"
        );

        // ---------- Criterion 5: a dense query returns plausibly relevant results ----------------
        cold_db.create_embedding_index(&active_set)?;
        let query = "function that doubles an integer by multiplying it by two";
        let query_vec = cold_runtime
            .generate_embeddings(vec![query.to_string()])
            .await?
            .into_iter()
            .next()
            .expect("query embedding");
        assert_eq!(query_vec.len(), DIMS, "query embedding must be 1536-d");

        let results = cold_db.search_similar_for_set(
            &active_set,
            NodeType::Function,
            RetrievalScope::LoadedWorkspace,
            query_vec,
            5,
            16,
            5,
            None,
        )?;
        assert!(
            !results.typed_data.v.is_empty(),
            "dense query must return at least one function"
        );
        assert_eq!(
            results.typed_data.v.len(),
            results.dist.len(),
            "distances must align with returned nodes"
        );
        let ranked: Vec<(String, f64)> = results
            .typed_data
            .v
            .iter()
            .zip(results.dist.iter())
            .map(|(node, dist)| (node.name.clone(), *dist))
            .collect();
        eprintln!("[live] dense query ranking for {query:?}: {ranked:?}");
        assert!(
            ranked.iter().any(|(name, _)| name == "function_one"),
            "the relevant `function_one` (a * 2) must appear in dense results, got {ranked:?}"
        );
        eprintln!("[live] PASS criterion 5: dense retrieval returned relevant results");

        // Cleanup (best-effort).
        let _ = std::fs::remove_file(&cache_path);
        let _ = std::fs::remove_dir_all(&warm_root);
        Ok(())
    }
}
