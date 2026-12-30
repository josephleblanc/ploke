//! `/save db`, `/load workspace` and `/load crates`, sent as the app sends them, and what is asked after them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use cozo::DataValue;
use ploke_core::embeddings::{
    EmbeddingModelId, EmbeddingProviderSlug, EmbeddingSet, EmbeddingShape,
};
use ploke_core::{ArcStr, RetrievalScope};
use ploke_db::multi_embedding::hnsw_ext::HnswExt;
use ploke_db::observability::{ObservabilityStore, ToolCallReq, Validity};
use ploke_db::{Database, NodeType, search_similar, to_uuid};
use ploke_tui::app::commands::parser::LoadKind;
use ploke_tui::app_state::commands::{LoadCmd, WorkspaceCmd};
use ploke_tui::app_state::events::SystemEvent;
use ploke_tui::app_state::{StateCommand, scan_paths_for_change_for_test, state_manager};
use ploke_tui::chat_history::NavigationDirection;
use ploke_tui::tools::code_item_lookup::{CodeItemLookup, LookupParams};
use ploke_tui::tools::get_code_edges::{CodeItemEdges, EdgesParams};
use ploke_tui::tools::{Ctx, Tool};
use ploke_tui::user_config::{
    PLOKE_WORKSPACE_REGISTRY_PATH_ENV, WorkspaceRegistry, WorkspaceRegistryEntry,
};
use ploke_tui::{AppEvent, EventPriority};
use tokio::sync::{MutexGuard, mpsc};
use uuid::Uuid;

use super::rescan_equals_index::assert_same_rows;
use super::search_after_indexing::{Indexed, SHOP, SOURCE, shown};

const OTHER_SOURCE: &str = "pub struct Kettle;\npub fn lid() {}\nimpl Kettle { pub fn boil(&self) -> &'static str { \"samovar\" } }\n";

/// A registry of saved workspaces of its own, in place of the user's.
pub(super) struct Registry {
    pub(super) folder: tempfile::TempDir,
    before: Option<std::ffi::OsString>,
    _lock: MutexGuard<'static, ()>,
}

impl Registry {
    pub(super) async fn new() -> Self {
        let lock = crate::workspace_registry_env_lock().lock().await;
        let folder = tempfile::tempdir().expect("a folder for the registry");
        let before = std::env::var_os(PLOKE_WORKSPACE_REGISTRY_PATH_ENV);
        let path = folder.path().join("workspaces.toml");
        unsafe { std::env::set_var(PLOKE_WORKSPACE_REGISTRY_PATH_ENV, path) };
        Self {
            folder,
            before,
            _lock: lock,
        }
    }

    /// Saves the workspace as `/save db` does and gives its entry.
    pub(super) async fn save(&self, indexed: &Indexed) -> WorkspaceRegistryEntry {
        let seen = run(indexed, StateCommand::Workspace(WorkspaceCmd::SaveDb)).await;
        assert_eq!(seen.done, Some(true), "{}", seen.text);
        self.entry(indexed)
    }

    fn entry(&self, indexed: &Indexed) -> WorkspaceRegistryEntry {
        let path = self.folder.path().join("workspaces.toml");
        let registry = WorkspaceRegistry::load_from_path(&path).expect("the registry");
        let root = indexed.root();
        let found = registry.entries.into_iter();
        let mut found = found.filter(|entry| entry.workspace_root == root);
        found.next().expect("an entry for the workspace")
    }
}

impl Drop for Registry {
    fn drop(&mut self) {
        unsafe {
            match self.before.take() {
                Some(path) => std::env::set_var(PLOKE_WORKSPACE_REGISTRY_PATH_ENV, path),
                None => std::env::remove_var(PLOKE_WORKSPACE_REGISTRY_PATH_ENV),
            }
        }
    }
}

/// What a command showed: whether it reported success or failure, and every message.
pub(super) struct Seen {
    pub(super) done: Option<bool>,
    pub(super) text: String,
}

pub(super) async fn run(indexed: &Indexed, command: StateCommand) -> Seen {
    let known: BTreeSet<Uuid> = {
        let chat = indexed.state.chat.0.read().await;
        chat.messages.keys().copied().collect()
    };
    let mut events = indexed.event_bus.subscribe(EventPriority::Realtime);
    let mut errors = indexed.event_bus.subscribe(EventPriority::Background);
    let (commands, received) = mpsc::channel(1);
    let (context, _context) = mpsc::channel(1);
    commands.send(command).await.expect("a command");
    drop(commands);
    let bus = Arc::clone(&indexed.event_bus);
    state_manager(Arc::clone(&indexed.state), received, bus, context).await;

    let mut done = None;
    let mut text = String::new();
    while let Ok(event) = events.try_recv() {
        let (success, error) = match event {
            AppEvent::System(SystemEvent::LoadDb {
                is_success, error, ..
            }) => (is_success, error),
            AppEvent::System(SystemEvent::BackupDb {
                is_success, error, ..
            }) => (is_success, error),
            _ => continue,
        };
        assert_eq!(done.replace(success), None, "two results: {error:?}");
        text.extend(error.map(|error| format!("{error}\n")));
    }
    while let Ok(event) = errors.try_recv() {
        if let AppEvent::Error(error) = event {
            text.extend([error.message, "\n".to_string()]);
        }
    }
    let chat = indexed.state.chat.0.read().await;
    let added = chat.messages.iter().filter(|(id, _)| !known.contains(id));
    text.extend(added.map(|(_, message)| format!("{}\n", message.content)));
    Seen { done, text }
}

/// `/load workspace <name>`. The workspace that is open is refused by its name, so this takes the ID.
pub(super) async fn load(indexed: &Indexed, entry: &WorkspaceRegistryEntry) -> Seen {
    let command = LoadCmd {
        kind: LoadKind::Workspace,
        name: Some(entry.workspace_id.clone()),
        force: false,
    };
    run(indexed, StateCommand::Load(command)).await
}

pub(super) async fn load_crate(
    indexed: &Indexed,
    entry: &WorkspaceRegistryEntry,
    name: &str,
) -> Seen {
    let command = WorkspaceCmd::LoadWorkspaceCrates {
        workspace_ref: entry.workspace_id.clone(),
        crate_ref: name.to_string(),
    };
    run(indexed, StateCommand::Workspace(command)).await
}

/// Every row of every table, old ones too. `embedding_set` without its times, since each start of an
/// embedder writes the same row again.
fn tables(db: &Database) -> BTreeMap<String, BTreeSet<String>> {
    let names = db.relations_vec().expect("tables").into_iter();
    // A vector index has tables of its own, which follow from the embeddings and are in no file.
    let names = names.filter(|name| !name.contains(':') && !name.contains("_distinct"));
    let tables = db.export_relations(names).expect("rows");
    let show = |(name, table): (String, cozo::NamedRows)| {
        let times = name != "embedding_set";
        let rows = table.rows.into_iter().map(|row| {
            let cells = row.into_iter();
            let cells = cells.filter(|cell| times || !matches!(cell, DataValue::Validity(_)));
            format!("{:?}", cells.collect::<Vec<_>>())
        });
        (name, rows.collect())
    };
    tables.into_iter().map(show).collect()
}

async fn saved_tables(entry: &WorkspaceRegistryEntry) -> BTreeMap<String, BTreeSet<String>> {
    let saved = Database::create_new_backup_default(&entry.snapshot_file).await;
    let saved = saved.expect("the saved database");
    let mut names = saved.relations_vec().expect("tables").into_iter();
    let index = names.find(|name| name.contains("_distinct") || name.contains(':'));
    assert_eq!(index, None, "a vector index was saved");
    tables(&saved)
}

#[track_caller]
fn assert_same_tables(
    label: &str,
    found: &BTreeMap<String, BTreeSet<String>>,
    expected: &BTreeMap<String, BTreeSet<String>>,
) {
    assert!(!expected["function"].is_empty() || !expected["method"].is_empty());
    let (names, wanted): (Vec<_>, Vec<_>) = (found.keys().collect(), expected.keys().collect());
    assert_eq!(names, wanted, "{label}");
    for (name, rows) in expected {
        let lost: Vec<_> = rows.difference(&found[name]).collect();
        let more: Vec<_> = found[name].difference(rows).collect();
        assert!(
            lost.is_empty() && more.is_empty(),
            "{label}: `{name}` lacks {lost:#?}\nand has {more:#?}"
        );
    }
}

fn ctx(indexed: &Indexed) -> Ctx {
    Ctx {
        state: Arc::clone(&indexed.state),
        event_bus: Arc::clone(&indexed.event_bus),
        request_id: Uuid::new_v4(),
        parent_id: Uuid::new_v4(),
        call_id: ArcStr::from("load"),
    }
}

/// The code of a method, found by its path, and its neighbours.
async fn method(indexed: &Indexed, owner: &str, name: &str) -> Result<(String, String), String> {
    let file = indexed.source_file.display().to_string();
    let module = format!("crate::{owner}");
    let item = LookupParams {
        item_name: name.into(),
        file_path: file.as_str().into(),
        node_kind: "method".into(),
        module_path: module.as_str().into(),
    };
    let code = CodeItemLookup::execute(item, ctx(indexed)).await;
    let code = code.map_err(|error| error.to_string())?.content;
    let item = EdgesParams {
        item_name: name.into(),
        file_path: file.as_str().into(),
        node_kind: "method".into(),
        module_path: module.as_str().into(),
    };
    let edges = CodeItemEdges::execute(item, ctx(indexed)).await;
    Ok((code, edges.map_err(|error| error.to_string())?.content))
}

async fn words(indexed: &Indexed, word: &str) -> Vec<String> {
    let everywhere = RetrievalScope::LoadedWorkspace;
    indexed.keyword_hits(word, everywhere).await
}

/// The items that have a vector.
fn vectors(indexed: &Indexed) -> BTreeSet<String> {
    let db = &indexed.state.db;
    let set = db.with_active_set(|set| set.clone()).expect("a set");
    let script = format!("?[id] := *{} {{ node_id: id @ 'NOW' }}", set.rel_name);
    let found = db.raw_query(&script).expect("vectors").rows;
    found.iter().map(|row| format!("{row:?}")).collect()
}

/// Fails unless search by meaning finds every item that has a vector, by its code, and nothing else.
async fn assert_found_by_meaning(label: &str, indexed: &Indexed) {
    let db = &indexed.state.db;
    let set = db.with_active_set(|set| set.clone()).expect("a set");
    let script = format!(
        "?[id, vector] := *{} {{ node_id: id, vector @ 'NOW' }}",
        set.rel_name
    );
    let rows = db.raw_query(&script).expect("vectors").rows;
    assert!(!rows.is_empty(), "{label}: no vectors");
    let script = |ty: NodeType| format!("?[id] := *{} {{ id @ 'NOW' }}", ty.relation_str());
    let kinds = NodeType::primary_and_assoc_nodes().into_iter().map(script);
    let present: BTreeSet<_> = kinds
        .flat_map(|script| db.raw_query(&script).expect("items").rows)
        .map(|row| to_uuid(&row[0]).expect("an ID"))
        .collect();
    let ids: BTreeSet<_> = rows
        .iter()
        .map(|row| to_uuid(&row[0]).expect("an ID"))
        .collect();
    let mut found = BTreeSet::new();
    for row in &rows {
        let DataValue::Vec(cozo::Vector::F32(vector)) = &row[1] else {
            panic!("{label}: not a vector: {row:?}");
        };
        let vector = vector.to_vec();
        for kind in NodeType::primary_and_assoc_nodes() {
            let everywhere = RetrievalScope::LoadedWorkspace;
            let hits = search_similar(db, vector.clone(), 100, 200, everywhere, kind);
            found.extend(hits.expect("search").into_iter().map(|hit| hit.id));
        }
    }
    let expected: BTreeSet<_> = ids.intersection(&present).copied().collect();
    assert_eq!(
        ids.difference(&present).count(),
        0,
        "{label}: vectors without items"
    );
    assert_eq!(found, expected, "{label}");
}

/// How many names lead to an item of another package, and how many do not.
fn links(indexed: &Indexed) -> [usize; 2] {
    ["outside_link", "outside_gap"].map(|table| {
        let script = format!("?[source_id] := *{table} {{ source_id @ 'NOW' }}");
        let found = indexed.state.db.raw_query(&script);
        found.expect(table).rows.len()
    })
}

fn has_vector_index(indexed: &Indexed) -> bool {
    let db = &indexed.state.db;
    let set = db.with_active_set(|set| set.clone()).expect("a set");
    db.is_hnsw_index_registered(&set).expect("indices")
}

fn files(indexed: &Indexed) -> BTreeSet<PathBuf> {
    let files = indexed.state.db.get_crate_files("lamps").expect("files");
    files.into_iter().map(|file| file.file_path).collect()
}

/// Fails unless the answers are those of `saved`, which was indexed and never loaded.
async fn assert_answers(label: &str, loaded: &Indexed, saved: &Indexed, item: [&str; 3]) {
    let [owner, name, word] = item;
    let expected = method(saved, owner, name).await.expect("an indexed method");
    assert!(expected.0.contains(word), "{}", expected.0);
    let found = method(loaded, owner, name).await;
    assert_eq!(found.as_ref(), Ok(&expected), "{label}");
    assert_eq!(files(loaded), files(saved), "{label}");
    assert_eq!(files(loaded), BTreeSet::from([saved.source_file.clone()]));
    assert_eq!(words(loaded, word).await, [name], "{label}");
}

const GLOW: [&str; 3] = ["Lamp", "glow", "tungsten"];
const BOIL: [&str; 3] = ["Kettle", "boil", "samovar"];

#[tokio::test]
async fn a_loaded_workspace_answers_as_before_it_was_saved() {
    let registry = Registry::new().await;
    let saved = Indexed::new().await;
    // The first tool call creates tables that the schema of the code does not have.
    let call = ToolCallReq {
        request_id: Uuid::from_u128(1),
        call_id: ArcStr::from("call"),
        parent_id: Uuid::from_u128(2),
        model: "a model".to_string(),
        provider_slug: None,
        tool_name: ArcStr::from("read_file"),
        args_sha256: "00".to_string(),
        arguments_json: Some(r#"{"file": "lib.rs"}"#.to_string()),
        started_at: Validity {
            at: 1,
            is_valid: true,
        },
    };
    let db = &saved.state.db;
    db.record_tool_call_requested(call).expect("a tool call");
    let entry = registry.save(&saved).await;

    let loaded = saved.with_new_state();
    let seen = load(&loaded, &entry).await;

    assert_eq!(seen.done, Some(true), "{}", seen.text);
    let expected = saved_tables(&entry).await;
    assert_eq!(expected["tool_call"].len(), 1);
    assert_same_tables("loaded", &tables(&loaded.state.db), &expected);
    assert_answers("loaded", &loaded, &saved, GLOW).await;
}

#[tokio::test]
async fn saving_a_loaded_workspace_keeps_its_rows() {
    let registry = Registry::new().await;
    let saved = Indexed::new().await;
    let entry = registry.save(&saved).await;
    let before = saved_tables(&entry).await;

    let loaded = saved.with_new_state();
    load(&loaded, &entry).await;
    let mut after = saved_tables(&registry.save(&loaded).await).await;

    // A save notes the embedding model again.
    after.remove("active_embedding_set");
    let mut before = before;
    before.remove("active_embedding_set");
    assert_same_tables("saved again", &after, &before);
}

#[tokio::test]
async fn a_workspace_is_loaded_over_itself_and_over_another() {
    let registry = Registry::new().await;
    let lamps = Indexed::new().await;
    let kettles = Indexed::with_files(&[("lib.rs", OTHER_SOURCE)]).await;
    let [lamp_entry, kettle_entry] = [registry.save(&lamps).await, registry.save(&kettles).await];
    let user = lamps.with_new_state();

    for (label, entry, saved, item, gone) in [
        ("first", &lamp_entry, &lamps, GLOW, "samovar"),
        ("over itself", &lamp_entry, &lamps, GLOW, "samovar"),
        ("over another", &kettle_entry, &kettles, BOIL, "tungsten"),
        ("back again", &lamp_entry, &lamps, GLOW, "samovar"),
    ] {
        let seen = load(&user, entry).await;
        assert_eq!(seen.done, Some(true), "{label}: {}", seen.text);
        let expected = saved_tables(entry).await;
        assert_same_tables(label, &tables(&user.state.db), &expected);
        let asking = user.with_package_of(saved);
        assert_answers(label, &asking, saved, item).await;
        assert!(words(&asking, gone).await.is_empty(), "{label}: {gone}");
        assert!(has_vector_index(&user), "{label}: no vector index");
        assert_found_by_meaning(label, &user).await;
    }
}

#[tokio::test]
async fn an_edit_after_loading_is_found_by_a_rescan() {
    let registry = Registry::new().await;
    let saved = Indexed::new().await;
    let entry = registry.save(&saved).await;
    let loaded = saved.with_new_state();
    load(&loaded, &entry).await;

    std::fs::write(&saved.source_file, SOURCE.replace("tungsten", "neon")).expect("an edit");
    let (sender, changed) = tokio::sync::oneshot::channel();
    let paths = vec![saved.source_file.clone()];
    scan_paths_for_change_for_test(&loaded.state, &loaded.event_bus, paths, sender)
        .await
        .expect("a rescan");

    let changed = changed.await.expect("a result");
    assert_eq!(changed, Some(vec![saved.source_file.clone()]));
    let fresh = saved.with_new_state();
    fresh.index(true).await;
    assert_same_rows("rescan", &loaded.state.db, &fresh.state.db);
    let (code, _) = method(&loaded, "Lamp", "glow").await.expect("the method");
    assert!(code.contains("neon"), "{code}");
}

/// Saved databases that lack a table or have another data format, and one that the registry describes wrongly.
#[tokio::test]
async fn a_load_that_fails_changes_nothing() {
    let registry = Registry::new().await;
    let lamps = Indexed::new().await;
    let kettles = Indexed::with_files(&[("lib.rs", OTHER_SOURCE)]).await;
    let entry = registry.save(&kettles).await;
    registry.save(&lamps).await;
    let before = tables(&lamps.state.db);
    let whole = std::fs::read(&entry.snapshot_file).expect("the saved database");

    let other_format =
        "?[format, at] <- [[0, [0, true]]] :replace data_format { format: Int, at: Validity }";
    for (damage, reason) in [
        ("::remove method", "has no table 'method'"),
        ("::remove data_format", "has no data format"),
        (other_format, "has data format 0"),
    ] {
        std::fs::write(&entry.snapshot_file, &whole).expect("restored");
        let broken = Database::create_new_backup_default(&entry.snapshot_file).await;
        let broken = broken.expect("the saved database");
        broken.raw_query_mut(damage).expect(damage);
        std::fs::remove_file(&entry.snapshot_file).expect("removed");
        let saved = broken.write_backup_to_path(&entry.snapshot_file);
        saved.expect("saved");
        let damaged = std::fs::read(&entry.snapshot_file).expect("the damaged database");

        let seen = load(&lamps, &entry).await;
        assert_eq!(seen.done, Some(false), "{damage}: {}", seen.text);
        let one_crate = load_crate(&lamps, &entry, "lamps").await;
        for text in [seen.text, one_crate.text] {
            assert!(text.contains(reason), "{damage}: {text}");
            assert!(text.contains("Index the code again"), "{damage}: {text}");
        }
        let left = std::fs::read(&entry.snapshot_file).expect("the damaged database");
        assert!(left == damaged, "{damage}: the file was changed");
    }

    std::fs::write(&entry.snapshot_file, whole).expect("restored");
    let path = registry.folder.path().join("workspaces.toml");
    let mut described = WorkspaceRegistry::load_from_path(&path).expect("the registry");
    let mut wrong = entry.clone();
    wrong.active_embedding_set_rel = Some("other_set".to_string());
    described.upsert(wrong);
    described.save_to_path(&path).expect("the registry");
    let seen = load(&lamps, &entry).await;
    assert_eq!(seen.done, Some(false), "{}", seen.text);
    assert!(seen.text.contains("other_set"), "{}", seen.text);

    assert_same_tables("after all", &tables(&lamps.state.db), &before);
    let root = lamps.state.system.loaded_workspace_root_for_test().await;
    assert_eq!(root, Some(lamps.root()));
    assert_answers("after all", &lamps, &lamps, GLOW).await;
    assert_found_by_meaning("after all", &lamps).await;
}

#[tokio::test]
async fn a_save_that_fails_keeps_the_last_one() {
    let registry = Registry::new().await;
    let indexed = Indexed::new().await;
    let entry = registry.save(&indexed).await;
    let before = std::fs::read(&entry.snapshot_file).expect("the saved database");
    // The table that a save writes to has other columns.
    for script in [
        "::remove active_embedding_set",
        ":create active_embedding_set { other: Int }",
    ] {
        indexed.state.db.raw_query_mut(script).expect(script);
    }

    let seen = run(&indexed, StateCommand::Workspace(WorkspaceCmd::SaveDb)).await;

    assert_eq!(seen.done, Some(false), "{}", seen.text);
    let after = std::fs::read(&entry.snapshot_file).expect("the last saved database");
    assert!(after == before, "the saved database changed");
}

/// To index another package closes the open one, as to load it does.
#[tokio::test]
async fn a_package_is_searched_and_saved_without_the_one_indexed_before() {
    let registry = Registry::new().await;
    let lamps = Indexed::new().await;
    let kettles = Indexed::with_files(&[("lib.rs", OTHER_SOURCE)]).await;
    let manifest = kettles.root().join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest).expect("the manifest");
    std::fs::write(&manifest, text.replace("lamps", "kettles")).expect("another name");
    let alone = kettles.with_new_state();
    alone.index(true).await;

    let session = lamps.with_package_of(&kettles);
    session.index(true).await;
    let crates = |indexed: &Indexed| {
        let rows = indexed.state.db.list_crate_context_rows().expect("crates");
        BTreeSet::from_iter(rows.into_iter().map(|row| row.name))
    };
    assert_eq!(crates(&session), BTreeSet::from(["kettles".to_string()]));
    assert_eq!(words(&session, "samovar").await, ["boil"]);
    assert!(words(&session, "tungsten").await.is_empty());
    assert!(method(&lamps, "Lamp", "glow").await.is_err());
    assert!(!vectors(&alone).is_empty());
    assert_eq!(vectors(&session), vectors(&alone));
    assert_found_by_meaning("indexed", &session).await;
    assert_same_rows("indexed", &session.state.db, &alone.state.db);
    let entry = registry.save(&session).await;

    let loaded = kettles.with_new_state();
    let seen = load(&loaded, &entry).await;
    assert_eq!(seen.done, Some(true), "{}", seen.text);
    assert_same_rows("loaded", &loaded.state.db, &alone.state.db);
    method(&loaded, "Kettle", "boil").await.expect("the method");
    assert_eq!(words(&loaded, "samovar").await, ["boil"]);
    assert!(words(&loaded, "tungsten").await.is_empty());

    // Back to the first package in the same session.
    lamps.index(true).await;
    let fresh = lamps.with_new_state();
    fresh.index(true).await;
    assert_eq!(vectors(&lamps), vectors(&fresh));
    assert_found_by_meaning("back again", &lamps).await;
    assert_same_rows("back again", &lamps.state.db, &fresh.state.db);
    let entry = registry.save(&lamps).await;
    let loaded = lamps.with_new_state();
    let seen = load(&loaded, &entry).await;
    assert_eq!(seen.done, Some(true), "{}", seen.text);
    assert_eq!(crates(&loaded), BTreeSet::from(["lamps".to_string()]));
    method(&loaded, "Lamp", "glow").await.expect("the method");
}

#[tokio::test]
async fn what_could_not_be_loaded_is_not_saved() {
    let registry = Registry::new().await;
    let indexed = Indexed::new().await;
    let entry = registry.save(&indexed).await;
    let good = std::fs::read(&entry.snapshot_file).expect("the saved database");
    let retracted = "?[id, name, version, namespace, root_path, files, inputs_hash, at] :=
        *crate_context { id, name, version, namespace, root_path, files, inputs_hash @ 'NOW' }, at = 'RETRACT'
        :put crate_context { id, at => name, version, namespace, root_path, files, inputs_hash }";
    indexed
        .state
        .db
        .raw_query_mut(retracted)
        .expect("retracted");

    let seen = run(&indexed, StateCommand::Workspace(WorkspaceCmd::SaveDb)).await;

    assert_eq!(seen.done, Some(false), "{}", seen.text);
    assert!(seen.text.contains("was not saved"), "{}", seen.text);
    let after = std::fs::read(&entry.snapshot_file).expect("the saved database");
    assert!(after == good, "the saved database changed");
}

/// Two workspaces in one database: which one is open cannot be told, so neither is taken without a word.
#[tokio::test]
async fn a_database_of_two_workspaces_is_not_saved() {
    let registry = Registry::new().await;
    let indexed = Indexed::workspace(SOURCE, "pub fn attic() {}\n").await;
    let entry = registry.save(&indexed).await;
    let good = std::fs::read(&entry.snapshot_file).expect("the saved database");
    // Its root sorts last, so that the row of the open workspace is the first.
    let second = "?[id, namespace, root_path, resolver, members, exclude, package_version, left_out, at] :=
        *workspace_metadata { namespace, resolver, members, exclude, package_version, left_out @ 'NOW' },
        id = to_uuid('ffffffff-ffff-ffff-ffff-ffffffffffff'), root_path = '/zzz', at = 'ASSERT'
        :put workspace_metadata { id, at => namespace, root_path, resolver, members, exclude, package_version, left_out }";
    indexed
        .state
        .db
        .raw_query_mut(second)
        .expect("a second row");

    let seen = run(&indexed, StateCommand::Workspace(WorkspaceCmd::SaveDb)).await;

    assert_eq!(seen.done, Some(false), "{}", seen.text);
    let reason = "contains 2 workspace_metadata rows, expected at most one";
    assert!(seen.text.contains(reason), "{}", seen.text);
    let after = std::fs::read(&entry.snapshot_file).expect("the saved database");
    assert!(after == good, "the saved database changed");
}

/// Members are unloaded and loaded again in a session that had another package open before.
#[tokio::test]
async fn members_come_and_go_after_another_package() {
    let registry = Registry::new().await;
    let lamps = Indexed::new().await;
    let workspace = Indexed::with_files(&[]).await;
    let root = workspace.root();
    let manifest = "[workspace]\nmembers = [\"desk\", \"shelf\"]\nresolver = \"2\"\n";
    std::fs::write(root.join("Cargo.toml"), manifest).expect("the manifest");
    let needs = "[dependencies]\nshelf = { path = \"../shelf\" }\n";
    for (name, needs, uses) in [
        ("desk", needs, "use shelf::shelf_made;\n"),
        ("shelf", "", ""),
    ] {
        std::fs::create_dir_all(root.join(name).join("src")).expect("a folder");
        let manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{needs}"
        );
        std::fs::write(root.join(name).join("Cargo.toml"), manifest).expect("a manifest");
        let source = format!("{uses}pub fn {name}_made() {{}}\n");
        std::fs::write(root.join(name).join("src/lib.rs"), source).expect("a source");
    }
    let alone = workspace.with_new_state();
    alone.index(true).await;

    let session = lamps.with_package_of(&workspace);
    session.index(true).await;
    let entry = registry.save(&session).await;
    let list = registry.folder.path().join("workspaces.toml");
    let whole = [&list, &entry.snapshot_file].map(|path| std::fs::read(path).expect("saved"));
    let members = async |indexed: &Indexed| {
        let roots = indexed
            .state
            .system
            .loaded_workspace_member_roots_for_test();
        BTreeSet::from_iter(roots.await)
    };
    let [desk, shelf] = ["desk", "shelf"].map(|name| root.join(name));
    assert_eq!(links(&session), [1, 0], "to `shelf_made`");

    let remove = WorkspaceCmd::WorkspaceRemove {
        crate_ref: "shelf".to_string(),
    };
    let seen = run(&session, StateCommand::Workspace(remove)).await;
    assert!(
        seen.text.contains("Removed workspace crate 'shelf'"),
        "{}",
        seen.text
    );
    assert_eq!(members(&session).await, BTreeSet::from([desk.clone()]));
    assert_eq!(links(&session), [0, 1], "`shelf` is gone");
    assert_eq!(vectors(&session).len(), 1);
    assert_found_by_meaning("removed", &session).await;
    let loaded = workspace.with_new_state();
    let seen = load(&loaded, &registry.entry(&session)).await;
    assert_eq!(seen.done, Some(true), "{}", seen.text);
    assert_eq!(members(&loaded).await, BTreeSet::from([desk.clone()]));
    let left_out = loaded.state.db.members_left_out(&root).expect("a list");
    assert_eq!(left_out, Some(vec![shelf.clone()]));
    let seen = run(
        &loaded,
        StateCommand::Workspace(WorkspaceCmd::WorkspaceUpdate),
    )
    .await;
    let refused = format!("unloaded, not added: {}.", shelf.display());
    assert!(seen.text.contains(&refused), "{}", seen.text);

    // The save with both, as another session would have left it.
    for (path, bytes) in [&list, &entry.snapshot_file].into_iter().zip(whole) {
        std::fs::write(path, bytes).expect("restored");
    }
    let seen = load_crate(&session, &entry, "shelf").await;
    assert!(
        seen.text.contains("Loaded workspace crate 'shelf'"),
        "{}",
        seen.text
    );
    assert_eq!(members(&session).await, BTreeSet::from([desk, shelf]));
    assert_eq!(links(&session), [1, 0], "`shelf` is back");
    assert_eq!(vectors(&session), vectors(&alone));
    assert_found_by_meaning("loaded again", &session).await;
    let left_out = session.state.db.members_left_out(&root).expect("a list");
    assert_eq!(left_out, Some(Vec::new()));
    let loaded = workspace.with_new_state();
    let seen = load(&loaded, &registry.entry(&session)).await;
    assert_eq!(seen.done, Some(true), "{}", seen.text);
    assert_same_rows("loaded", &loaded.state.db, &alone.state.db);
}

/// The saved workspace is the open one then, and can be searched by word, but the load does not report success.
#[tokio::test]
async fn a_load_without_a_vector_index_fails() {
    let registry = Registry::new().await;
    let lamps = Indexed::new().await;
    // Cozo makes no index of vectors without a dimension.
    let shape = EmbeddingShape::new_dims_default(0);
    let [provider, model] = ["none", "no-dimension"];
    let set = EmbeddingSet::new(
        EmbeddingProviderSlug::new_from_str(provider),
        EmbeddingModelId::new_from_str(model),
        shape,
    );
    lamps.state.db.set_active_set(set).expect("another model");
    let entry = registry.save(&lamps).await;

    let loaded = lamps.with_new_state();
    let seen = load(&loaded, &entry).await;

    assert_eq!(seen.done, Some(false), "{}", seen.text);
    let reason = "is open now, but the vector index for";
    assert!(seen.text.contains(reason), "{}", seen.text);
    let root = loaded.state.system.loaded_workspace_root_for_test().await;
    assert_eq!(root, Some(lamps.root()));
    assert_eq!(words(&loaded, "tungsten").await, ["glow"]);
}

/// Such a member is not loaded, so the saved database must not say that it is.
#[tokio::test]
async fn a_workspace_with_a_member_that_does_not_parse_is_saved_and_loaded() {
    let registry = Registry::new().await;
    let workspace = Indexed::with_files(&[]).await;
    let root = workspace.root();
    let manifest = "[workspace]\nmembers = [\"bad\", \"good\"]\nresolver = \"2\"\n";
    std::fs::write(root.join("Cargo.toml"), manifest).expect("the manifest");
    for (name, source) in [
        ("bad", "pub fn broken( {\n"),
        ("good", "pub fn found() {}\n"),
    ] {
        std::fs::create_dir_all(root.join(name).join("src")).expect("a folder");
        let manifest = format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n");
        std::fs::write(root.join(name).join("Cargo.toml"), manifest).expect("a manifest");
        std::fs::write(root.join(name).join("src/lib.rs"), source).expect("a source");
    }
    let session = workspace.with_new_state();
    session.index(true).await;
    let entry = registry.save(&session).await;
    let loaded = workspace.with_new_state();
    let seen = load(&loaded, &entry).await;
    assert_eq!(seen.done, Some(true), "{}", seen.text);
    let good = vec![root.join("good")];
    let system = &loaded.state.system;
    assert_eq!(system.loaded_workspace_member_roots_for_test().await, good);

    // Now it parses.
    std::fs::write(root.join("bad/src/lib.rs"), "pub fn mended() {}\n").expect("a source");
    loaded.index(true).await;
    let members = system.loaded_workspace_member_roots_for_test().await;
    assert_eq!(
        BTreeSet::from_iter(members),
        BTreeSet::from([root.join("bad"), good[0].clone()])
    );
    let entry = registry.save(&loaded).await;
    let seen = load(&workspace.with_new_state(), &entry).await;
    assert_eq!(seen.done, Some(true), "{}", seen.text);
}

/// Cozo panics when it opens such a file, which stopped every later command.
#[tokio::test]
async fn a_damaged_file_is_told_and_changes_nothing() {
    let registry = Registry::new().await;
    let lamps = Indexed::new().await;
    let entry = registry.save(&lamps).await;
    let whole = std::fs::read(&entry.snapshot_file).expect("the saved database");
    let before = tables(&lamps.state.db);

    let mut torn = whole.clone();
    // The list of tables in the first page.
    torn[100..4000].fill(0xab);
    let longer = [&whole[..], &[0; 10]].concat();
    for (what, damaged) in [
        ("empty", &[][..]),
        ("cut in the header", &whole[..60]),
        ("cut in the middle", &whole[..whole.len() / 2]),
        ("cut at a page", &whole[..whole.len() - 4096]),
        ("too long", &longer[..]),
        ("no database", &b"not a database ".repeat(1000)[..]),
        ("torn", &torn[..]),
    ] {
        let told = match what {
            // Cozo panics on this one, and nothing knows why.
            "torn" => "ended in a panic: ",
            _ => "is damaged",
        };
        std::fs::write(&entry.snapshot_file, damaged).expect("damaged");
        let seen = load(&lamps, &entry).await;
        assert_eq!(seen.done, Some(false), "{what}: {}", seen.text);
        let one_crate = load_crate(&lamps, &entry, "lamps").await;
        for text in [seen.text, one_crate.text] {
            assert!(text.contains(told), "{what}: {text}");
            assert!(!text.contains("panic without a text"), "{what}: {text}");
            assert_eq!(text.contains("is damaged"), what != "torn", "{text}");
            assert!(text.contains("Index the code again"), "{what}: {text}");
        }
        let left = std::fs::read(&entry.snapshot_file).expect("the file");
        assert!(left == damaged, "{what}: the file was changed");
    }
    assert_same_tables("after all", &tables(&lamps.state.db), &before);
    // A save puts a whole file in its place.
    registry.save(&lamps).await;
    let seen = load(&lamps.with_new_state(), &entry).await;
    assert_eq!(seen.done, Some(true), "{}", seen.text);
}

#[tokio::test]
async fn workspace_commands_answer() {
    let indexed = Indexed::new().await;
    for (command, answer) in [
        (WorkspaceCmd::WorkspaceStatus, "lamps [fresh]"),
        (WorkspaceCmd::WorkspaceUpdate, "already fresh"),
        (
            WorkspaceCmd::WorkspaceRemove {
                crate_ref: "torches".to_string(),
            },
            "Removing crate 'torches' failed",
        ),
    ] {
        let name = command.discriminant();
        let seen = run(&indexed, StateCommand::Workspace(command)).await;
        assert!(seen.text.contains(answer), "{name}: {:?}", seen.text);
    }
}

#[tokio::test]
async fn load_crates_says_why_it_failed() {
    let registry = Registry::new().await;
    let indexed = Indexed::new().await;
    let entry = registry.save(&indexed).await;

    let nothing_open = load_crate(&indexed.with_new_state(), &entry, "lamps").await;
    assert!(
        nothing_open.text.contains("No crate or workspace"),
        "{:?}",
        nothing_open.text
    );
    let unknown = load_crate(&indexed, &entry, "torches").await;
    assert!(
        unknown.text.contains("No crate matched 'torches'"),
        "{:?}",
        unknown.text
    );
    std::fs::remove_file(&entry.snapshot_file).expect("removed");
    let missing = load_crate(&indexed, &entry, "lamps").await;
    assert!(
        missing.text.contains("missing snapshot"),
        "{:?}",
        missing.text
    );
}

/// Items made by calls, one call made by another, an item that a call only repeats, and a call without a definition.
const MADE: &str = "\
macro_rules! lamp { ($name:ident) => { pub fn $name() -> &'static str { \"tungsten\" } }; }
macro_rules! lamps { ($($name:ident)*) => { $( lamp!($name); )* }; }
macro_rules! as_is { ($($item:item)*) => { $($item)* }; }
lamps!(floor wall);
as_is! { pub fn written() {} }
absent!(desk);
";

/// The text of a function in the crate root, and its neighbours.
async fn function(indexed: &Indexed, name: &str) -> (String, String) {
    let file = indexed.source_file.display().to_string();
    let item = LookupParams {
        item_name: name.into(),
        file_path: file.as_str().into(),
        node_kind: "function".into(),
        module_path: "crate".into(),
    };
    let code = CodeItemLookup::execute(item, ctx(indexed)).await;
    let item = EdgesParams {
        item_name: name.into(),
        file_path: file.as_str().into(),
        node_kind: "function".into(),
        module_path: "crate".into(),
    };
    let edges = CodeItemEdges::execute(item, ctx(indexed)).await;
    (code.expect(name).content, edges.expect(name).content)
}

#[tokio::test]
async fn items_made_by_macros_are_loaded_with_their_calls() {
    let registry = Registry::new().await;
    let saved = Indexed::with_files(&[("lib.rs", MADE)]).await;
    let entry = registry.save(&saved).await;
    let loaded = saved.with_new_state();
    let seen = load(&loaded, &entry).await;
    assert_eq!(seen.done, Some(true), "{}", seen.text);

    let found = tables(&loaded.state.db);
    assert_same_tables("loaded", &found, &saved_tables(&entry).await);
    // `lamps!`, two `lamp!`, `as_is!` and `absent!`
    assert_eq!(found["macro_call"].len(), 5);
    assert_eq!(found["item_of_call"].len(), 3);
    assert_eq!(found["macro_gap"].len(), 1);
    assert!(
        found["crate_ids"]
            .iter()
            .any(|row| row.contains("macro_call"))
    );
    for name in ["floor", "wall", "written"] {
        assert_eq!(function(&loaded, name).await, function(&saved, name).await);
    }
    let (made, _) = function(&loaded, "floor").await;
    assert!(made.contains("tungsten"), "{made}");
    // The definition of `lamp!` has the word too.
    let mut found = words(&loaded, "tungsten").await;
    found.sort();
    assert_eq!(found, ["floor", "lamp", "wall"]);

    // The lists of the crate tell the rescan which rows are gone.
    std::fs::write(&saved.source_file, MADE.replace("floor wall", "wall")).expect("an edit");
    let (sender, changed) = tokio::sync::oneshot::channel();
    let paths = vec![saved.source_file.clone()];
    scan_paths_for_change_for_test(&loaded.state, &loaded.event_bus, paths, sender)
        .await
        .expect("a rescan");
    assert!(changed.await.expect("a result").is_some());
    let fresh = saved.with_new_state();
    fresh.index(true).await;
    assert_same_rows("rescan", &loaded.state.db, &fresh.state.db);
}

#[tokio::test]
async fn a_command_that_nothing_handles_is_an_error() {
    let indexed = Indexed::new().await;
    let before = tables(&indexed.state.db);
    for command in [
        StateCommand::NewSession,
        StateCommand::LoadState,
        StateCommand::SwitchSession {
            session_id: Uuid::nil(),
        },
        StateCommand::CancelGeneration {
            message_id: Uuid::nil(),
        },
        StateCommand::PruneHistory { max_messages: 1 },
        // The keys for the previous and the next branch send this.
        StateCommand::NavigateBranch {
            direction: NavigationDirection::Next,
        },
    ] {
        let name = command.discriminant();
        let seen = run(&indexed, command).await;
        let told = format!("`{name}` is not implemented");
        assert!(seen.text.contains(&told), "{name}: {:?}", seen.text);
    }
    assert_same_tables("after all", &tables(&indexed.state.db), &before);
}

/// Related items come from tables that are computed when the code is stored, so a load has to bring them.
#[tokio::test]
async fn related_items_are_shown_after_a_load() {
    let registry = Registry::new().await;
    let saved = Indexed::with_files(&[("lib.rs", SHOP)]).await;
    let entry = registry.save(&saved).await;
    let loaded = saved.with_new_state();
    let seen = load(&loaded, &entry).await;
    assert_eq!(seen.done, Some(true), "{}", seen.text);

    let found = tables(&loaded.state.db);
    assert!(!found["type_user"].is_empty());
    assert_same_tables("loaded", &found, &saved_tables(&entry).await);
    let rag = |indexed: &Indexed| indexed.state.rag.clone().expect("rag service");
    assert!(
        rag(&loaded)
            .type_context_gap()
            .expect("the types")
            .is_none()
    );
    let expected = shown(&rag(&saved)).await;
    assert!(
        expected.iter().any(|line| line.contains("crate::sell")),
        "{expected:?}"
    );
    // The load has asked for the keyword index, which is built beside it.
    let keywords = rag(&loaded);
    let wait = keywords.bm25_status_with_timeout(std::time::Duration::from_secs(60));
    wait.await.expect("the keyword index");
    assert_eq!(shown(&keywords).await, expected);
}
