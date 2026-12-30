use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cozo::DataValue;
use ploke_db::Database;
use ploke_embed::cancel_token::CancellationToken;
use ploke_embed::indexer::{EmbeddingProcessor, IndexerTask};
use ploke_embed::runtime::EmbeddingRuntime;
use ploke_io::IoManagerHandle;
use ploke_rag::TokenBudget;
use ploke_test_utils::workspace_root;
use ploke_tui as tui;
use ploke_tui::AppEvent;
use ploke_tui::app_state::{IndexTarget, IndexTargetDir};
use tokio::sync::{Mutex, RwLock};

use tui::app_state::events::SystemEvent;
use tui::app_state::handlers::indexing::index_workspace;
use tui::app_state::{
    AppState, ChatState, ConfigState, RuntimeConfig, SystemState, scan_for_change_for_test,
    scan_paths_for_change_for_test, workspace_remove_for_test, workspace_status_for_test,
    workspace_update_for_test,
};
use tui::chat_history::ChatHistory;
use tui::event_bus::{EventBus, EventBusCaps};

use crate::workspace_subset_remove::XdgConfigHomeGuard;

/// A copy of `ws_fixture_01`. The tests here edit its files, and other tests read the original.
fn private_workspace() -> (tempfile::TempDir, PathBuf) {
    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).expect("create directory of the copy");
        for entry in std::fs::read_dir(from).expect("read fixture directory") {
            let source = entry.expect("fixture entry").path();
            let copy = to.join(source.file_name().expect("fixture entry name"));
            if source.is_dir() {
                copy_dir(&source, &copy);
            } else {
                std::fs::copy(&source, &copy).expect("copy fixture file");
            }
        }
    }
    let dir = tempfile::tempdir().expect("temp workspace");
    let root = std::fs::canonicalize(dir.path()).expect("canonical workspace root");
    copy_dir(
        &workspace_root().join("tests/fixture_workspace/ws_fixture_01"),
        &root,
    );
    (dir, root)
}

fn add_member(workspace_root: &Path) {
    std::fs::create_dir_all(workspace_root.join("added/src")).expect("folder of the new member");
    let package = "[package]\nname = \"added\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    std::fs::write(workspace_root.join("added/Cargo.toml"), package).expect("new manifest");
    std::fs::write(workspace_root.join("added/src/lib.rs"), "").expect("new library");
    let manifest = workspace_root.join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest).expect("workspace manifest");
    let with_member = text.replacen("members = [", "members = [\"added\", ", 1);
    assert_ne!(text, with_member);
    std::fs::write(&manifest, with_member).expect("add the member");
}

fn build_state() -> Arc<AppState> {
    let db = Arc::new(Database::init_with_schema().expect("init db"));
    let embedder = Arc::new(EmbeddingRuntime::from_shared_set(
        Arc::clone(&db.active_embedding_set),
        EmbeddingProcessor::new_mock(),
    ));
    let io_handle = IoManagerHandle::new();
    let (index_cancellation_token, index_cancel_handle) = CancellationToken::new();
    let indexer_task = IndexerTask::new(
        Arc::clone(&db),
        io_handle.clone(),
        Arc::clone(&embedder),
        index_cancellation_token,
        index_cancel_handle,
        None,
    );
    Arc::new(AppState {
        chat: ChatState::new(ChatHistory::new()),
        config: ConfigState::new(RuntimeConfig::default()),
        system: SystemState::default(),
        indexing_state: RwLock::new(None),
        indexer_task: Some(Arc::new(indexer_task)),
        indexing_control: Arc::new(Mutex::new(None)),
        db,
        embedder,
        io_handle,
        proposals: RwLock::new(HashMap::new()),
        create_proposals: RwLock::new(HashMap::new()),
        rag: None,
        budget: TokenBudget::default(),
    })
}

fn function_has_embedding(
    db: &Database,
    embedding_set: &ploke_core::embeddings::EmbeddingSet,
    function_name: &str,
) -> bool {
    let vec_rel = embedding_set.rel_name.clone();
    let script = format!(
        r#"?[name] := *function {{ id, name @ 'NOW' }},
            *{vec_rel} {{ node_id: id @ 'NOW' }},
            name = "{function_name}""#
    );
    let query = db.raw_query(&script).expect("query function embeddings");
    !query.rows.is_empty()
}

fn function_node_id(db: &Database, function_name: &str) -> uuid::Uuid {
    let script = format!(r#"?[id] := *function {{ id, name @ 'NOW' }}, name = "{function_name}""#);
    let query = db.raw_query(&script).expect("query function id");
    match query
        .rows
        .first()
        .and_then(|row| row.first())
        .expect("function row present")
    {
        DataValue::Uuid(wrapper) => wrapper.0,
        other => panic!("expected uuid for function id, got {other:?}"),
    }
}

fn function_exists(db: &Database, function_name: &str) -> bool {
    let script = format!(r#"?[id] := *function {{ id, name @ 'NOW' }}, name = "{function_name}""#);
    !db.raw_query(&script)
        .expect("query function")
        .rows
        .is_empty()
}

/// A pass here proves workspace status computes freshness over all loaded
/// member crates, not just the focused crate, and that workspace update
/// refreshes stale members without dropping embeddings from untouched members.
#[tokio::test]
async fn workspace_status_and_update_operate_per_loaded_crate() {
    let (_dir, workspace_root) = private_workspace();
    let changed_member = workspace_root.join("member_root/src/lib.rs");

    let state = build_state();
    let event_bus = Arc::new(EventBus::new(EventBusCaps::default()));

    index_workspace(
        &state,
        &event_bus,
        Some(IndexTargetDir::new(workspace_root.clone())),
        true,
    )
    .await;

    let active_set = state
        .db
        .with_active_set(|set| set.clone())
        .expect("active embedding set");
    let nested_value_id = function_node_id(&state.db, "nested_value");
    let dims = state.embedder.dimensions().expect("mock embedder dims");
    state
        .db
        .update_embeddings_batch(vec![(nested_value_id, vec![0.25; dims])])
        .expect("seed unchanged member embedding");
    assert!(
        function_has_embedding(&state.db, &active_set, "nested_value"),
        "seeded unchanged member embedding should be present before workspace update"
    );

    let changed = std::fs::read_to_string(&changed_member)
        .expect("read changed member file")
        .replace("41", "42");
    std::fs::write(&changed_member, changed).expect("write changed member file");

    workspace_status_for_test(&state, &event_bus)
        .await
        .expect("workspace status");

    let mut freshness = state.system.workspace_freshness_for_test().await;
    freshness.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        freshness.len(),
        2,
        "both loaded workspace members must be tracked"
    );
    assert_eq!(
        freshness,
        vec![
            (
                workspace_root.join("member_root"),
                tui::app_state::core::WorkspaceFreshness::Stale,
            ),
            (
                workspace_root.join("nested/member_nested"),
                tui::app_state::core::WorkspaceFreshness::Fresh,
            ),
        ]
    );

    workspace_update_for_test(&state, &event_bus)
        .await
        .expect("workspace update");

    let mut refreshed = state.system.workspace_freshness_for_test().await;
    refreshed.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        refreshed,
        vec![
            (
                workspace_root.join("member_root"),
                tui::app_state::core::WorkspaceFreshness::Fresh,
            ),
            (
                workspace_root.join("nested/member_nested"),
                tui::app_state::core::WorkspaceFreshness::Fresh,
            ),
        ]
    );
    assert!(
        function_has_embedding(&state.db, &active_set, "nested_value"),
        "workspace update must preserve embeddings for unchanged member crates"
    );
}

/// A pass here proves post-apply refresh can target the crate that owns the
/// changed file instead of scanning whichever crate is currently focused.
#[tokio::test]
async fn targeted_scan_refreshes_changed_member_independent_of_focus() {
    let (_dir, workspace_root) = private_workspace();
    let focused_member = workspace_root.join("member_root");
    let changed_member_file = workspace_root.join("nested/member_nested/src/lib.rs");

    let state = build_state();
    let event_bus = Arc::new(EventBus::new(EventBusCaps::default()));

    index_workspace(
        &state,
        &event_bus,
        Some(IndexTargetDir::new(workspace_root.clone())),
        true,
    )
    .await;
    state.system.set_crate_focus_for_test(focused_member).await;

    assert!(
        function_exists(&state.db, "nested_value"),
        "nested member function should be indexed before mutation"
    );
    assert!(
        !function_exists(&state.db, "nested_value_after_targeted_scan"),
        "renamed function should not be indexed before mutation"
    );

    let changed = std::fs::read_to_string(&changed_member_file)
        .expect("read nested member file")
        .replace("nested_value", "nested_value_after_targeted_scan");
    std::fs::write(&changed_member_file, changed).expect("write nested member file");

    let (scan_tx, scan_rx) = tokio::sync::oneshot::channel();
    scan_paths_for_change_for_test(
        &state,
        &event_bus,
        vec![changed_member_file.clone()],
        scan_tx,
    )
    .await
    .expect("targeted scan");
    let changed_paths = scan_rx
        .await
        .expect("targeted scan sender")
        .expect("targeted scan should detect the nested member file");

    assert!(
        changed_paths.contains(&changed_member_file),
        "targeted scan should report the touched nested member file; got {changed_paths:?}"
    );
    assert!(
        !function_exists(&state.db, "nested_value"),
        "old nested member function row should be retracted after targeted scan"
    );
    assert!(
        function_exists(&state.db, "nested_value_after_targeted_scan"),
        "renamed nested member function should be indexed after targeted scan"
    );
}

/// The scan before each message looks at every loaded crate, whichever one is chosen.
#[tokio::test]
async fn scan_notices_edits_in_every_loaded_crate() {
    let (_dir, workspace_root) = private_workspace();
    let state = build_state();
    let event_bus = Arc::new(EventBus::new(EventBusCaps::default()));
    let target = IndexTargetDir::new(workspace_root.clone());
    index_workspace(&state, &event_bus, Some(target), true).await;

    let edits = [
        ("member_root/src/lib.rs", "added_to_root"),
        ("nested/member_nested/src/lib.rs", "added_to_nested"),
    ];
    let mut edited = Vec::new();
    for (file, name) in edits {
        let path = workspace_root.join(file);
        let text = std::fs::read_to_string(&path).expect("read member file");
        std::fs::write(&path, format!("{text}\npub fn {name}() {{}}\n"))
            .expect("write member file");
        edited.push(path);
    }

    let mut events = event_bus.realtime_tx.subscribe();
    let (scan_tx, scan_rx) = tokio::sync::oneshot::channel();
    scan_for_change_for_test(&state, &event_bus, scan_tx)
        .await
        .expect("scan");
    let mut embedded_again = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let AppEvent::System(SystemEvent::ReIndex { target }) = event {
            embedded_again.push(target);
        }
    }
    // Each would go through the whole workspace
    assert_eq!(embedded_again, [IndexTarget::LoadedWorkspace]);
    let mut changed = scan_rx.await.expect("scan result").expect("changed files");
    changed.sort();
    assert_eq!(changed, edited);
    for (_, name) in edits {
        assert!(function_exists(&state.db, name), "{name} is not indexed");
    }
}

/// The scan before each message reads no new member, so it has to say that there is one.
#[tokio::test]
async fn a_scan_tells_once_that_the_members_changed() {
    let (_dir, workspace_root) = private_workspace();
    let state = build_state();
    let event_bus = Arc::new(EventBus::new(EventBusCaps::default()));
    let target = IndexTargetDir::new(workspace_root.clone());
    index_workspace(&state, &event_bus, Some(target.clone()), true).await;
    let mut errors = event_bus.subscribe(tui::EventPriority::Background);
    let mut told = async || {
        let (scan_tx, _) = tokio::sync::oneshot::channel();
        let scan = scan_for_change_for_test(&state, &event_bus, scan_tx).await;
        scan.expect("scan");
        let mut told = Vec::new();
        while let Ok(event) = errors.try_recv() {
            if let AppEvent::Error(error) = event {
                told.push(error.message);
            }
        }
        told
    };
    assert_eq!(told().await, Vec::<String>::new());

    add_member(&workspace_root);
    let first = told().await;
    assert_eq!(first.len(), 1, "{first:?}");
    assert!(first[0].contains("Not indexed yet: ") && first[0].contains("added"));
    assert_eq!(told().await, Vec::<String>::new());

    index_workspace(&state, &event_bus, Some(target), true).await;
    assert_eq!(told().await, Vec::<String>::new());
}

async fn scan_errors(state: &Arc<AppState>, event_bus: &Arc<EventBus>) -> Vec<String> {
    let mut errors = event_bus.subscribe(tui::EventPriority::Background);
    let (scan_tx, _) = tokio::sync::oneshot::channel();
    let scan = scan_for_change_for_test(state, event_bus, scan_tx).await;
    scan.expect_err("the scan fails");
    let mut told = Vec::new();
    while let Ok(event) = errors.try_recv() {
        if let AppEvent::Error(error) = event {
            told.push(error.message);
        }
    }
    told
}

#[tokio::test]
async fn a_deleted_member_is_an_error_that_says_what_helps() {
    let (_dir, workspace_root) = private_workspace();
    let state = build_state();
    let event_bus = Arc::new(EventBus::new(EventBusCaps::default()));
    let target = IndexTargetDir::new(workspace_root.clone());
    index_workspace(&state, &event_bus, Some(target), true).await;
    let member = workspace_root.join("nested/member_nested");
    std::fs::remove_dir_all(&member).expect("delete a member");

    for _ in 0..2 {
        let told = scan_errors(&state, &event_bus).await;
        let place = format!("no Cargo.toml in {}. `/index` reads", member.display());
        let about = told.iter().filter(|told| told.contains(&place));
        assert_eq!(about.count(), 1, "{told:?}");
        assert!(
            told.iter().all(|told| !told.contains("cargo check")),
            "{told:?}"
        );
    }
    let failure = state
        .with_system_read(|sys| sys.last_parse_failure().cloned())
        .await;
    assert_eq!(failure.expect("a failure").target_dir, member);
}

#[tokio::test]
async fn a_folder_that_was_never_read_is_named_at_the_next_scan() {
    let (_dir, workspace_root) = private_workspace();
    let state = build_state();
    let event_bus = Arc::new(EventBus::new(EventBusCaps::default()));
    let broken = workspace_root.join("member_root/src/lib.rs");
    let text = std::fs::read_to_string(&broken).expect("the first member");
    std::fs::write(&broken, "pub fn {").expect("break the first member");
    let target = IndexTargetDir::new(workspace_root.clone());
    index_workspace(&state, &event_bus, Some(target.clone()), true).await;

    let told = scan_errors(&state, &event_bus).await;
    let command = format!("`/index start {}`", workspace_root.display());
    assert!(told.len() == 1 && told[0].contains(&command), "{told:?}");
    assert_eq!(scan_errors(&state, &event_bus).await, Vec::<String>::new());

    std::fs::write(&broken, text).expect("repair it");
    index_workspace(&state, &event_bus, Some(target), true).await;
    let (scan_tx, _) = tokio::sync::oneshot::channel();
    let scan = scan_for_change_for_test(&state, &event_bus, scan_tx).await;
    scan.expect("all is read");
}

/// A crate that does not parse is reported, and does not hide edits in the crates after it.
#[tokio::test]
async fn a_broken_crate_does_not_stop_the_scan() {
    let (_dir, workspace_root) = private_workspace();
    let state = build_state();
    let event_bus = Arc::new(EventBus::new(EventBusCaps::default()));
    let target = IndexTargetDir::new(workspace_root.clone());
    index_workspace(&state, &event_bus, Some(target), true).await;

    let members = ["member_root/src/lib.rs", "nested/member_nested/src/lib.rs"];
    let [broken, edited] = members.map(|file| workspace_root.join(file));
    std::fs::write(&broken, "pub fn {").expect("break the first member");
    std::fs::write(&edited, "pub fn added_to_nested() {}").expect("edit the second member");

    let (scan_tx, _scan_rx) = tokio::sync::oneshot::channel();
    let scanned = scan_for_change_for_test(&state, &event_bus, scan_tx).await;
    let error = scanned.expect_err("one member does not parse").to_string();
    assert!(error.contains("member_root"), "{error}");
    assert!(function_exists(&state.db, "added_to_nested"));
    // The second member was stored after the first had failed. Search and edits stay blocked all the same.
    let failure = || state.with_system_read(|sys| sys.last_parse_failure().cloned());
    let failed = failure().await.expect("the first member is still broken");
    assert_eq!(failed.target_dir, workspace_root.join("member_root"));

    std::fs::write(&broken, "pub fn repaired() {}").expect("repair the first member");
    let (scan_tx, _scan_rx) = tokio::sync::oneshot::channel();
    scan_for_change_for_test(&state, &event_bus, scan_tx)
        .await
        .expect("both members parse");
    assert!(failure().await.is_none());
}

/// Only changed embeddings are made again after an edit. A package that was added to the manifest since is not in the
/// graph, so it does not count as loaded, or every later scan would stop at it.
#[tokio::test]
async fn embedding_again_loads_no_new_member() {
    let (_dir, workspace_root) = private_workspace();
    let state = build_state();
    let event_bus = Arc::new(EventBus::new(EventBusCaps::default()));
    let target = || Some(IndexTargetDir::new(workspace_root.clone()));
    index_workspace(&state, &event_bus, target(), true).await;
    let loaded = state.system.loaded_workspace_member_roots_for_test().await;

    add_member(&workspace_root);

    index_workspace(&state, &event_bus, target(), false).await;
    let still_loaded = state.system.loaded_workspace_member_roots_for_test().await;
    assert_eq!(still_loaded, loaded);

    let edited = workspace_root.join("member_root/src/lib.rs");
    std::fs::write(&edited, "pub fn added_to_root() {}").expect("edit a loaded member");
    let (scan_tx, _scan_rx) = tokio::sync::oneshot::channel();
    scan_for_change_for_test(&state, &event_bus, scan_tx)
        .await
        .expect("scan");
    assert!(function_exists(&state.db, "added_to_root"));
}

/// Indexing a workspace again, as after an edit, does not change which crate is chosen.
#[tokio::test]
async fn indexing_the_workspace_again_keeps_the_choice() {
    let (_dir, workspace_root) = private_workspace();
    let state = build_state();
    let event_bus = Arc::new(EventBus::new(EventBusCaps::default()));
    let index = || {
        let target = IndexTargetDir::new(workspace_root.clone());
        index_workspace(&state, &event_bus, Some(target), true)
    };
    index().await;
    assert_eq!(state.system.crate_focus_for_test().await, None);

    for member in ["member_root", "nested/member_nested"] {
        let member = workspace_root.join(member);
        state.system.set_crate_focus_for_test(member.clone()).await;
        index().await;
        assert_eq!(state.system.crate_focus_for_test().await, Some(member));
    }
}

/// Indexing keeps a package's library and its binary, and a rescan refreshes files of either one.
#[tokio::test]
async fn rescan_refreshes_library_and_binary_files() {
    let package = tempfile::tempdir().expect("temp package");
    let package_root = std::fs::canonicalize(package.path()).expect("canonical package root");
    let src = package_root.join("src");
    std::fs::create_dir_all(&src).expect("create src");
    std::fs::write(
        package_root.join("Cargo.toml"),
        "[package]\nname = \"two_targets\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .expect("write manifest");
    let lib_file = src.join("lib.rs");
    let main_file = src.join("main.rs");
    std::fs::write(&lib_file, "pub fn lib_before() {}\n").expect("write lib");
    std::fs::write(&main_file, "fn main() {}\nfn bin_before() {}\n").expect("write main");

    let state = build_state();
    let event_bus = Arc::new(EventBus::new(EventBusCaps::default()));
    index_workspace(
        &state,
        &event_bus,
        Some(IndexTargetDir::new(package_root)),
        true,
    )
    .await;
    assert!(function_exists(&state.db, "lib_before"));
    assert!(function_exists(&state.db, "bin_before"));

    std::fs::write(&lib_file, "pub fn lib_after() {}\n").expect("change lib");
    std::fs::write(&main_file, "fn main() {}\nfn bin_after() {}\n").expect("change main");
    let (scan_tx, scan_rx) = tokio::sync::oneshot::channel();
    scan_paths_for_change_for_test(&state, &event_bus, vec![lib_file, main_file], scan_tx)
        .await
        .expect("targeted scan");
    let changed = scan_rx.await.expect("scan sender").expect("files changed");

    assert_eq!(changed.len(), 2);
    for (name, stored) in [
        ("lib_before", false),
        ("bin_before", false),
        ("lib_after", true),
        ("bin_after", true),
        ("main", true),
    ] {
        assert_eq!(function_exists(&state.db, name), stored, "{name}");
    }
}

/// A test that can no longer be read costs only its own items, and the user is told.
#[tokio::test]
async fn a_broken_test_is_left_out_with_a_message() {
    let package = tempfile::tempdir().expect("temp package");
    let package_root = std::fs::canonicalize(package.path()).expect("canonical package root");
    std::fs::create_dir_all(package_root.join("src")).expect("create src");
    std::fs::create_dir_all(package_root.join("tests")).expect("create tests");
    std::fs::write(
        package_root.join("Cargo.toml"),
        "[package]\nname = \"with_tests\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .expect("write manifest");
    let lib_file = package_root.join("src/lib.rs");
    let test_file = package_root.join("tests/checks.rs");
    std::fs::write(&lib_file, "pub fn lib_before() {}\n").expect("write lib");
    std::fs::write(&test_file, "fn check() {}\n").expect("write test");

    let state = build_state();
    let event_bus = Arc::new(EventBus::new(EventBusCaps::default()));
    index_workspace(
        &state,
        &event_bus,
        Some(IndexTargetDir::new(package_root)),
        true,
    )
    .await;
    assert!(function_exists(&state.db, "check"));

    let mut events = event_bus.subscribe(tui::event_bus::EventPriority::Background);
    std::fs::write(&lib_file, "pub fn lib_after() {}\n").expect("change lib");
    std::fs::write(&test_file, "fn check( {}\n").expect("break test");
    let (scan_tx, scan_rx) = tokio::sync::oneshot::channel();
    scan_paths_for_change_for_test(&state, &event_bus, vec![lib_file, test_file], scan_tx)
        .await
        .expect("targeted scan");
    scan_rx.await.expect("scan sender").expect("files changed");

    assert!(function_exists(&state.db, "lib_after"));
    assert!(!function_exists(&state.db, "check"));
    let messages: Vec<_> = std::iter::from_fn(|| events.try_recv().ok())
        .filter_map(|event| match event {
            tui::AppEvent::Error(error) => Some(error.message),
            _ => None,
        })
        .collect();
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].contains("tests/checks.rs"), "{messages:?}");
}

/// A pass here proves workspace status surfaces manifest drift instead of
/// silently absorbing added or removed members.
#[tokio::test]
async fn workspace_status_reports_workspace_member_drift() {
    let (_dir, workspace_root) = private_workspace();
    let manifest_path = workspace_root.join("Cargo.toml");

    let state = build_state();
    let event_bus = Arc::new(EventBus::new(EventBusCaps::default()));

    index_workspace(
        &state,
        &event_bus,
        Some(IndexTargetDir::new(workspace_root.clone())),
        true,
    )
    .await;

    let manifest = std::fs::read_to_string(&manifest_path).expect("read workspace manifest");
    let changed = manifest.replace(
        "members = [\"member_root\", \"nested/member_nested\"]",
        "members = [\"member_root\"]",
    );
    std::fs::write(&manifest_path, changed).expect("write workspace manifest drift");

    workspace_status_for_test(&state, &event_bus)
        .await
        .expect("workspace status with drift");

    let chat = state.chat.read().await;
    let rendered = chat
        .messages
        .values()
        .map(|msg| msg.content.clone())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        rendered.contains("Drift: removed workspace members require re-index"),
        "workspace status output should surface member drift: {rendered}"
    );
    assert!(
        rendered.contains("nested/member_nested"),
        "workspace status output should identify the drifted member: {rendered}"
    );
}

/// Writes the member list of the workspace, and a package for each member that has none.
fn set_members(root: &Path, members: &[&str]) {
    let manifest = format!(
        "[workspace]\nmembers = {members:?}\nresolver = \"2\"\n\n\
         [workspace.package]\nversion = \"0.2.0\"\nedition = \"2024\"\nlicense = \"MIT\"\n\n\
         [workspace.dependencies]\nws_fixture_root = {{ path = \"member_root\" }}\n"
    );
    std::fs::write(root.join("Cargo.toml"), manifest).expect("write workspace manifest");
    for member in members.iter().map(|member| root.join(member)) {
        if member.exists() {
            continue;
        }
        let name = member.file_name().unwrap().to_str().unwrap();
        std::fs::create_dir_all(member.join("src")).expect("folder of the new member");
        let package =
            format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
        std::fs::write(member.join("Cargo.toml"), package).expect("manifest of the new member");
        std::fs::write(member.join("src/lib.rs"), "pub fn added() {}\n").expect("new member");
    }
}

/// What `/workspace status` shows, and the error of `/workspace update` if it refuses.
async fn status_and_update(state: &Arc<AppState>, bus: &Arc<EventBus>) -> (String, Option<String>) {
    let before: Vec<_> = state.chat.read().await.messages.keys().copied().collect();
    workspace_status_for_test(state, bus).await.expect("status");
    let chat = state.chat.read().await;
    let new = chat.messages.iter().filter(|(id, _)| !before.contains(id));
    let status = new.map(|(_, message)| message.content.clone()).collect();
    drop(chat);
    let update = workspace_update_for_test(state, bus).await;
    (status, update.err().map(|error| error.to_string()))
}

async fn indexed(root: &Path) -> (Arc<AppState>, Arc<EventBus>) {
    let (state, bus) = (
        build_state(),
        Arc::new(EventBus::new(EventBusCaps::default())),
    );
    index_workspace(
        &state,
        &bus,
        Some(IndexTargetDir::new(root.to_path_buf())),
        true,
    )
    .await;
    (state, bus)
}

const KEPT: &str = "member_root";
const OTHER: &str = "nested/member_nested";

#[tokio::test]
async fn a_member_added_to_a_workspace_of_one_is_shown() {
    let (_dir, root) = private_workspace();
    set_members(&root, &[KEPT]);
    let (state, bus) = indexed(&root).await;
    set_members(&root, &[KEPT, "lamp"]);
    let (status, refused) = status_and_update(&state, &bus).await;
    assert!(
        status.contains(&format!("- added {}", root.join("lamp").display())),
        "{status}"
    );
    assert!(refused.is_some_and(|error| error.contains("added: 1")));
}

/// A second checkout of the open workspace has crates of the same names, so it is refused. The first one stays as it was.
#[tokio::test]
async fn a_workspace_that_cannot_be_stored_leaves_the_open_one() {
    let _config_lock = crate::workspace_registry_env_lock().lock().await;
    let config = tempfile::tempdir().expect("temp config");
    let _guard = XdgConfigHomeGuard::set_to(config.path());
    let (_dir, root) = private_workspace();
    let (state, bus) = indexed(&root).await;
    let (_other_dir, other_root) = private_workspace();
    // Stored before the member that is refused.
    set_members(&other_root, &["a_lamp", KEPT, OTHER]);

    let target = Some(IndexTargetDir::new(other_root.clone()));
    index_workspace(&state, &bus, target, true).await;

    let failure = state
        .with_system_read(|sys| sys.last_parse_failure().cloned())
        .await;
    let failure = failure.expect("a refusal").message;
    assert!(failure.contains("already loaded from"), "{failure}");
    let workspaces = "?[root_path] := *workspace_metadata { root_path @ 'NOW' }";
    let workspaces = state.db.raw_query(workspaces).expect("workspaces").rows;
    assert_eq!(workspaces, [[DataValue::from(root.display().to_string())]]);
    let crates = state.db.list_crate_context_rows().expect("crates");
    assert_eq!(crates.len(), 2, "{crates:?}");
    let other = root.join(OTHER).display().to_string();
    workspace_remove_for_test(&state, &bus, other)
        .await
        .expect("the open workspace can be worked with");
}

/// `/workspace rm` leaves one member of two loaded, then a third is added.
#[tokio::test]
async fn a_member_added_beside_an_unloaded_one_is_shown() {
    let _config_lock = crate::workspace_registry_env_lock().lock().await;
    let config = tempfile::tempdir().expect("temp config");
    let _guard = XdgConfigHomeGuard::set_to(config.path());
    let (_dir, root) = private_workspace();
    let (state, bus) = indexed(&root).await;
    let other = root.join(OTHER).display().to_string();
    workspace_remove_for_test(&state, &bus, other)
        .await
        .expect("unload a member");
    set_members(&root, &[KEPT, OTHER, "lamp"]);
    let (status, refused) = status_and_update(&state, &bus).await;
    assert!(
        status.contains(&format!("- added {}", root.join("lamp").display())),
        "{status}"
    );
    assert!(status.contains(&unloaded_line(&root)), "{status}");
    let refused = refused.expect("a refusal");
    assert!(refused.contains("added: 1"), "{refused}");
    assert!(refused.contains(&unloaded_reason(&root)), "{refused}");
}

/// How the status names the member `OTHER` after `/workspace rm`.
fn unloaded_line(root: &Path) -> String {
    format!("- unloaded {}", root.join(OTHER).display())
}

/// Why the update is refused then.
fn unloaded_reason(root: &Path) -> String {
    let member = root.join(OTHER);
    format!("unloaded, not added: {}.", member.display())
}

/// Neither with one of two members loaded nor with two of three is an edit read.
#[tokio::test]
async fn an_update_is_refused_beside_an_unloaded_member() {
    let _config_lock = crate::workspace_registry_env_lock().lock().await;
    let config = tempfile::tempdir().expect("temp config");
    let _guard = XdgConfigHomeGuard::set_to(config.path());
    for members in [&[KEPT, OTHER][..], &[KEPT, OTHER, "lamp"]] {
        let (_dir, root) = private_workspace();
        set_members(&root, members);
        let (state, bus) = indexed(&root).await;
        let other = root.join(OTHER).display().to_string();
        workspace_remove_for_test(&state, &bus, other)
            .await
            .expect("unload a member");
        std::fs::write(root.join(KEPT).join("src/lib.rs"), "pub fn edited() {}\n").expect("edit");
        let (status, refused) = status_and_update(&state, &bus).await;
        assert!(status.contains(&unloaded_line(&root)), "{status}");
        assert!(!status.contains("- added"), "{status}");
        let refused = refused.expect("a refusal");
        assert!(refused.contains(&unloaded_reason(&root)), "{refused}");
        assert!(!refused.contains("drift"), "{refused}");
        assert!(!function_exists(&state.db, "edited"));

        // A member that really was added is told apart from it.
        set_members(&root, &[members, &["torch"]].concat());
        let (status, refused) = status_and_update(&state, &bus).await;
        let torch = format!("- added {}", root.join("torch").display());
        assert!(status.contains(&torch), "{status}");
        assert!(status.contains(&unloaded_line(&root)), "{status}");
        assert!(refused.is_some_and(|error| error.contains("added: 1")));
    }
}

/// The manifest is compared also if the row with the lists of members is missing.
#[tokio::test]
async fn several_members_without_a_row_are_compared_with_the_manifest() {
    let (_dir, root) = private_workspace();
    let (state, bus) = indexed(&root).await;
    let retracted = "?[id, namespace, root_path, resolver, members, exclude, package_version, left_out, at] :=
        *workspace_metadata { id, namespace, root_path, resolver, members, exclude, package_version, left_out @ 'NOW' },
        at = 'RETRACT'
        :put workspace_metadata { id, at => namespace, root_path, resolver, members, exclude, package_version, left_out }";
    state.db.raw_query_mut(retracted).expect("retracted");
    set_members(&root, &[KEPT, OTHER, "lamp"]);
    let (_, refused) = status_and_update(&state, &bus).await;
    assert!(refused.is_some_and(|error| error.contains("added: 1")));
}

/// The update takes the list of loaded members from the manifest, also those that were unloaded.
#[tokio::test]
#[ignore = "waits for the owner: F124"]
async fn an_update_does_not_list_an_unloaded_member() {
    let _config_lock = crate::workspace_registry_env_lock().lock().await;
    let config = tempfile::tempdir().expect("temp config");
    let _guard = XdgConfigHomeGuard::set_to(config.path());
    let (_dir, root) = private_workspace();
    let (state, bus) = indexed(&root).await;
    let other = root.join(OTHER).display().to_string();
    workspace_remove_for_test(&state, &bus, other)
        .await
        .expect("unload a member");
    std::fs::write(root.join(KEPT).join("src/lib.rs"), "pub fn edited() {}\n").expect("edit");
    let (_, refused) = status_and_update(&state, &bus).await;
    assert_eq!(refused, None);
    let loaded = state.system.loaded_workspace_member_roots_for_test().await;
    assert_eq!(loaded, [root.join(KEPT)]);
}

/// Two of three members stay loaded. That is no change of the manifest, so an edit is read as with all three.
#[tokio::test]
#[ignore = "waits for the owner: F124"]
async fn an_update_works_beside_an_unloaded_member() {
    let _config_lock = crate::workspace_registry_env_lock().lock().await;
    let config = tempfile::tempdir().expect("temp config");
    let _guard = XdgConfigHomeGuard::set_to(config.path());
    let (_dir, root) = private_workspace();
    set_members(&root, &[KEPT, OTHER, "lamp"]);
    let (state, bus) = indexed(&root).await;
    let other = root.join(OTHER).display().to_string();
    workspace_remove_for_test(&state, &bus, other)
        .await
        .expect("unload a member");
    std::fs::write(root.join(KEPT).join("src/lib.rs"), "pub fn edited() {}\n").expect("edit");
    let (status, refused) = status_and_update(&state, &bus).await;
    assert!(!status.contains("Workspace member drift"), "{status}");
    assert_eq!(refused, None);

    let mut loaded = state.system.loaded_workspace_member_roots_for_test().await;
    loaded.sort();
    assert_eq!(loaded, [root.join("lamp"), root.join(KEPT)]);
    let stored = state.db.list_crate_context_rows().expect("crates");
    let stored: BTreeSet<_> = stored.iter().map(|row| root.join(&row.root_path)).collect();
    assert_eq!(stored, loaded.into_iter().collect());
    let edited = "?[name] := *function { name @ 'NOW' }, name = 'edited'";
    assert_eq!(state.db.raw_query(edited).expect("functions").rows.len(), 1);

    // What the manifest really changed is still refused.
    set_members(&root, &[KEPT, OTHER, "lamp", "torch"]);
    let (status, refused) = status_and_update(&state, &bus).await;
    let torch = format!("- added {}", root.join("torch").display());
    assert!(status.contains(&torch), "{status}");
    assert!(refused.is_some_and(|error| error.contains("added: 1")));
}
