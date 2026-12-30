//! The docs at the top of a file and those above an impl are found by their words, and shown with their place and
//! without the code below them.

use std::sync::Arc;

use ploke_core::rag_types::RequestCodeContextResult;
use ploke_core::{ArcStr, RetrievalScope};
use ploke_tui::tools::request_code_context::RequestCodeContextGat;
use ploke_tui::tools::{Ctx, Tool};
use uuid::Uuid;

use super::search_after_indexing::Indexed;

const ROOMS: &str = "//! Kitchens and cellars.\npub struct Hall;\n\n/// Prices in guilders.\nimpl Hall {\n    pub fn price() {}\n}\n";

/// What the model gets for a search: file, path and text of each part that has the word.
async fn shown(indexed: &Indexed, word: &str, limit: u32) -> Vec<(String, String, String)> {
    let arguments = serde_json::json!({ "search_term": word, "token_budget_per_result": limit });
    let arguments = arguments.to_string();
    let parameters = RequestCodeContextGat::deserialize_params(&arguments).expect("parameters");
    let context = Ctx {
        state: Arc::clone(&indexed.state),
        event_bus: Arc::clone(&indexed.event_bus),
        request_id: Uuid::new_v4(),
        parent_id: Uuid::new_v4(),
        call_id: ArcStr::from("docs"),
    };
    let found = RequestCodeContextGat::execute(parameters, context).await;
    let found = found.expect("a search").content;
    let found: RequestCodeContextResult = serde_json::from_str(&found).expect("parts");
    let parts = found.context.into_iter().map(|part| {
        let file = part.file_path.as_ref().rsplit('/').next();
        let file = file.expect("a file name").to_string();
        (file, part.canon_path.as_ref().to_string(), part.snippet)
    });
    parts.filter(|(.., text)| text.contains(word)).collect()
}

#[tokio::test]
async fn docs_of_a_file_and_of_an_impl_are_shown_alone() {
    let long = "//! word word word\n".repeat(400);
    let lib = format!("//! Lamps for castles.\n{long}pub mod rooms;\n");
    let indexed = Indexed::with_files(&[("lib.rs", &lib), ("rooms.rs", ROOMS)]).await;
    let part = |file: &str, canon: &str, text: &str| [file, canon, text].map(str::to_string).into();

    assert_eq!(
        shown(&indexed, "cellars", 500).await,
        [part(
            "rooms.rs",
            "crate::rooms",
            "//! Kitchens and cellars."
        )]
    );
    let prices = "// In line 4 of this file.\n/// Prices in guilders.\nimpl Hall";
    assert_eq!(
        shown(&indexed, "guilders", 500).await,
        [part("rooms.rs", "crate::rooms::Hall", prices)]
    );

    // As with code, a hit has no more tokens than were asked for; the app counts four bytes as one
    let castles = shown(&indexed, "castles", 100).await;
    let [(file, canon, text)] = castles.as_slice() else {
        panic!("{castles:?}");
    };
    assert_eq!((file.as_str(), canon.as_str()), ("lib.rs", "crate"));
    assert!(text.starts_with("//! Lamps for castles.\n//! word"));
    assert!((300..=400).contains(&text.len()), "{}", text.len());
}

#[tokio::test]
async fn edited_docs_replace_the_old_ones() {
    let files = [("lib.rs", "pub mod rooms;\n"), ("rooms.rs", ROOMS)];
    let indexed = Indexed::with_files(&files).await;
    let everywhere = RetrievalScope::LoadedWorkspace;
    assert_eq!(indexed.keyword_hits("cellars", everywhere).await, ["rooms"]);
    assert_eq!(indexed.keyword_hits("guilders", everywhere).await, ["Hall"]);

    let edited = ROOMS
        .replace("cellars", "attics")
        .replace("/// Prices in guilders.\n", "");
    indexed.edit(&[("rooms.rs", &edited)]).await;

    assert_eq!(indexed.keyword_hits("attics", everywhere).await, ["rooms"]);
    for old in ["cellars", "guilders"] {
        let found = indexed.keyword_hits(old, everywhere).await;
        assert!(found.is_empty(), "{old}: {found:?}");
    }
}
