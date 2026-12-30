//! A file that the library and a program both have as a module: one text to read, edit and find, and two items with
//! their own links.

use std::sync::Arc;

use ploke_core::{ArcStr, ItemText, RetrievalScope};
use ploke_db::NodeType;
use ploke_rag::{RetrievalStrategy, RrfConfig, TokenBudget};
use ploke_tui::rag::tools::resolve_code_edit_request;
use ploke_tui::rag::utils::{ApplyCodeEditRequest, Edit};
use ploke_tui::tools::code_item_lookup::CodeItemLookup;
use ploke_tui::tools::get_code_edges::{CodeItemEdges, NodeEdgeInfo};
use ploke_tui::tools::{Ctx, Tool};
use uuid::Uuid;

use super::search_after_indexing::Indexed;

const FILES: [(&str, &str); 3] = [
    (
        "lib.rs",
        "pub mod both;\npub struct Save;\npub fn in_library() {}\n",
    ),
    (
        "main.rs",
        "mod both;\npub struct Save;\nfn in_program() {}\nfn main() {}\n",
    ),
    ("both.rs", "pub fn tungsten(_: crate::Save) {}\n"),
];

fn ctx(indexed: &Indexed) -> Ctx {
    Ctx {
        state: Arc::clone(&indexed.state),
        event_bus: Arc::clone(&indexed.event_bus),
        request_id: Uuid::new_v4(),
        parent_id: Uuid::new_v4(),
        call_id: ArcStr::from("shared"),
    }
}

const TUNGSTEN: &str = r#"{"item_name": "tungsten", "file_path": "src/both.rs", "node_kind": "function",
    "module_path": "crate::both"}"#;

#[tokio::test]
async fn the_text_of_a_shared_file_is_read_edited_and_found_once() {
    let indexed = Indexed::with_files(&FILES).await;
    let params = CodeItemLookup::deserialize_params(TUNGSTEN).expect("valid arguments");
    let result = CodeItemLookup::execute(params, ctx(&indexed)).await;
    let content = result.expect("one item").content;
    assert!(content.contains("pub fn tungsten"), "{content}");

    let rag = indexed.state.rag.as_ref().expect("search");
    let strategy = RetrievalStrategy::Sparse { strict: Some(true) };
    let scope = RetrievalScope::LoadedWorkspace;
    let budget = TokenBudget::default();
    let found = rag
        .get_context("tungsten", 5, &budget, &strategy, scope)
        .await;
    let parts = found.expect("a context").parts;
    let shown = parts.iter().filter(|part| part.text.contains("tungsten"));
    assert_eq!(shown.count(), 1, "{parts:?}");

    let request = ApplyCodeEditRequest {
        confidence: None,
        edits: vec![Edit::Canonical {
            file: indexed.root().join("src/both.rs").display().to_string(),
            canon: "crate::both::tungsten".to_string(),
            node_type: NodeType::Function,
            code: "pub fn tungsten() {}".to_string(),
        }],
    };
    let edits = resolve_code_edit_request(&indexed.state, &request).await;
    let edits = edits.expect("one place to edit");
    let [edit] = &edits[..] else {
        panic!("{edits:?}")
    };
    let text = std::fs::read_to_string(&edit.file_path).expect("the file");
    let replaced = &text[edit.start_byte..edit.end_byte];
    assert_eq!(replaced, "pub fn tungsten(_: crate::Save) {}");
}

#[tokio::test]
async fn the_links_of_an_item_in_a_shared_file_are_told_for_each_target() {
    let indexed = Indexed::with_files(&FILES).await;
    let edges = async |arguments: &str| {
        let params = CodeItemEdges::deserialize_params(arguments).expect("valid arguments");
        let result = CodeItemEdges::execute(params, ctx(&indexed)).await;
        let content = result.expect("one item").content;
        serde_json::from_str::<NodeEdgeInfo>(&content).expect("a result")
    };
    let found = edges(TUNGSTEN).await;
    let [other] = &found.other_readings[..] else {
        panic!("{:?}", found.other_readings)
    };
    let mut readings = [
        (&found.target, &found.edge_info),
        (&other.target, &other.edge_info),
    ];
    readings.sort_by_key(|(target, _)| *target);
    assert_eq!(readings[0].0, &["src/lib.rs"]);
    assert_eq!(readings[1].0, &["src/main.rs"]);
    let sources = readings.map(|(_, edges)| edges.iter().map(|edge| edge.source_id).next());
    assert!(sources.iter().all(Option::is_some), "each has edges");
    assert_ne!(sources[0], sources[1], "each has its own");

    // An item with one place says nothing of targets.
    let single = r#"{"item_name": "in_library", "file_path": "src/lib.rs", "node_kind": "function",
        "module_path": "crate"}"#;
    let found = edges(single).await;
    assert!(found.target.is_empty() && found.other_readings.is_empty());
}

/// A macro makes another text in each target. Neither is taken for the other.
#[tokio::test]
async fn a_lookup_of_two_texts_with_one_name_is_refused() {
    let lamp = |text: &str| {
        format!(
            "macro_rules! lamp {{ () => {{ pub fn glow() -> &'static str {{ \"{text}\" }} }} }}\nmod both;\n"
        )
    };
    let main = format!("{}fn main() {{}}\n", lamp("zanzibar"));
    let library = lamp("tungsten");
    let files = [
        ("lib.rs", &library[..]),
        ("main.rs", &main),
        ("both.rs", "lamp! {}\n"),
    ];
    let indexed = Indexed::with_files(&files).await;
    let glow = TUNGSTEN.replace("tungsten", "glow");
    let params = CodeItemLookup::deserialize_params(&glow).expect("valid arguments");
    let result = CodeItemLookup::execute(params, ctx(&indexed)).await;
    let error = result
        .map(|found| found.content)
        .expect_err("two texts")
        .to_string();
    assert!(error.contains("`glow` has 2 different texts"), "{error}");
}

/// Two texts that are ten items each. Ten items of one must not keep the other out of the results.
#[tokio::test]
async fn a_search_finds_as_many_texts_as_were_asked_for() {
    let uses = |file: &str| {
        let uses = (0..10).map(|at| format!("#[path = \"{file}.rs\"]\npub mod {file}{at};\n"));
        uses.collect::<String>()
    };
    let weak = "pub fn weak() { tungsten(); }";
    let lib = [&uses("one"), &uses("two"), weak].concat();
    let same = "pub fn tungsten() -> u8 { 1 }";
    let files = [("lib.rs", &lib[..]), ("one.rs", same), ("two.rs", same)];
    let indexed = Indexed::with_files(&files).await;
    let rag = indexed.state.rag.as_ref().expect("search");
    let scope = RetrievalScope::LoadedWorkspace;
    let files_of = |hits: Vec<(Uuid, f32)>| {
        let ids = hits.iter().map(|(id, _)| *id).collect();
        let items = indexed.state.db.get_item_texts_ordered(ids).expect("items");
        let files = items.iter().map(|item| match item {
            ItemText::InFile(item) => item.file_path.file_stem().expect("a file").to_owned(),
            other => panic!("{other:?}"),
        });
        let mut files: Vec<_> = files
            .map(|name| name.into_string().expect("text"))
            .collect();
        files.sort();
        files
    };

    let keyword = rag.search_bm25_strict(same, 2, scope).await;
    assert_eq!(files_of(keyword.expect("keyword search")), ["one", "two"]);
    let all = rag.search_bm25_strict("tungsten", 10, scope).await;
    assert_eq!(
        files_of(all.expect("keyword search")),
        ["lib", "one", "two"]
    );
    let meaning = rag.search(same, 2, scope).await;
    assert_eq!(
        files_of(meaning.expect("search by meaning")),
        ["one", "two"]
    );
    let both = rag.hybrid_search(same, 2, scope).await.expect("both");
    // Each is found by both searches as the same item, so their ranks add up
    let least = 1.5 * RrfConfig::default().weight_bm25 / RrfConfig::default().k;
    assert!(both.iter().all(|(_, score)| *score > least), "{both:?}");
    assert_eq!(files_of(both), ["one", "two"]);

    let strategy = RetrievalStrategy::Sparse { strict: Some(true) };
    let budget = TokenBudget::default();
    let context = rag.get_context(same, 2, &budget, &strategy, scope).await;
    let parts = context.expect("a context").parts;
    let shown = parts.iter().filter(|part| part.text == same).count();
    assert_eq!(shown, 2, "{parts:?}");
}
