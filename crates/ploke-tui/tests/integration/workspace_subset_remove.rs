use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::{Mutex as StdMutex, OnceLock};

use cozo::DataValue;
use ploke_core::WorkspaceInfo;
use ploke_db::Database;
use ploke_db::multi_embedding::db_ext::EmbeddingExt;
use ploke_db::multi_embedding::hnsw_ext::HnswExt;
use ploke_embed::indexer::EmbeddingProcessor;
use ploke_embed::runtime::EmbeddingRuntime;
use ploke_io::IoManagerHandle;
use ploke_rag::TokenBudget;
use ploke_test_utils::fixture_dbs::WS_FIXTURE_01_CANONICAL;
use ploke_test_utils::{
    PLOKE_DB_SNAPSHOT_FIXTURE_DIR_ENV, fresh_backup_fixture_db, workspace_root,
};
use ploke_tui as tui;
use ploke_tui::app_state::IndexTargetDir;
use tokio::sync::{Mutex, RwLock};

use tui::app_state::handlers::indexing::index_workspace;
use tui::app_state::{
    AppState, ChatState, ConfigState, RuntimeConfig, SystemState, load_workspace_crates_for_test,
    workspace_remove_for_test,
};
use tui::chat_history::ChatHistory;
use tui::event_bus::{EventBus, EventBusCaps};
use tui::user_config::{
    PLOKE_WORKSPACE_REGISTRY_PATH_ENV, WorkspaceRegistry, WorkspaceRegistryEntry,
};

fn fixture_lock() -> &'static StdMutex<()> {
    static LOCK: OnceLock<StdMutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| StdMutex::new(()))
}

struct XdgConfigHomeGuard {
    old_xdg: Option<String>,
    old_snapshot_fixture_dir: Option<String>,
    old_registry_path: Option<String>,
}

impl XdgConfigHomeGuard {
    fn set_to(path: &Path) -> Self {
        let old_xdg = std::env::var("XDG_CONFIG_HOME").ok();
        let old_snapshot_fixture_dir = std::env::var(PLOKE_DB_SNAPSHOT_FIXTURE_DIR_ENV).ok();
        let old_registry_path = std::env::var(PLOKE_WORKSPACE_REGISTRY_PATH_ENV).ok();
        let snapshot_fixture_dir = path.join("ploke").join("db_snapshot_fixtures");
        unsafe {
            std::env::set_var(PLOKE_DB_SNAPSHOT_FIXTURE_DIR_ENV, snapshot_fixture_dir);
            std::env::set_var("XDG_CONFIG_HOME", path);
            std::env::remove_var(PLOKE_WORKSPACE_REGISTRY_PATH_ENV);
        }
        Self {
            old_xdg,
            old_snapshot_fixture_dir,
            old_registry_path,
        }
    }
}

impl Drop for XdgConfigHomeGuard {
    fn drop(&mut self) {
        if let Some(old_registry_path) = self.old_registry_path.take() {
            unsafe {
                std::env::set_var(PLOKE_WORKSPACE_REGISTRY_PATH_ENV, old_registry_path);
            }
        } else {
            unsafe {
                std::env::remove_var(PLOKE_WORKSPACE_REGISTRY_PATH_ENV);
            }
        }
        if let Some(old_xdg) = self.old_xdg.take() {
            unsafe {
                std::env::set_var("XDG_CONFIG_HOME", old_xdg);
            }
        } else {
            unsafe {
                std::env::remove_var("XDG_CONFIG_HOME");
            }
        }
        if let Some(old_snapshot_fixture_dir) = self.old_snapshot_fixture_dir.take() {
            unsafe {
                std::env::set_var(PLOKE_DB_SNAPSHOT_FIXTURE_DIR_ENV, old_snapshot_fixture_dir);
            }
        } else {
            unsafe {
                std::env::remove_var(PLOKE_DB_SNAPSHOT_FIXTURE_DIR_ENV);
            }
        }
    }
}

fn build_state() -> Arc<AppState> {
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

fn write_workspace_registry_entry(
    snapshot_file: &Path,
    workspace_root: &Path,
    member_roots: Vec<std::path::PathBuf>,
    focused_root: Option<std::path::PathBuf>,
) {
    let workspace = WorkspaceInfo::from_root_path(workspace_root.to_path_buf());
    let registry = WorkspaceRegistry {
        version: 1,
        entries: vec![WorkspaceRegistryEntry {
            workspace_id: workspace.id.uuid().to_string(),
            workspace_name: workspace.name,
            workspace_root: workspace_root.to_path_buf(),
            snapshot_file: snapshot_file.to_path_buf(),
            focused_root,
            member_roots,
            active_embedding_set_rel: None,
        }],
    };
    registry
        .save_to_path(&WorkspaceRegistry::default_registry_path())
        .expect("save workspace registry");
}

fn write_current_schema_workspace_snapshot(snapshot_file: &Path) {
    if let Some(parent) = snapshot_file.parent() {
        std::fs::create_dir_all(parent).expect("create snapshot dir");
    }
    if snapshot_file.exists() {
        std::fs::remove_file(snapshot_file).expect("remove stale workspace snapshot");
    }
    let db = fresh_backup_fixture_db(&WS_FIXTURE_01_CANONICAL)
        .expect("load canonical workspace fixture");
    db.write_backup_to_path(snapshot_file)
        .expect("write current-schema workspace snapshot");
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

/// A pass here proves the first TUI/runtime subset remove flow reuses the
/// namespace-scoped DB primitive and republishes one coherent post-mutation
/// workspace state: surviving membership, valid focus, narrowed path roots,
/// invalidated search readiness, and rewritten registry/snapshot metadata.
#[tokio::test]
async fn workspace_remove_updates_runtime_membership_focus_and_snapshot_metadata() {
    let _fixture_lock = fixture_lock().lock().unwrap_or_else(|e| e.into_inner());
    let _config_lock = crate::workspace_registry_env_lock().lock().await;
    let xdg_dir = tempfile::tempdir().expect("temp xdg dir");
    let _xdg_guard = XdgConfigHomeGuard::set_to(xdg_dir.path());

    let repo_root = workspace_root();
    let workspace_root = repo_root.join("tests/fixture_workspace/ws_fixture_01");
    let member_root = workspace_root.join("member_root");
    let nested_root = workspace_root.join("nested/member_nested");

    let state = build_state();
    let event_bus = Arc::new(EventBus::new(EventBusCaps::default()));

    index_workspace(
        &state,
        &event_bus,
        Some(IndexTargetDir::new(workspace_root.clone())),
        true,
    )
    .await;

    state
        .with_system_txn(|txn| {
            txn.set_loaded_workspace(
                workspace_root.clone(),
                vec![member_root.clone(), nested_root.clone()],
                Some(member_root.clone()),
            );
        })
        .await;

    let active_set = state
        .db
        .with_active_set(|set| set.clone())
        .expect("active embedding set");
    state
        .db
        .setup_multi_embedding()
        .expect("setup multi embedding");
    let nested_value_id = function_node_id(&state.db, "nested_value");
    let dims = state.embedder.dimensions().expect("mock embedder dims");
    state
        .db
        .update_embeddings_batch(vec![(nested_value_id, vec![0.25; dims])])
        .expect("seed embedding");
    state
        .db
        .create_embedding_index(&active_set)
        .expect("create hnsw");
    assert!(
        state
            .db
            .is_hnsw_index_registered(&active_set)
            .expect("hnsw state"),
        "test setup should start with an active HNSW registration"
    );

    workspace_remove_for_test(&state, &event_bus, member_root.display().to_string())
        .await
        .expect("workspace remove should succeed");

    assert_eq!(
        state.system.loaded_workspace_member_roots_for_test().await,
        vec![nested_root.clone()]
    );
    assert!(
        state
            .system
            .loaded_workspace_member_roots_for_test()
            .await
            .contains(&nested_root),
        "nested_root should be in loaded crates after removal"
    );
    assert_eq!(
        state.system.loaded_workspace_root_for_test().await,
        Some(workspace_root.clone())
    );
    assert_eq!(
        state
            .with_system_read(|sys| {
                sys.derive_path_policy(&[])
                    .expect("path policy after remove")
                    .roots
            })
            .await,
        vec![workspace_root.clone(), nested_root.clone()]
    );
    assert!(
        !state
            .db
            .is_hnsw_index_registered(&active_set)
            .expect("post-remove hnsw state"),
        "workspace remove should leave search availability explicitly invalidated"
    );

    let context_rows = state
        .db
        .list_crate_context_rows()
        .expect("crate_context rows");
    assert_eq!(context_rows.len(), 1);
    assert_eq!(context_rows[0].root_path, nested_root.display().to_string());

    let registry = WorkspaceRegistry::load_from_path(&WorkspaceRegistry::default_registry_path())
        .expect("load workspace registry");
    let entry = registry.entries.first().expect("workspace registry entry");
    assert_eq!(entry.workspace_root, workspace_root);
    assert_eq!(entry.member_roots, vec![nested_root.clone()]);
    assert_eq!(entry.focused_root, Some(nested_root.clone()));
    assert!(
        entry.snapshot_file.exists(),
        "subset remove should rewrite the current workspace snapshot"
    );

    let snapshot_db = Database::init_with_schema().expect("staging snapshot db");
    snapshot_db
        .import_backup_with_embeddings(&entry.snapshot_file)
        .expect("import rewritten workspace snapshot");
    let workspace_rows = snapshot_db
        .raw_query(
            r#"?[members] := *workspace_metadata { id, namespace, root_path, resolver, members, exclude, package_version @ 'NOW' }"#,
        )
        .expect("workspace metadata query");
    let members = match workspace_rows
        .rows
        .first()
        .and_then(|row| row.first())
        .expect("workspace metadata row present")
    {
        DataValue::List(values) => values
            .iter()
            .map(|value| {
                value
                    .get_str()
                    .expect("workspace member path should be string")
                    .to_string()
            })
            .collect::<Vec<_>>(),
        other => panic!("expected workspace_metadata.members list, got {other:?}"),
    };
    assert_eq!(members, vec![nested_root.display().to_string()]);

    let chat = state.chat.read().await;
    let rendered = chat
        .messages
        .values()
        .map(|msg| msg.content.clone())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        rendered.contains("invalidated active search state"),
        "subset remove should report search invalidation explicitly: {rendered}"
    );
}

/// A pass here proves the first TUI/runtime subset import flow loads one crate
/// from a registered workspace snapshot through the namespace-scoped DB
/// primitive, restores authoritative loaded membership, preserves a still-valid
/// focus, rewrites snapshot metadata, and explicitly invalidates search state.
#[tokio::test]
async fn workspace_load_crates_restores_removed_member_and_snapshot_metadata() {
    let _fixture_lock = fixture_lock().lock().unwrap_or_else(|e| e.into_inner());
    let _config_lock = crate::workspace_registry_env_lock().lock().await;
    let xdg_dir = tempfile::tempdir().expect("temp xdg dir");
    let _xdg_guard = XdgConfigHomeGuard::set_to(xdg_dir.path());

    let repo_root = workspace_root();
    let workspace_root = repo_root.join("tests/fixture_workspace/ws_fixture_01");
    let member_root = workspace_root.join("member_root");
    let nested_root = workspace_root.join("nested/member_nested");
    let registry_snapshot = xdg_dir
        .path()
        .join("ploke/data/ws_fixture_01_source.sqlite");
    write_current_schema_workspace_snapshot(&registry_snapshot);
    write_workspace_registry_entry(
        &registry_snapshot,
        &workspace_root,
        vec![member_root.clone(), nested_root.clone()],
        Some(member_root.clone()),
    );

    let state = build_state();
    let event_bus = Arc::new(EventBus::new(EventBusCaps::default()));

    index_workspace(
        &state,
        &event_bus,
        Some(IndexTargetDir::new(workspace_root.clone())),
        true,
    )
    .await;

    state
        .with_system_txn(|txn| {
            txn.set_loaded_workspace(
                workspace_root.clone(),
                vec![member_root.clone(), nested_root.clone()],
                Some(member_root.clone()),
            );
        })
        .await;

    let active_set = state
        .db
        .with_active_set(|set| set.clone())
        .expect("active embedding set");
    state
        .db
        .setup_multi_embedding()
        .expect("setup multi embedding");
    let nested_value_id = function_node_id(&state.db, "nested_value");
    let dims = state.embedder.dimensions().expect("mock embedder dims");
    state
        .db
        .update_embeddings_batch(vec![(nested_value_id, vec![0.25; dims])])
        .expect("seed embedding");
    state
        .db
        .create_embedding_index(&active_set)
        .expect("create hnsw");

    workspace_remove_for_test(&state, &event_bus, member_root.display().to_string())
        .await
        .expect("workspace remove should succeed");
    assert_eq!(
        state.with_system_read(|sys| sys.focused_crate_root()).await,
        Some(nested_root.clone()),
        "remove should move focus to the remaining loaded crate"
    );

    write_current_schema_workspace_snapshot(&registry_snapshot);
    write_workspace_registry_entry(
        &registry_snapshot,
        &workspace_root,
        vec![member_root.clone(), nested_root.clone()],
        Some(nested_root.clone()),
    );
    state
        .db
        .create_embedding_index(&active_set)
        .expect("recreate hnsw before import");
    assert!(
        state
            .db
            .is_hnsw_index_registered(&active_set)
            .expect("hnsw state"),
        "test setup should start import with an active HNSW registration"
    );

    let workspace_ref = WorkspaceInfo::from_root_path(workspace_root.clone()).name;
    load_workspace_crates_for_test(
        &state,
        &event_bus,
        workspace_ref,
        member_root.display().to_string(),
    )
    .await
    .expect("subset import should succeed");

    let loaded_roots = state.system.loaded_workspace_member_roots_for_test().await;
    assert_eq!(
        loaded_roots
            .iter()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>(),
        [member_root.clone(), nested_root.clone()]
            .into_iter()
            .collect()
    );
    assert!(
        loaded_roots.contains(&nested_root),
        "nested_root should remain loaded after subset import"
    );
    assert_eq!(
        state.system.loaded_workspace_root_for_test().await,
        Some(workspace_root.clone())
    );
    assert_eq!(
        state
            .with_system_read(|sys| {
                sys.derive_path_policy(&[])
                    .expect("path policy after import")
                    .roots
            })
            .await
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>(),
        [
            workspace_root.clone(),
            member_root.clone(),
            nested_root.clone(),
        ]
        .into_iter()
        .collect()
    );
    assert!(
        !state
            .db
            .is_hnsw_index_registered(&active_set)
            .expect("post-import hnsw state"),
        "subset import should explicitly invalidate active HNSW availability"
    );

    let context_roots = state
        .db
        .list_crate_context_rows()
        .expect("crate_context rows")
        .into_iter()
        .map(|row| row.root_path)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        context_roots,
        [
            member_root.display().to_string(),
            nested_root.display().to_string(),
        ]
        .into_iter()
        .collect()
    );

    let registry = WorkspaceRegistry::load_from_path(&WorkspaceRegistry::default_registry_path())
        .expect("load workspace registry");
    let entry = registry.entries.first().expect("workspace registry entry");
    assert_eq!(entry.workspace_root, workspace_root);
    assert_eq!(
        entry
            .member_roots
            .iter()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>(),
        [member_root.clone(), nested_root.clone()]
            .into_iter()
            .collect()
    );
    assert_eq!(entry.focused_root, Some(nested_root.clone()));
    assert!(
        entry.snapshot_file.exists(),
        "subset import should rewrite the current workspace snapshot"
    );

    let snapshot_db = Database::init_with_schema().expect("staging snapshot db");
    snapshot_db
        .import_backup_with_embeddings(&entry.snapshot_file)
        .expect("import rewritten workspace snapshot");
    let workspace_rows = snapshot_db
        .raw_query(
            r#"?[members] := *workspace_metadata { id, namespace, root_path, resolver, members, exclude, package_version @ 'NOW' }"#,
        )
        .expect("workspace metadata query");
    let members = match workspace_rows
        .rows
        .first()
        .and_then(|row| row.first())
        .expect("workspace metadata row present")
    {
        DataValue::List(values) => values
            .iter()
            .map(|value| {
                value
                    .get_str()
                    .expect("workspace member path should be string")
                    .to_string()
            })
            .collect::<std::collections::BTreeSet<_>>(),
        other => panic!("expected workspace_metadata.members list, got {other:?}"),
    };
    assert_eq!(
        members,
        [
            member_root.display().to_string(),
            nested_root.display().to_string(),
        ]
        .into_iter()
        .collect()
    );

    let chat = state.chat.read().await;
    let rendered = chat
        .messages
        .values()
        .map(|msg| msg.content.clone())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        rendered.contains("Loaded workspace crate"),
        "subset import should report a successful crate load: {rendered}"
    );
    assert!(
        rendered.contains("invalidated active search state"),
        "subset import should report search invalidation explicitly: {rendered}"
    );
}

/// A pass here proves subset import conflict validation surfaces before any
/// runtime membership/focus/IO-root mutation is published to the application
/// state when the requested crate is already loaded.
#[tokio::test]
async fn workspace_load_crates_conflict_preserves_runtime_state() {
    let _fixture_lock = fixture_lock().lock().unwrap_or_else(|e| e.into_inner());
    let _config_lock = crate::workspace_registry_env_lock().lock().await;
    let xdg_dir = tempfile::tempdir().expect("temp xdg dir");
    let _xdg_guard = XdgConfigHomeGuard::set_to(xdg_dir.path());

    let repo_root = workspace_root();
    let workspace_root = repo_root.join("tests/fixture_workspace/ws_fixture_01");
    let member_root = workspace_root.join("member_root");
    let nested_root = workspace_root.join("nested/member_nested");
    let registry_snapshot = xdg_dir
        .path()
        .join("ploke/data/ws_fixture_01_source.sqlite");
    write_current_schema_workspace_snapshot(&registry_snapshot);
    write_workspace_registry_entry(
        &registry_snapshot,
        &workspace_root,
        vec![member_root.clone(), nested_root.clone()],
        Some(member_root.clone()),
    );

    let state = build_state();
    let event_bus = Arc::new(EventBus::new(EventBusCaps::default()));

    index_workspace(
        &state,
        &event_bus,
        Some(IndexTargetDir::new(workspace_root.clone())),
        true,
    )
    .await;

    state
        .with_system_txn(|txn| {
            txn.set_loaded_workspace(
                workspace_root.clone(),
                vec![member_root.clone(), nested_root.clone()],
                Some(nested_root.clone()),
            );
        })
        .await;

    let active_set = state
        .db
        .with_active_set(|set| set.clone())
        .expect("active embedding set");
    state
        .db
        .setup_multi_embedding()
        .expect("setup multi embedding");
    let nested_value_id = function_node_id(&state.db, "nested_value");
    let dims = state.embedder.dimensions().expect("mock embedder dims");
    state
        .db
        .update_embeddings_batch(vec![(nested_value_id, vec![0.25; dims])])
        .expect("seed embedding");
    state
        .db
        .create_embedding_index(&active_set)
        .expect("create hnsw");

    let workspace_ref = WorkspaceInfo::from_root_path(workspace_root.clone()).name;
    let err = load_workspace_crates_for_test(
        &state,
        &event_bus,
        workspace_ref,
        member_root.display().to_string(),
    )
    .await
    .expect_err("loading an already loaded crate should fail explicitly");
    let err_text = err.to_string();
    assert!(
        err_text.contains("already loaded") || err_text.contains("duplicate"),
        "subset import conflict should be explicit: {err_text}"
    );

    let loaded = state.system.loaded_workspace_member_roots_for_test().await;
    assert_eq!(loaded, vec![member_root.clone(), nested_root.clone()]);
    assert!(
        loaded.contains(&nested_root),
        "nested_root should remain loaded after conflict"
    );
    assert_eq!(
        state
            .with_system_read(|sys| {
                sys.derive_path_policy(&[])
                    .expect("path policy after failed import")
                    .roots
            })
            .await,
        vec![
            workspace_root.clone(),
            member_root.clone(),
            nested_root.clone(),
        ]
    );
    assert!(
        state
            .db
            .is_hnsw_index_registered(&active_set)
            .expect("post-failure hnsw state"),
        "failed subset import should leave the previous search state intact"
    );
}
