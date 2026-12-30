//! Each item of an indexed package, of every kind, written or made by a macro: its own text is what was embedded, what
//! search puts into the context, and what the lookup tool shows. `rows_as_items` in `ploke-db` checks the stage before.

use std::collections::BTreeSet;
use std::sync::Arc;

use cozo::{DataValue, Vector};
use ploke_core::rag_types::ConciseContext;
use ploke_core::{ArcStr, ItemText, RetrievalScope};
use ploke_db::{NodeType, to_uuid};
use ploke_embed::indexer::EmbeddingProcessor;
use ploke_rag::{
    ApproxCharTokenizer, AssemblyPolicy, RagConfig, RagService, RetrievalStrategy, TokenBudget,
    assemble_context,
};
use ploke_tui::tools::code_item_lookup::{CodeItemLookup, LookupParams};
use ploke_tui::tools::get_code_edges::CodeItemEdges;
use ploke_tui::tools::{Ctx, Tool};
use uuid::Uuid;

use super::search_after_indexing::Indexed;

const LIB: &str = r#"
pub mod rooms;
macro_rules! make {
    ($Lamp:ident $glow:ident) => {
        pub struct $Lamp { pub level: u8 }
        impl $Lamp {
            pub const WATTS: u32 = 60;
            pub fn $glow(&self) -> u8 { self.level }
        }
        pub enum Kind { Desk, Floor }
        pub fn sell() -> u8 { 1 }
    };
}

make!(Lamp glow);
"#;
const ROOMS: &str = r#"
pub struct Hall(pub u8);
impl Hall { pub fn enter(&self) -> u8 { self.0 } }
pub trait Shape { const SIDES: usize; type Unit; fn area(&self) -> Self::Unit; }
pub enum Mode { Off, Bright }
pub union Bits { pub whole: u32, half: [u16; 2] }
pub type Halls = Vec<Hall>;
pub const COUNT: usize = 2;
pub static TOTAL: u8 = 0;
pub fn open() -> Hall { Hall(3) }
pub mod attic { pub fn dust() {} }
"#;

#[tokio::test]
async fn every_item_keeps_its_own_text_to_the_end() {
    let indexed = Indexed::with_files(&[("lib.rs", LIB), ("rooms.rs", ROOMS)]).await;
    let (state, db) = (&indexed.state, &indexed.state.db);
    let set = db.with_active_set(|set| set.clone()).expect("the set");
    let source = indexed.source_file.parent().expect("src");
    let mock = EmbeddingProcessor::new_mock();

    let mut kinds = BTreeSet::new();
    let mut made_count = 0;
    for kind in NodeType::primary_and_assoc_nodes() {
        let table = kind.relation_str();
        let outer = if kind.is_assoc() {
            "owner_id"
        } else {
            "module_id"
        };
        let script = format!("?[id] := *{table}{{ id, {outer}: outer @ 'NOW' }}, outer != null");
        for row in db.raw_query(&script).expect("items").rows {
            kinds.insert(table);
            let id = to_uuid(&row[0]).expect("an ID");
            let found = db
                .get_snippet_context_nodes_ordered(vec![id])
                .expect("the item");
            let [(item, paths)] = found.as_slice() else {
                panic!("one item for one ID");
            };
            let (text, note) = match item {
                ItemText::InFile(item) => {
                    let file = std::fs::read_to_string(&item.file_path).expect("the file");
                    (file[item.start_byte..item.end_byte].to_string(), None)
                }
                ItemText::Made(item) => {
                    made_count += 1;
                    let line = LIB.lines().position(|line| line.starts_with("make!"));
                    let line = line.expect("the call") + 1;
                    let note = format!("// Made by `make!` in line {line} of this file.");
                    (item.text.clone(), Some(note))
                }
                ItemText::Docs(item) => {
                    panic!("no item of these kinds is found by its docs alone: {item:?}")
                }
            };
            assert!(text.contains(item.name()), "{}: {text}", paths.canon);
            // A made text comes with a note above it
            let is_shown = |shown: &str| match &note {
                None => shown == text,
                Some(note) => shown.starts_with(note.as_str()) && shown.ends_with(&text),
            };

            let script = format!(
                "?[vector] := *{}{{ node_id, vector @ 'NOW' }}, node_id = to_uuid(\"{id}\")",
                set.rel_name
            );
            let stored = db.raw_query(&script).expect("the vector").rows;
            assert_eq!(stored.len(), 1, "vectors of {}", paths.canon);
            let vector = mock
                .generate_embeddings(vec![text.clone()])
                .await
                .expect("a vector");
            let DataValue::Vec(Vector::F32(stored)) = &stored[0][0] else {
                panic!("no vector: {:?}", stored[0][0]);
            };
            assert!(
                stored.iter().eq(&vector[0]),
                "{} has the vector of another text",
                paths.canon
            );

            let context = assemble_context(
                "",
                &[(id, 0.5)],
                &TokenBudget::default(),
                &AssemblyPolicy::default(),
                &ApproxCharTokenizer,
                db,
                &state.io_handle,
            )
            .await;
            let parts = context.expect("a context").parts;
            assert_eq!(parts.len(), 1, "{}", paths.canon);
            assert_eq!((parts[0].id, parts[0].score), (id, 0.5));
            assert_eq!(parts[0].canon_path.as_ref(), paths.canon);
            assert_eq!(parts[0].file_path.as_ref(), paths.file);
            assert!(
                is_shown(&parts[0].text),
                "{}: {}",
                paths.canon,
                parts[0].text
            );

            let rag = state.rag.as_ref().expect("rag service");
            let hits = rag.search_bm25_strict(item.name(), 20, RetrievalScope::LoadedWorkspace);
            let hits = hits.await.expect("keyword search");
            assert!(
                hits.iter().any(|(hit, _)| *hit == id),
                "{} is not found",
                paths.canon
            );

            let (module, name) = paths.canon.rsplit_once("::").expect("a path");
            let file = item
                .file_path()
                .strip_prefix(source.parent().expect("the package"));
            let file = file.expect("a file of the package").display().to_string();
            let params = LookupParams {
                item_name: name.into(),
                file_path: file.clone().into(),
                node_kind: table.into(),
                module_path: module.into(),
            };
            let ctx = Ctx {
                state: Arc::clone(state),
                event_bus: Arc::clone(&indexed.event_bus),
                request_id: Uuid::new_v4(),
                parent_id: Uuid::new_v4(),
                call_id: ArcStr::from("lookup"),
            };
            let result = CodeItemLookup::execute(params, ctx).await;
            let content = result
                .unwrap_or_else(|e| panic!("{}: {e}", paths.canon))
                .content;
            let shown: ConciseContext = serde_json::from_str(&content).expect("a result");
            assert_eq!(shown.id, id);
            assert_eq!(shown.canon_path.as_ref(), paths.canon);
            assert_eq!(shown.file_path.as_ref(), file);
            assert!(
                is_shown(&shown.snippet),
                "{}: {}",
                paths.canon,
                shown.snippet
            );
        }
    }
    let all = NodeType::primary_and_assoc_nodes().map(|kind| kind.relation_str());
    assert_eq!(kinds, BTreeSet::from(all));
    assert_eq!(
        made_count, 5,
        "a struct, a const, a method, an enum and a function"
    );
}

/// An item that comes with a hit says which hit, and over how many steps of types.
#[tokio::test]
async fn an_item_beside_a_hit_says_how_far_it_is() {
    let lib =
        "pub struct Hall;\npub struct Attic;\npub fn unscrew(_: Hall) -> Option<Attic> { None }\n";
    let indexed = Indexed::with_files(&[("lib.rs", lib)]).await;
    // The service of the app decides once, before there is anything in the database, that it has no types to follow
    let state = &indexed.state;
    let (db, embedder) = (Arc::clone(&state.db), Arc::clone(&state.embedder));
    let rag = RagService::new_rebuilt(db, embedder, state.io_handle.clone(), RagConfig::default());
    let rag = rag.expect("rag service");
    let strategy = RetrievalStrategy::Sparse { strict: Some(true) };
    let scope = RetrievalScope::LoadedWorkspace;
    let budget = TokenBudget::default();
    let context = rag.get_context("unscrew", 1, &budget, &strategy, scope);
    let parts = context.await.expect("a context").parts;
    let part = |name: &str| {
        let path = format!("crate::{name}");
        parts
            .iter()
            .find(|part| part.canon_path.as_ref() == path)
            .unwrap_or_else(|| panic!("no {name}"))
    };
    let hit = part("unscrew");
    assert!(hit.type_context.is_none());
    for (name, distance) in [("Hall", 1), ("Attic", 2)] {
        let found = part(name).type_context.expect("why it is here");
        assert_eq!(
            (found.seed_id, found.distance),
            (hit.id, distance),
            "{name}"
        );
    }
}

/// The lookup of a large item, as `(text of the item, note below it)`.
async fn cut_lookup(indexed: &Indexed, name: &str, end: &str) -> (String, String) {
    let ctx = || Ctx {
        state: Arc::clone(&indexed.state),
        event_bus: Arc::clone(&indexed.event_bus),
        request_id: Uuid::new_v4(),
        parent_id: Uuid::new_v4(),
        call_id: ArcStr::from("lookup"),
    };
    let params = || LookupParams {
        item_name: name.to_string().into(),
        file_path: "src/lib.rs".into(),
        node_kind: "const".into(),
        module_path: "crate".into(),
    };
    let lookup = CodeItemLookup::execute(params(), ctx()).await;
    let lookup = lookup.expect("the item").content;
    let shown: ConciseContext = serde_json::from_str(&lookup).expect("a result");
    let args = serde_json::to_string(&serde_json::json!({
        "item_name": name, "file_path": "src/lib.rs", "node_kind": "const", "module_path": "crate",
    }));
    let args = args.expect("arguments");
    let params = CodeItemEdges::deserialize_params(&args).expect("parameters");
    let edges = CodeItemEdges::execute(params, ctx()).await;
    let edges = edges.expect("the item").content;
    let edges: serde_json::Value = serde_json::from_str(&edges).expect("a result");
    assert_eq!(edges["node_info"]["snippet"], shown.snippet.as_str());

    assert!(shown.snippet.len() < 33 * 1024, "{}", shown.snippet.len());
    assert!(!shown.snippet.contains(end));
    let (text, note) = shown.snippet.split_once("\n// Cut here: ").expect("a note");
    (text.to_string(), note.to_string())
}

#[tokio::test]
async fn a_large_item_is_cut_and_says_where_to_read_on() {
    let rows: String = (0..5000).map(|row| format!("    {row},\n")).collect();
    let table = format!("pub const TABLE: [u32; 5000] = [\n{rows}];");
    let line = format!("pub const LINE: &str = \"{}\";", "ab ".repeat(20_000));
    let made = format!(
        "macro_rules! make {{ () => {{ pub const MADE: [u32; 5000] = [{}]; }} }}\nmake!();",
        rows.replace('\n', "")
    );
    let lib = format!("pub struct Hall;\n\n{table}\n{line}\n{made}\n");
    let indexed = Indexed::with_files(&[("lib.rs", &lib)]).await;

    let (text, note) = cut_lookup(&indexed, "TABLE", "4999").await;
    let start = note.split_once("`start_line` ").expect("a line").1;
    let start: usize = start
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .expect("a number");
    let rest: Vec<_> = lib.lines().skip(start - 1).collect();
    assert_eq!(
        format!("pub struct Hall;\n\n{text}\n{}\n", rest.join("\n")),
        lib
    );

    // No whole line of it fits
    let (text, note) = cut_lookup(&indexed, "LINE", "\";").await;
    assert!(line.starts_with(&text) && text.len() > 32_000);
    let place = lib.lines().position(|one| one == line).expect("the line") + 1;
    assert!(
        note.contains(&format!("`start_line` {place} and a larger `max_bytes`")),
        "{note}"
    );

    let (text, note) = cut_lookup(&indexed, "MADE", "4999").await;
    assert!(text.starts_with("// Made by `make!`"), "{text:.80}");
    assert!(note.contains("No file has the rest"), "{note}");
}
