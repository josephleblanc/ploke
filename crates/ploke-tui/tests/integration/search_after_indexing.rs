//! What search finds once a package has been indexed, with the services wired as the app wires them.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ploke_core::tool_types::ToolName;
use ploke_core::{ArcStr, CrateId, RetrievalScope};
use ploke_db::bm25_index::bm25_service;
use ploke_db::{Database, NodeType, to_uuid};
use ploke_embed::cancel_token::CancellationToken;
use ploke_embed::indexer::{EmbeddingProcessor, IndexerTask};
use ploke_embed::runtime::EmbeddingRuntime;
use ploke_io::IoManagerHandle;
use ploke_rag::{RagConfig, RagService, RetrievalStrategy, TokenBudget};
use ploke_tui::app_state::events::SystemEvent;
use ploke_tui::app_state::handlers::indexing::index_workspace;
use ploke_tui::app_state::{
    AppState, ChatState, ConfigState, IndexTargetDir, RuntimeConfig, SystemState,
    scan_paths_for_change_for_test,
};
use ploke_tui::chat_history::ChatHistory;
use ploke_tui::event_bus::{EventBus, EventBusCaps};
use ploke_tui::rag::tools::{apply_code_edit_tool, resolve_code_edit_request};
use ploke_tui::rag::utils::{ApplyCodeEditRequest, Edit, ToolCallParams};
use ploke_tui::tools::code_item_lookup::{CodeItemLookup, LookupParams};
use ploke_tui::tools::{Ctx, Tool, ToolError, ToolErrorCode, ToolErrorWire};
use ploke_tui::{AppEvent, EventPriority};
use tokio::sync::{Mutex, RwLock};
use uuid::Uuid;

pub(crate) const SOURCE: &str = r#"
pub struct Lamp;

impl Lamp {
    pub fn glow(&self) -> &'static str {
        "tungsten"
    }
}

impl From<u8> for Lamp {
    fn from(_: u8) -> Self {
        Lamp
    }
}

impl From<u16> for Lamp {
    fn from(_: u16) -> Self {
        Lamp
    }
}

pub fn plain() -> &'static str {
    "zanzibar"
}
"#;

pub(crate) struct Indexed {
    pub(crate) state: Arc<AppState>,
    pub(crate) event_bus: Arc<EventBus>,
    pub(crate) source_file: PathBuf,
    package: Arc<tempfile::TempDir>,
}

impl Indexed {
    pub(crate) async fn new() -> Self {
        Self::with_files(&[("lib.rs", SOURCE)]).await
    }

    /// Indexes a package with these files in `src`.
    pub(crate) async fn with_files(files: &[(&str, &str)]) -> Self {
        let package = tempfile::tempdir().expect("temp package");
        let root = std::fs::canonicalize(package.path()).expect("canonical root");
        let manifest = "[package]\nname = \"lamps\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
        std::fs::write(root.join("Cargo.toml"), manifest).expect("write manifest");
        std::fs::create_dir(root.join("src")).expect("create src");
        for (name, source) in files {
            std::fs::write(root.join("src").join(name), source).expect("write source");
        }

        let indexed = Self {
            state: build_state(),
            event_bus: Arc::new(EventBus::new(EventBusCaps::default())),
            source_file: root.join("src/lib.rs"),
            package: Arc::new(package),
        };
        indexed.index(true).await;
        indexed
    }

    /// Parsed and stored, without vectors.
    pub(crate) async fn folder(root: PathBuf) -> Self {
        let indexed = Self {
            state: build_state(),
            event_bus: Arc::new(EventBus::new(EventBusCaps::default())),
            source_file: root.join("src/lib.rs"),
            package: Arc::new(tempfile::tempdir().unwrap()),
        };
        ploke_tui::app_state::set_indexing_test_delay_ms(3_600_000);
        let index = index_workspace(
            &indexed.state,
            &indexed.event_bus,
            Some(IndexTargetDir::new(root)),
            true,
        );
        let loaded = async {
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                if indexed
                    .state
                    .with_system_read(|sys| sys.tool_path_context().is_some())
                    .await
                {
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    break;
                }
            }
        };
        tokio::select! { _ = index => {}, _ = loaded => {} }
        ploke_tui::app_state::set_indexing_test_delay_ms(0);
        indexed
    }

    /// Indexes a package whose build script writes `made` to the file `made.rs`. Cargo runs it, since ploke does not.
    pub(crate) async fn with_build_script(library: &str, made: &str) -> Self {
        let package = tempfile::tempdir().expect("temp package");
        let root = std::fs::canonicalize(package.path()).expect("canonical root");
        let script = format!(
            "fn main() {{ let out = std::env::var(\"OUT_DIR\").unwrap(); \
             std::fs::write(out + \"/made.rs\", {made:?}).unwrap(); }}"
        );
        let manifest = "[package]\nname = \"lamps\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
        std::fs::create_dir(root.join("src")).expect("create src");
        for (file, text) in [
            ("Cargo.toml", manifest),
            ("build.rs", &script),
            ("src/lib.rs", library),
        ] {
            std::fs::write(root.join(file), text).expect("write file");
        }
        let mut cargo = std::process::Command::new("cargo");
        let done = cargo
            .arg("check")
            .current_dir(&root)
            .output()
            .expect("cargo runs");
        assert!(
            done.status.success(),
            "{}",
            String::from_utf8_lossy(&done.stderr)
        );
        let indexed = Self {
            state: build_state(),
            event_bus: Arc::new(EventBus::new(EventBusCaps::default())),
            source_file: root.join("src/lib.rs"),
            package: Arc::new(package),
        };
        indexed.index(true).await;
        indexed
    }

    /// Indexes a workspace with the packages `lamps_pkg` and `house`, which depends on it.
    pub(crate) async fn workspace(lamps: &str, house: &str) -> Self {
        Self::workspace_with(lamps, house, "", &[]).await
    }

    /// With more lines for the dependencies of `house`, and more files.
    pub(crate) async fn workspace_with(
        lamps: &str,
        house: &str,
        needs_too: &str,
        files: &[(&str, &str)],
    ) -> Self {
        let folder = tempfile::tempdir().expect("temp workspace");
        let root = std::fs::canonicalize(folder.path()).expect("canonical root");
        let manifest = |name: &str| {
            format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n")
        };
        let members = "[workspace]\nresolver = \"2\"\nmembers = [\"house\", \"lamps_pkg\"]\n";
        let needs = "[dependencies]\nlamps_pkg = { path = \"../lamps_pkg\" }\n";
        for (file, text) in [
            ("Cargo.toml", members.to_string()),
            ("lamps_pkg/Cargo.toml", manifest("lamps_pkg")),
            ("lamps_pkg/src/lib.rs", lamps.to_string()),
            ("house/Cargo.toml", manifest("house") + needs + needs_too),
            ("house/src/lib.rs", house.to_string()),
        ] {
            let file = root.join(file);
            std::fs::create_dir_all(file.parent().expect("a folder")).expect("folders");
            std::fs::write(file, text).expect("write file");
        }
        for (file, text) in files {
            std::fs::write(root.join(file), text).expect("write file");
        }
        let indexed = Self {
            state: build_state(),
            event_bus: Arc::new(EventBus::new(EventBusCaps::default())),
            source_file: root.join("lamps_pkg/src/lib.rs"),
            package: Arc::new(folder),
        };
        indexed.index(true).await;
        indexed
    }

    /// The same package with an empty database.
    pub(crate) fn with_new_state(&self) -> Self {
        Self {
            state: build_state(),
            event_bus: Arc::new(EventBus::new(EventBusCaps::default())),
            source_file: self.source_file.clone(),
            package: Arc::clone(&self.package),
        }
    }

    /// This state with the files of another package.
    pub(crate) fn with_package_of(&self, other: &Self) -> Self {
        Self {
            state: Arc::clone(&self.state),
            event_bus: Arc::clone(&self.event_bus),
            source_file: other.source_file.clone(),
            package: Arc::clone(&other.package),
        }
    }

    pub(crate) fn root(&self) -> PathBuf {
        std::fs::canonicalize(self.package.path()).expect("canonical root")
    }

    pub(crate) async fn index(&self, needs_parse: bool) {
        let target = Some(IndexTargetDir::new(self.root()));
        index_workspace(&self.state, &self.event_bus, target, needs_parse).await;
    }

    /// The names of the items keyword search returns, without falling back to dense search.
    pub(crate) async fn keyword_hits(&self, query: &str, scope: RetrievalScope) -> Vec<String> {
        let rag = self.state.rag.as_ref().expect("rag service");
        let hits = rag
            .search_bm25_strict(query, 10, scope)
            .await
            .expect("keyword search");
        let ids = hits.into_iter().map(|(id, _)| id).collect();
        let nodes = self.state.db.get_item_texts_ordered(ids).expect("nodes");
        nodes.iter().map(|node| node.name().to_string()).collect()
    }

    fn has_embedding(&self, relation: &str, name: &str) -> bool {
        let set = self.state.db.with_active_set(|set| set.clone()).unwrap();
        let script = format!(
            r#"?[id] := *{relation} {{ id, name: "{name}" @ 'NOW' }}, *{} {{ node_id: id @ 'NOW' }}"#,
            set.rel_name
        );
        !self.state.db.raw_query(&script).unwrap().rows.is_empty()
    }

    fn method_edit(&self, canon: &str) -> ApplyCodeEditRequest {
        ApplyCodeEditRequest {
            confidence: None,
            edits: vec![Edit::Canonical {
                file: self.source_file.display().to_string(),
                canon: canon.to_string(),
                node_type: NodeType::Method,
                code: "fn changed() {}".to_string(),
            }],
        }
    }

    /// The code that an edit of the method at `canon` would replace.
    async fn edit_target(&self, canon: &str) -> Result<String, ToolError> {
        let request = self.method_edit(canon);
        let edits = resolve_code_edit_request(&self.state, &request).await?;
        assert_eq!(edits.len(), 1);
        let text = std::fs::read_to_string(&edits[0].file_path).expect("the file");
        Ok(text[edits[0].start_byte..edits[0].end_byte].to_string())
    }

    fn crate_scope(&self) -> RetrievalScope {
        let script = "?[namespace] := *crate_context { namespace @ 'NOW' }";
        let rows = self.state.db.raw_query(script).expect("crate").rows;
        let namespace: Uuid = to_uuid(&rows[0][0]).expect("namespace");
        RetrievalScope::SpecificCrate(CrateId::new(namespace))
    }
}

fn build_state() -> Arc<AppState> {
    let db = Arc::new(Database::init_with_schema().expect("init db"));
    let embedder = Arc::new(EmbeddingRuntime::from_shared_set(
        Arc::clone(&db.active_embedding_set),
        EmbeddingProcessor::new_mock(),
    ));
    let io_handle = IoManagerHandle::new();
    let bm25 = bm25_service::start(Arc::clone(&db), 0.0).expect("start keyword index");
    let (cancellation_token, cancel_handle) = CancellationToken::new();
    let indexer_task = IndexerTask::new(
        Arc::clone(&db),
        io_handle.clone(),
        Arc::clone(&embedder),
        cancellation_token,
        cancel_handle,
        None,
    )
    .with_bm25_tx(bm25.clone());
    let rag = RagService::new_full(
        Arc::clone(&db),
        Arc::clone(&embedder),
        io_handle.clone(),
        RagConfig::default(),
        bm25,
    )
    .expect("rag service");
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
        rag: Some(Arc::new(rag)),
        budget: TokenBudget::default(),
    })
}

#[tokio::test]
async fn methods_are_embedded() {
    let indexed = Indexed::new().await;
    assert!(indexed.has_embedding("function", "plain"));
    assert!(indexed.has_embedding("method", "glow"));
}

#[tokio::test]
async fn keyword_search_finds_words_in_code() {
    let indexed = Indexed::new().await;
    let everywhere = RetrievalScope::LoadedWorkspace;
    assert_eq!(
        indexed.keyword_hits("zanzibar", everywhere).await,
        ["plain"]
    );
    assert_eq!(indexed.keyword_hits("tungsten", everywhere).await, ["glow"]);
}

#[tokio::test]
async fn keyword_search_finds_code_in_one_crate() {
    let indexed = Indexed::new().await;
    let hits = indexed
        .keyword_hits("zanzibar", indexed.crate_scope())
        .await;
    assert_eq!(hits, ["plain"]);
}

#[tokio::test]
async fn edited_code_is_embedded_and_found_again() {
    let indexed = Indexed::new().await;
    let edited = SOURCE
        .replace("zanzibar", "madagascar")
        .replace("tungsten", "neon");
    std::fs::write(&indexed.source_file, edited).expect("edit source");
    let (scan_tx, scan_rx) = tokio::sync::oneshot::channel();
    let paths = vec![indexed.source_file.clone()];
    scan_paths_for_change_for_test(&indexed.state, &indexed.event_bus, paths, scan_tx)
        .await
        .expect("scan");
    scan_rx.await.expect("scan result").expect("a changed file");
    assert!(!indexed.has_embedding("function", "plain"));

    indexed.index(false).await;

    assert!(indexed.has_embedding("function", "plain"));
    assert!(indexed.has_embedding("method", "glow"));
    let everywhere = RetrievalScope::LoadedWorkspace;
    assert_eq!(
        indexed.keyword_hits("madagascar", everywhere).await,
        ["plain"]
    );
    assert_eq!(indexed.keyword_hits("neon", everywhere).await, ["glow"]);
    let stale = indexed.keyword_hits("zanzibar", everywhere).await;
    assert!(stale.is_empty(), "{stale:?}");
}

#[tokio::test]
async fn method_of_a_type_at_the_crate_root_can_be_edited() {
    let indexed = Indexed::new().await;
    let code = indexed.edit_target("crate::Lamp::glow").await;
    assert!(code.expect("one method").contains("tungsten"));
}

#[tokio::test]
async fn apply_code_edit_reports_ambiguous_method_targets_explicitly() {
    let indexed = Indexed::new().await;
    let canon = "crate::Lamp::from";
    let request_id = Uuid::new_v4();
    let mut events = indexed.event_bus.subscribe(EventPriority::Realtime);
    apply_code_edit_tool(ToolCallParams {
        state: Arc::clone(&indexed.state),
        event_bus: Arc::clone(&indexed.event_bus),
        request_id,
        parent_id: Uuid::new_v4(),
        name: ToolName::ApplyCodeEdit,
        typed_req: indexed.method_edit(canon),
        call_id: ArcStr::from("ambiguous-method"),
    })
    .await;

    let failed = async {
        loop {
            match events.recv().await.expect("event bus") {
                AppEvent::System(SystemEvent::ToolCallFailed {
                    request_id: id,
                    error,
                    ..
                }) if id == request_id => return error,
                AppEvent::System(SystemEvent::ToolCallCompleted {
                    request_id: id,
                    content,
                    ..
                }) if id == request_id => panic!("ambiguous edit succeeded: {content}"),
                _ => {}
            }
        }
    };
    let error = tokio::time::timeout(Duration::from_secs(5), failed)
        .await
        .expect("a tool event");

    let wire = ToolErrorWire::parse(&error).expect("error payload").llm;
    assert_eq!(wire["code"].as_str(), Some("InvalidFormat"));
    let message = wire["message"].as_str().expect("message");
    let start = format!("Ambiguous method target for canon={canon} in file=");
    assert!(message.starts_with(&start), "{message}");
    let end = "src/lib.rs; 2 candidates matched after method parsing.";
    assert!(message.ends_with(end), "{message}");
    let context = wire["retry_context"].as_object().expect("retry context");
    let field = |name: &str| context.get(name).expect("context field");
    assert_eq!(field("requested_node_type").as_str(), Some("method"));
    assert_eq!(field("owner_name").as_str(), Some("Lamp"));
    assert_eq!(field("candidate_count").as_u64(), Some(2));
    assert!(indexed.state.proposals.read().await.is_empty());
}

const MADE: &str = r#"
macro_rules! lamps {
    ($($name:ident $bulb:literal)*) => {
        $(
            pub struct $name;
            impl $name {
                pub fn glow(&self) -> &'static str { $bulb }
            }
        )*
    };
}

lamps! {
    Desk "tungsten"
    Floor "zanzibar"
}
"#;

/// Before, the items inside a macro call were not in the graph, so nothing could find them.
#[tokio::test]
async fn items_of_a_macro_call_are_found_and_shown() {
    let indexed = Indexed::with_files(&[("lib.rs", MADE)]).await;
    assert!(indexed.has_embedding("method", "glow"));
    assert!(indexed.has_embedding("struct", "Floor"));
    let everywhere = RetrievalScope::LoadedWorkspace;
    assert_eq!(indexed.keyword_hits("zanzibar", everywhere).await, ["glow"]);

    let rag = indexed.state.rag.as_ref().expect("rag service");
    let strategy = RetrievalStrategy::Sparse { strict: Some(true) };
    let budget = TokenBudget::default();
    let context = rag.get_context("zanzibar", 5, &budget, &strategy, everywhere);
    let parts = context.await.expect("context").parts;
    let paths: Vec<_> = parts.iter().map(|part| part.canon_path.as_ref()).collect();
    // The second one is there for its type
    assert_eq!(paths, ["crate::Floor::glow", "crate::Floor"]);
    assert!(parts[0].type_context.is_none() && parts[1].type_context.is_some());
    let note = "// Made by `lamps!` in line 13 of this file.";
    let text = &parts[0].text;
    assert!(
        text.starts_with(note) && text.contains("zanzibar"),
        "{text}"
    );
    assert!(!text.contains("tungsten"), "{text}");
}

/// The library and the program share `shared.rs`, and `lamp!` means another macro in each.
#[tokio::test]
async fn a_made_item_that_differs_between_targets_says_so() {
    let lamp = |text: &str| {
        format!(
            "macro_rules! lamp {{ () => {{ pub fn glow() -> &'static str {{ \"{text}\" }} }} }}\nmod shared;\n"
        )
    };
    let main = format!("{}fn main() {{}}\n", lamp("zanzibar"));
    let indexed = Indexed::with_files(&[
        ("lib.rs", &lamp("tungsten")),
        ("main.rs", &main),
        ("shared.rs", "lamp! {}\n"),
    ])
    .await;
    let rag = indexed.state.rag.as_ref().expect("rag service");
    let strategy = RetrievalStrategy::Sparse { strict: Some(true) };
    let budget = TokenBudget::default();
    let everywhere = RetrievalScope::LoadedWorkspace;
    let context = rag.get_context("tungsten", 5, &budget, &strategy, everywhere);
    let parts = context.await.expect("context").parts;
    let made: Vec<_> = parts
        .iter()
        .filter(|part| part.text.contains("Made by"))
        .collect();
    assert_eq!(made.len(), 1);
    let doubt = "// In another target or in the tests, `lamp!` means something else";
    assert!(made[0].text.contains(doubt), "{}", made[0].text);
}

#[tokio::test]
async fn an_edit_of_a_made_item_names_the_call() {
    let indexed = Indexed::with_files(&[("lib.rs", MADE)]).await;
    let error = indexed
        .edit_target("crate::Floor::glow")
        .await
        .expect_err("no file has this method");
    assert_eq!(error.code, ToolErrorCode::WrongType);
    let reason = format!(
        "The macro call `lamps!` in {} made `glow`, so no file has its text.",
        indexed.source_file.display()
    );
    assert!(error.message.starts_with(&reason), "{}", error.message);
}

/// `Written::glow` stands in the file, and a macro made two other methods of that name in the module.
#[tokio::test]
async fn a_written_method_beside_made_ones_can_be_edited() {
    let written = "pub fn glow(&self) -> u8 { 1 }";
    let source = format!("{MADE}\npub struct Written;\nimpl Written {{ {written} }}\n");
    let indexed = Indexed::with_files(&[("lib.rs", &source)]).await;
    let target = indexed.edit_target("crate::Written::glow").await;
    assert_eq!(target.expect("its text is in the file"), written);
    let error = indexed.edit_target("crate::Desk::glow").await;
    assert_eq!(
        error.expect_err("a macro made it").code,
        ToolErrorCode::WrongType
    );
}

#[tokio::test]
async fn lookup_accepts_the_path_that_search_shows() {
    let indexed = Indexed::new().await;
    let lookup = async |module_path: &'static str| {
        let params = LookupParams {
            item_name: "glow".into(),
            file_path: indexed.source_file.display().to_string().into(),
            node_kind: "method".into(),
            module_path: module_path.into(),
        };
        let ctx = Ctx {
            state: Arc::clone(&indexed.state),
            event_bus: Arc::clone(&indexed.event_bus),
            request_id: Uuid::new_v4(),
            parent_id: Uuid::new_v4(),
            call_id: ArcStr::from("lookup"),
        };
        CodeItemLookup::execute(params, ctx).await
    };

    let found = lookup("crate::Lamp").await.expect("one method").content;
    assert!(found.contains("tungsten") && found.contains("crate::Lamp::glow"));
    assert!(lookup("crate").await.is_ok());
    lookup("crate::Torch").await.expect_err("no such type");
}

/// `zanzibar` is only in `shine`. The other items are related to it by their types.
pub(crate) const SHOP: &str = r#"
pub struct Bulb;

macro_rules! lamp {
    ($name:ident) => {
        pub struct $name { pub bulb: Bulb }
        impl $name { pub fn dim(&self) {} }
    };
}
lamp! { Desk }

pub fn shine(lamp: &Desk) -> &'static str { "zanzibar" }
pub fn sell(lamps: Vec<Desk>) {}
pub fn apart() {}
"#;

/// The app makes its search service before anything is indexed or loaded.
#[tokio::test]
async fn related_items_are_shown_after_indexing_and_loading() {
    let indexed = Indexed::with_files(&[("lib.rs", SHOP)]).await;
    let loaded = indexed.with_new_state();
    let rag = |indexed: &Indexed| indexed.state.rag.clone().expect("rag service");

    let gap = rag(&loaded).type_context_gap().expect("the types");
    let reason = gap.expect("nothing is loaded yet").to_string();
    assert!(reason.contains("holds no types"), "{reason}");

    let file = tempfile::tempdir().expect("temp folder");
    let file = file.path().join("lamps.sqlite");
    indexed.state.db.backup_db(&file).expect("saved");
    let import = loaded.state.db.import_backup_with_embeddings(&file);
    import.expect("loaded");
    let keywords = rag(&loaded);
    keywords.bm25_rebuild().await.expect("keywords");
    let wait = keywords.bm25_status_with_timeout(Duration::from_secs(60));
    wait.await.expect("the keyword index");

    // `dim` has it in `&self`, `sell` in `Vec<Desk>`
    let expected = [
        "crate::shine: found",
        "crate::Desk: UsesTypeNested of shine",
        "crate::Desk::dim: UsesTypeNested of shine",
        "crate::sell: UsesTypeNested of shine",
    ];
    for state in [&indexed, &loaded] {
        let rag = rag(state);
        assert!(rag.type_context_gap().expect("the types").is_none());
        assert_eq!(shown(&rag).await, expected);
    }
}

/// What a search for `zanzibar` shows, and why. The related items are sorted, since those of one score come by their IDs.
pub(crate) async fn shown(rag: &RagService) -> Vec<String> {
    let strategy = RetrievalStrategy::Sparse { strict: Some(true) };
    let everywhere = RetrievalScope::LoadedWorkspace;
    let budget = TokenBudget::default();
    let context = rag.get_context("zanzibar", 5, &budget, &strategy, everywhere);
    let parts = context.await.expect("context").parts;
    let first = parts.first().map(|part| part.id);
    let lines = parts.iter().map(|part| {
        let why = part.type_context.map_or("found".to_string(), |why| {
            assert_eq!(Some(why.seed_id), first);
            format!("{} of shine", why.relation.to_static_str())
        });
        format!("{}: {why}", part.canon_path.as_ref())
    });
    let mut lines: Vec<_> = lines.collect();
    lines[1..].sort();
    lines
}
