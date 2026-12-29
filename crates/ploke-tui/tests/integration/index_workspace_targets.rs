use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::{Mutex as StdMutex, OnceLock};

use ploke_tui::app_state::IndexTargetDir;
use tokio::sync::{Mutex, RwLock};

use ploke_db::Database;
use ploke_embed::indexer::EmbeddingProcessor;
use ploke_embed::runtime::EmbeddingRuntime;
use ploke_io::IoManagerHandle;
use ploke_rag::TokenBudget;
use ploke_test_utils::workspace_root;
use ploke_tui as tui;
use tui::app_state::handlers::indexing::index_workspace;
use tui::app_state::scan_paths_for_change_for_test;
use tui::app_state::{AppState, ChatState, ConfigState, RuntimeConfig, SystemState};
use tui::chat_history::ChatHistory;
use tui::event_bus::{EventBus, EventBusCaps};
use tui::parser::{IndexTargetKind, resolve_index_target};

fn cwd_lock() -> &'static StdMutex<()> {
    static LOCK: OnceLock<StdMutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| StdMutex::new(()))
}

struct CwdGuard {
    prev: PathBuf,
}

impl CwdGuard {
    fn set_to(path: &Path) -> Self {
        let prev = std::env::current_dir().expect("current dir");
        std::env::set_current_dir(path).expect("set current dir");
        Self { prev }
    }
}

impl Drop for CwdGuard {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.prev);
    }
}

fn test_state() -> Arc<AppState> {
    let db = Arc::new(Database::init_with_schema().expect("init db"));
    let embedder = Arc::new(EmbeddingRuntime::from_shared_set(
        Arc::clone(&db.active_embedding_set),
        EmbeddingProcessor::new_mock(),
    ));
    Arc::new(AppState {
        chat: ChatState::new(ChatHistory::new()),
        config: ConfigState::new(RuntimeConfig::default()),
        system: SystemState::default(),
        indexing_state: RwLock::new(None),
        indexer_task: None,
        indexing_control: Arc::new(Mutex::new(None)),
        db,
        embedder,
        io_handle: IoManagerHandle::new(),
        proposals: RwLock::new(HashMap::new()),
        create_proposals: RwLock::new(HashMap::new()),
        rag: None,
        budget: TokenBudget::default(),
    })
}

#[tokio::test]
async fn index_workspace_resolves_ancestor_workspace_from_nested_path() {
    let state = test_state();
    let event_bus = Arc::new(EventBus::new(EventBusCaps::default()));
    let fixture_workspace_root = workspace_root().join("tests/fixture_workspace/ws_fixture_01");
    let nested_src = fixture_workspace_root.join("nested/member_nested/src");

    index_workspace(
        &state,
        &event_bus,
        Some(IndexTargetDir::new(nested_src.clone())),
        true,
    )
    .await;

    let nested_failure = state
        .with_system_read(|sys| sys.last_parse_failure().cloned())
        .await;
    assert!(
        nested_failure.is_none(),
        "unexpected parse failure: {:?}",
        nested_failure
    );

    assert_eq!(
        state.system.loaded_workspace_root_for_test().await,
        Some(fixture_workspace_root.clone())
    );
    assert_eq!(
        state.system.loaded_workspace_member_roots_for_test().await,
        vec![
            fixture_workspace_root.join("member_root"),
            fixture_workspace_root.join("nested/member_nested"),
        ]
    );

    let policy_roots = state
        .with_system_read(|sys| {
            sys.derive_path_policy(&[])
                .expect("path policy after workspace index")
                .roots
        })
        .await;
    assert_eq!(
        policy_roots,
        vec![
            fixture_workspace_root.clone(),
            fixture_workspace_root.join("member_root"),
            fixture_workspace_root.join("nested/member_nested"),
        ]
    );
}

#[tokio::test]
async fn index_workspace_failure_keeps_previous_loaded_workspace_state() {
    let state = test_state();
    let event_bus = Arc::new(EventBus::new(EventBusCaps::default()));
    let existing_root = workspace_root().join("tests/fixture_crates/fixture_nodes");
    let existing_members = vec![existing_root.clone()];
    let missing_target = tempfile::tempdir()
        .expect("tempdir")
        .path()
        .join("not_a_cargo_target");
    std::fs::create_dir_all(&missing_target).expect("create missing target dir");

    state
        .with_system_txn(|txn| {
            txn.set_loaded_workspace(
                existing_root.clone(),
                existing_members.clone(),
                Some(existing_root.clone()),
            );
        })
        .await;

    index_workspace(
        &state,
        &event_bus,
        Some(IndexTargetDir::new(missing_target.clone())),
        true,
    )
    .await;

    assert_eq!(
        state.system.loaded_workspace_root_for_test().await,
        Some(existing_root.clone())
    );
    assert_eq!(
        state.system.loaded_workspace_member_roots_for_test().await,
        existing_members
    );

    let last_failure = state
        .with_system_read(|sys| sys.last_parse_failure().cloned())
        .await
        .expect("parse failure recorded");
    assert!(
        last_failure
            .message
            .contains("No crate root or workspace root was found")
    );
}

#[test]
fn resolve_index_target_relative_fixture_path_fails_from_ploke_tui_crate_dir() {
    let _lock = cwd_lock().lock().unwrap_or_else(|e| e.into_inner());
    let repo_root = workspace_root();
    let _guard = CwdGuard::set_to(&repo_root.join("crates/ploke-tui"));

    let pwd = std::env::current_dir().unwrap();
    let err = resolve_index_target(
        Some(PathBuf::from("tests/fixture_crates/fixture_update_embed")),
        &pwd,
    )
    .expect_err("relative path should fail from crate dir");

    let msg = err.to_string();
    assert!(
        msg.contains("Failed to normalize target path"),
        "unexpected error: {msg}"
    );
    assert!(
        msg.contains("crates/ploke-tui/tests/fixture_crates/fixture_update_embed"),
        "error should show the mis-resolved path: {msg}"
    );
}

#[test]
fn resolve_index_target_absolute_fixture_path_succeeds_from_ploke_tui_crate_dir() {
    let _lock = cwd_lock().lock().unwrap_or_else(|e| e.into_inner());
    let repo_root = workspace_root();
    let _guard = CwdGuard::set_to(&repo_root.join("crates/ploke-tui"));
    let fixture_root = repo_root.join("tests/fixture_crates/fixture_update_embed");

    let pwd = std::env::current_dir().unwrap();
    let resolved =
        resolve_index_target(Some(fixture_root.clone()), &pwd).expect("absolute path resolves");

    assert_eq!(resolved.kind, IndexTargetKind::Crate);
    assert_eq!(resolved.requested_path, fixture_root);
    assert_eq!(resolved.focused_root, resolved.workspace_root);
    assert_eq!(resolved.member_roots, vec![resolved.focused_root.clone()]);
}

/// Regression witness for the `test_update_embed` failure mode.
///
/// Before the fix, `index_workspace(...)` re-resolved this repo-relative target
/// from process cwd and emitted an early `AppEvent::Error` for the wrong
/// normalized path under `crates/ploke-tui/tests/...`.
///
/// A pass here proves the handler now prefers already-loaded app-state
/// authority when the relative target string names the currently loaded crate.
#[tokio::test]
async fn index_workspace_anchors_repo_relative_target_to_loaded_state_when_cwd_differs() {
    let _lock = cwd_lock().lock().unwrap_or_else(|e| e.into_inner());
    let repo_root = workspace_root();
    let _guard = CwdGuard::set_to(&repo_root.join("crates/ploke-tui"));

    let state = test_state();
    let event_bus = Arc::new(EventBus::new(EventBusCaps::default()));
    let fixture_root = repo_root.join("tests/fixture_crates/fixture_update_embed");
    state
        .with_system_txn(|txn| {
            txn.set_focus_from_root(fixture_root.clone());
        })
        .await;

    index_workspace(
        &state,
        &event_bus,
        Some(IndexTargetDir::new(PathBuf::from(
            "tests/fixture_crates/fixture_update_embed",
        ))),
        false,
    )
    .await;

    let failure = state
        .with_system_read(|sys| sys.last_parse_failure().cloned())
        .await;
    assert!(
        failure.is_none(),
        "unexpected parse failure after relative target anchoring: {:?}",
        failure
    );
    assert_eq!(
        state.system.loaded_workspace_root_for_test().await,
        Some(fixture_root)
    );
}

/// The manifest of the package has a `[workspace]` section that does not list the package.
#[tokio::test]
async fn package_in_the_manifest_of_its_workspace_is_indexed_and_rescanned() {
    let state = test_state();
    let event_bus = Arc::new(EventBus::new(EventBusCaps::default()));
    let folder = tempfile::tempdir().expect("tempdir");
    let root = folder.path().canonicalize().expect("canonical root");
    let write = |file: &str, text: &str| {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().expect("folder")).expect("create folder");
        std::fs::write(path, text).expect("write file");
    };
    let package = |name: &str| format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n");
    write(
        "Cargo.toml",
        &(package("outer") + "[dependencies]\ninner = { path = \"inner\" }\n[workspace]\n"),
    );
    write("src/lib.rs", "pub fn outer_first() {}\n");
    write("inner/Cargo.toml", &package("inner"));
    write("inner/src/lib.rs", "pub fn inner_first() {}\n");
    let functions = || {
        let rows = state.db.raw_query("?[name] := *function { name @ 'NOW' }");
        let rows = rows.expect("function names").rows.into_iter();
        rows.map(|row| row[0].get_str().expect("a name").to_string())
            .collect::<Vec<_>>()
    };

    let target = Some(IndexTargetDir::new(root.clone()));
    index_workspace(&state, &event_bus, target, true).await;

    assert_eq!(
        state.system.loaded_workspace_member_roots_for_test().await,
        vec![root.clone(), root.join("inner")]
    );
    assert_eq!(functions(), ["inner_first", "outer_first"]);

    write("src/lib.rs", "pub fn outer_second() {}\n");
    write("inner/src/lib.rs", "pub fn inner_second() {}\n");
    let changed = vec![root.join("src/lib.rs"), root.join("inner/src/lib.rs")];
    let (tx, _rx) = tokio::sync::oneshot::channel();
    scan_paths_for_change_for_test(&state, &event_bus, changed, tx)
        .await
        .expect("rescan both packages");

    assert_eq!(functions(), ["inner_second", "outer_second"]);
}
