//! Items that a macro makes, where their work meets that of search: edits of the macro, equal texts, related types.
//!
//! The same is asked of the whole app, and of older versions, by the checks in
//! `docs/active/agents/2026-12-27_project-survey/tools/app-checks`.

use std::path::Path;
use std::sync::Arc;

use ploke_core::RetrievalScope;
use ploke_rag::{RagService, RetrievalStrategy, TokenBudget};
use ploke_tui::app_state::{scan_for_change_for_test, scan_paths_for_change_for_test};
use ploke_tui::{AppEvent, EventPriority};

use super::search_after_indexing::Indexed;

const LIB: &str = r#"#[macro_use]
mod macros;
pub mod left { lamp!(desk "zanzibar"); }
pub mod right { lamp!(floor "mongolia"); }
"#;
const MACROS: &str = r#"
macro_rules! lamp {
    ($name:ident $word:literal) => {
        pub fn $name() -> [&'static str; 2] { ["tungsten", $word] }
    };
}
"#;
const EVERYWHERE: RetrievalScope = RetrievalScope::LoadedWorkspace;

/// The text of a made function, as the embedding service gets it.
fn made(name: &str, bulb: &str, word: &str) -> String {
    format!("pub fn {name} () -> [&'static str; 2] {{ [\"{bulb}\", \"{word}\"] }}")
}

impl Indexed {
    fn root(&self) -> &Path {
        let source = self.source_file.parent().expect("src");
        source.parent().expect("the package")
    }

    /// Writes a file of `src`, then does what the app does when it sees the change.
    async fn edit(&self, name: &str, text: &str) {
        let file = self.root().join("src").join(name);
        std::fs::write(&file, text).expect("write source");
        let (tx, rx) = tokio::sync::oneshot::channel();
        scan_paths_for_change_for_test(&self.state, &self.event_bus, vec![file], tx)
            .await
            .expect("scan");
        rx.await.expect("scan result").expect("a changed file");
        self.index(false).await;
    }

    /// The functions that a search for exactly this code finds.
    async fn vector_hits(&self, code: &str) -> Vec<String> {
        let rag = self.state.rag.as_ref().expect("rag service");
        let hits = rag.search(code, 10, EVERYWHERE).await.expect("search");
        let ids = hits.into_iter().map(|(id, _)| id).collect();
        let nodes = self.state.db.get_item_texts_ordered(ids).expect("nodes");
        nodes.iter().map(|node| node.name().to_string()).collect()
    }

    /// The items that search adds to a hit because of their types.
    async fn related(&self, rag: &RagService, word: &str) -> Vec<String> {
        let strategy = RetrievalStrategy::Sparse { strict: Some(true) };
        let budget = TokenBudget::default();
        let context = rag.get_context(word, 5, &budget, &strategy, EVERYWHERE);
        let parts = context.await.expect("context").parts.into_iter();
        let mut names: Vec<_> = parts
            .filter(|part| part.type_context.is_some())
            .map(|part| part.canon_path.0)
            .collect();
        names.sort();
        names
    }
}

async fn lamps() -> Indexed {
    Indexed::with_files(&[("lib.rs", LIB), ("macros.rs", MACROS)]).await
}

#[tokio::test]
async fn an_edit_of_the_macro_changes_what_words_find() {
    let indexed = lamps().await;
    let both = ["desk", "floor"];
    let sorted = async |word: &str| {
        let mut names = indexed.keyword_hits(word, EVERYWHERE).await;
        names.retain(|name| both.contains(&name.as_str()));
        names.sort();
        names
    };
    assert_eq!(sorted("tungsten").await, both);

    // No call is in this file.
    let edited = MACROS.replace("tungsten", "halogen");
    indexed.edit("macros.rs", &edited).await;
    assert_eq!(sorted("halogen").await, both);
    let old = indexed.keyword_hits("tungsten", EVERYWHERE).await;
    assert!(old.is_empty(), "{old:?}");
}

#[tokio::test]
async fn a_macro_edited_twice_leaves_items_with_one_vector() {
    let indexed = lamps().await;
    let edited = MACROS.replace("tungsten", "halogen");
    indexed.edit("macros.rs", &edited).await;
    indexed.edit("macros.rs", MACROS).await;
    let code = made("desk", "tungsten", "zanzibar");
    assert_eq!(indexed.vector_hits(&code).await, ["desk"]);
}

#[tokio::test]
#[ignore = "lane vectors"]
async fn an_edit_of_the_macro_removes_the_vector_of_the_old_text() {
    let indexed = lamps().await;
    let old = made("desk", "tungsten", "zanzibar");
    assert_eq!(indexed.vector_hits(&old).await, ["desk"]);
    let edited = MACROS.replace("tungsten", "halogen");
    indexed.edit("macros.rs", &edited).await;
    let new = made("desk", "halogen", "zanzibar");
    assert_eq!(indexed.vector_hits(&new).await, ["desk"]);
    let found = indexed.vector_hits(&old).await;
    assert!(found.is_empty(), "{found:?}");
}

#[tokio::test]
async fn equal_made_items_are_both_found() {
    let twins = LIB.replace("floor \"mongolia\"", "desk \"zanzibar\"");
    let indexed = Indexed::with_files(&[("lib.rs", &twins), ("macros.rs", MACROS)]).await;
    let code = made("desk", "tungsten", "zanzibar");
    assert_eq!(indexed.vector_hits(&code).await, ["desk", "desk"]);
}

#[tokio::test]
#[ignore = "lane vectors"]
async fn one_of_two_equal_made_items_changes() {
    let twins = LIB.replace("floor \"mongolia\"", "desk \"zanzibar\"");
    let indexed = Indexed::with_files(&[("lib.rs", &twins), ("macros.rs", MACROS)]).await;
    let changed = LIB.replace("floor \"mongolia\"", "desk \"mongolia\"");
    indexed.edit("lib.rs", &changed).await;
    for word in ["zanzibar", "mongolia"] {
        let code = made("desk", "tungsten", word);
        assert_eq!(indexed.vector_hits(&code).await, ["desk"], "{word}");
    }
}

/// The macro no longer takes its calls, or no longer parses, and then the edit is undone.
#[tokio::test]
async fn items_come_back_when_the_edit_of_a_macro_is_undone() {
    let indexed = lamps().await;
    let gaps = || {
        let script = "?[id] := *macro_gap { call_id: id @ 'NOW' }";
        indexed.state.db.raw_query(script).expect("gaps").rows.len()
    };
    let code = made("desk", "tungsten", "zanzibar");
    assert_eq!(gaps(), 0);

    let narrow = MACROS.replace(" $word:literal", "");
    indexed.edit("macros.rs", &narrow).await;
    assert_eq!(gaps(), 2);
    indexed.edit("macros.rs", MACROS).await;
    assert_eq!(gaps(), 0);
    assert_eq!(indexed.vector_hits(&code).await, ["desk"]);

    let file = indexed.root().join("src/macros.rs");
    std::fs::write(&file, "macro_rules! lamp { (").expect("write source");
    let (tx, _rx) = tokio::sync::oneshot::channel();
    let paths = vec![file.clone()];
    scan_paths_for_change_for_test(&indexed.state, &indexed.event_bus, paths, tx)
        .await
        .expect_err("the file does not parse");
    std::fs::write(&file, MACROS).expect("write source");
    let (tx, _rx) = tokio::sync::oneshot::channel();
    scan_paths_for_change_for_test(&indexed.state, &indexed.event_bus, vec![file], tx)
        .await
        .expect("scan");
    indexed.index(false).await;
    assert_eq!(indexed.vector_hits(&code).await, ["desk"]);
}

/// Two functions are lost by an edit in another file, and nothing says so.
#[tokio::test]
#[ignore = "no lane yet: no message names a macro call without its items"]
async fn the_user_is_told_of_a_call_that_makes_nothing() {
    let indexed = lamps().await;
    let mut events = indexed.event_bus.subscribe(EventPriority::Realtime);
    let mut background = indexed.event_bus.subscribe(EventPriority::Background);
    let narrow = MACROS.replace(" $word:literal", "");
    indexed.edit("macros.rs", &narrow).await;
    let mut told = Vec::new();
    for receiver in [&mut events, &mut background] {
        while let Ok(event) = receiver.try_recv() {
            if let AppEvent::Error(error) = event {
                told.push(error.message);
            }
        }
    }
    assert!(told.iter().any(|text| text.contains("lamp!")), "{told:?}");
}

/// The macro is in a package that is not loaded. A rescan of the caller finds no changed file, so it keeps the old items.
#[tokio::test]
#[ignore = "no lane yet: a macro of a path dependency is not among the files that are looked at"]
async fn an_edit_of_the_macro_of_a_path_dependency_is_seen() {
    let indexed = Indexed::with_files(&[("lib.rs", "tools::lamp!(desk \"zanzibar\");\n")]).await;
    let root = indexed.root();
    std::fs::create_dir_all(root.join("tools/src")).expect("a folder");
    let manifest = |name: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n")
    };
    let app = manifest("lamps") + "[dependencies]\ntools = { path = \"tools\" }\n";
    std::fs::write(root.join("Cargo.toml"), app).expect("manifest");
    std::fs::write(root.join("tools/Cargo.toml"), manifest("tools")).expect("manifest");
    let exported = format!("#[macro_export]{MACROS}");
    let tools = root.join("tools/src/lib.rs");
    std::fs::write(&tools, &exported).expect("the macro");
    indexed.index(true).await;
    let found = async |word: &str| indexed.keyword_hits(word, EVERYWHERE).await;
    assert_eq!(found("tungsten").await, ["desk"]);

    std::fs::write(&tools, exported.replace("tungsten", "halogen")).expect("the macro");
    let (tx, _rx) = tokio::sync::oneshot::channel();
    scan_for_change_for_test(&indexed.state, &indexed.event_bus, tx)
        .await
        .expect("scan");
    indexed.index(false).await;
    assert_eq!(found("halogen").await, ["desk"]);
}

const HUB: &str = r#"
macro_rules! user {
    ($name:ident $kept:ident $ty:ty) => {
        pub fn $name(a: $ty) {}
        pub struct $kept { pub inner: $ty }
    };
}
macro_rules! part { ($name:ident) => { pub struct $name { pub madeword: u8 } }; }
pub struct Hub { pub hubword: u8 }
pub fn by_hand(a: Option<Hub>) {}
pub struct KeptByHand { pub inner: Hub }
user!(by_macro Kept Hub);
part!(Part);
pub fn takes_part(a: Part) {}
"#;

async fn new_service(indexed: &Indexed) -> RagService {
    let (db, embedder) = (&indexed.state.db, &indexed.state.embedder);
    let rag = RagService::new_with_io(
        Arc::clone(db),
        Arc::clone(embedder),
        indexed.state.io_handle.clone(),
    )
    .expect("rag service");
    rag.bm25_rebuild().await.expect("keyword index");
    rag
}

#[tokio::test]
async fn functions_are_related_through_made_and_written_types() {
    let indexed = Indexed::with_files(&[("lib.rs", HUB)]).await;
    let rag = new_service(&indexed).await;
    let related = indexed.related(&rag, "hubword").await;
    for name in ["crate::by_hand", "crate::by_macro"] {
        assert!(related.iter().any(|path| path == name), "{related:?}");
    }
    let related = indexed.related(&rag, "madeword").await;
    assert_eq!(related, ["crate::takes_part"]);
}

/// The field is found, and has no text of its own to show, so the struct is lost.
#[tokio::test]
#[ignore = "lane related"]
async fn a_struct_with_the_type_in_a_field_is_related() {
    let indexed = Indexed::with_files(&[("lib.rs", HUB)]).await;
    let related = indexed
        .related(&new_service(&indexed).await, "hubword")
        .await;
    for name in ["crate::KeptByHand", "crate::Kept"] {
        assert!(related.iter().any(|path| path == name), "{related:?}");
    }
}

/// The search service of the app is made before anything is indexed.
#[tokio::test]
#[ignore = "lane related"]
async fn the_app_itself_shows_related_items() {
    let indexed = Indexed::with_files(&[("lib.rs", HUB)]).await;
    let rag = indexed.state.rag.as_ref().expect("rag service");
    let related = indexed.related(rag, "hubword").await;
    assert!(!related.is_empty());
}
