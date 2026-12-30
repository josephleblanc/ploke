//! D6, D9, D10, D12, D13, D14 (items)
use super::driver::*;
use ploke_core::embeddings::{EmbeddingModelId, EmbeddingProviderSlug, EmbeddingSet, EmbeddingShape};
use ploke_embed::indexer::EmbeddingProcessor;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

const SOURCE: &str = "pub mod other;\npub struct Lamp;\nimpl Lamp {\n    pub fn glow(&self) -> &'static str { \"tungsten\" }\n}\npub fn plain() -> &'static str { \"zanzibar\" }\n";
const PLAIN: &str = "pub fn plain() -> &'static str { \"zanzibar\" }";
const EDITED: &str = "pub fn plain() -> &'static str { \"madagascar\" }";
const GLOW: &str = "pub fn glow(&self) -> &'static str { \"tungsten\" }";
const OTHER: &str = "pub struct Vase;\n";

fn lamps() -> Folder {
    Folder::new(&[("Cargo.toml", &package("lamps")), ("src/lib.rs", SOURCE), ("src/other.rs", OTHER)])
}

fn is(found: &[String], wanted: &[&str]) -> bool {
    found.iter().map(|s| s.as_str()).eq(wanted.iter().copied())
}

fn switch(user: &Session, model: &str) -> EmbeddingSet {
    let before = user.state.db.with_active_set(|set| set.clone()).unwrap();
    let set = EmbeddingSet::new(
        EmbeddingProviderSlug::new_from_str("test"),
        EmbeddingModelId::new_from_str(model),
        EmbeddingShape::new_dims_default(384),
    );
    activate(user, set);
    before
}
fn activate(user: &Session, set: EmbeddingSet) {
    user.state.embedder.activate(&user.state.db, set, Arc::new(EmbeddingProcessor::new_mock())).expect("activate");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d6_vector_search_after_changes() {
    let folder = lamps();
    let mut user = Session::new(&folder.1).await;
    user.index().await;
    let dense = user.dense(PLAIN).await;
    say("D6.0 before any edit", is(&dense, &["plain"]), format!("{dense:?}"));

    folder.write("src/lib.rs", &SOURCE.replace("zanzibar", "madagascar"));
    let (_, shown) = user.rescan().await;
    let (old, new, glow) = (user.dense(PLAIN).await, user.dense(EDITED).await, user.dense(GLOW).await);
    say("D6.1 edited: not found by its old code", old.is_empty(), format!("{old:?} ## {shown}"));
    say("D6.2 edited: found by its new code", is(&new, &["plain"]), format!("{new:?}"));
    say("D6.3 the item beside it is still found", is(&glow, &["glow"]), format!("{glow:?}"));

    // A second edit back to the first code, which has been embedded before.
    folder.write("src/lib.rs", SOURCE);
    user.rescan().await;
    let (old, new) = (user.dense(EDITED).await, user.dense(PLAIN).await);
    say("D6.4 edited back", old.is_empty() && is(&new, &["plain"]), format!("by the code before {old:?}, by the code now {new:?}"));

    // Moved to another file.
    folder.write("src/lib.rs", &SOURCE.replace(PLAIN, ""));
    folder.write("src/other.rs", &format!("{OTHER}{PLAIN}\n"));
    user.rescan().await;
    let found = user.dense(PLAIN).await;
    let json = user.context("zanzibar").await;
    let place = json.map(|j| j["context"][0]["file_path"].to_string());
    say("D6.5 moved to another file: found once, there", is(&found, &["plain"]) && place.as_ref().is_ok_and(|p| p.contains("other.rs")), format!("{found:?} {place:?}"));

    // Deleted.
    folder.write("src/other.rs", OTHER);
    let (_, shown) = user.rescan().await;
    let found = user.dense(PLAIN).await;
    say("D6.6 deleted", found.is_empty(), format!("{found:?} ## {shown}"));
    let gone = gone_item(&user, &folder.path("src/other.rs")).await;
    say("D14.4 a deleted item in every query", gone.is_empty(), gone.join("; "));

    // The file deleted with its module.
    folder.write("src/lib.rs", &SOURCE.replace("pub mod other;\n", ""));
    std::fs::remove_file(folder.path("src/other.rs")).unwrap();
    let (_, shown) = user.rescan().await;
    let vase = (user.dense("pub struct Vase;").await, user.words("Vase").await);
    say("D14.5 a deleted file", vase.0.is_empty() && vase.1.is_empty(), format!("{vase:?} ## {shown}"));
    let glow = user.dense(GLOW).await;
    say("D6.7 the rest is still found", is(&glow, &["glow"]), format!("{glow:?}"));
}

async fn gone_item(user: &Session, file: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for (module, file) in [("crate::other", file.to_path_buf()), ("crate", file.with_file_name("lib.rs"))] {
        if user.lookup("function", module, "plain", &file).await.is_ok() {
            found.push(format!("lookup in {module}"));
        }
        if user.edges("function", module, "plain", &file).await.is_ok() {
            found.push(format!("edges in {module}"));
        }
    }
    for word in ["zanzibar", "madagascar"] {
        let words = user.words(word).await;
        if !words.is_empty() {
            found.push(format!("word search {word}: {words:?}"));
        }
        match user.context(word).await {
            Ok(json) if json["context"].to_string().contains(word) => found.push(format!("request_code_context {word}")),
            Ok(_) => {}
            Err(error) => found.push(format!("request_code_context: {error}")),
        }
    }
    found
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d6_two_models() {
    let folder = lamps();
    let mut user = Session::new(&folder.1).await;
    user.index().await;
    let first = switch(&user, "second");
    let shown = user.index().await;
    let found = user.dense(PLAIN).await;
    say("D6.8 second model: found after /index", is(&found, &["plain"]), format!("{found:?} ## {shown}"));
    folder.write("src/lib.rs", &SOURCE.replace("zanzibar", "madagascar"));
    user.rescan().await;
    let (old, new) = (user.dense(PLAIN).await, user.dense(EDITED).await);
    say("D6.9 second model after an edit", old.is_empty() && is(&new, &["plain"]), format!("old code {old:?}, new code {new:?}"));
    activate(&user, first);
    let old = user.dense(PLAIN).await;
    say("D6.10 back to the first model: old code", old.is_empty(), format!("{old:?}"));
    user.index().await;
    let (old, new, glow) = (user.dense(PLAIN).await, user.dense(EDITED).await, user.dense(GLOW).await);
    say("D6.11 the first model after /index", old.is_empty() && is(&new, &["plain"]) && is(&glow, &["glow"]), format!("old code {old:?}, new code {new:?}, glow {glow:?}"));
}

fn many(count: usize) -> String {
    (0..count).map(|i| format!("pub fn item_{i:02}() -> &'static str {{ \"word{i:02}\" }}\npub struct Thing{i:02};\nimpl Thing{i:02} {{ pub fn act_{i:02}(&self) {{}} }}\n")).collect()
}

/// The numbers of the functions `item_..` that a vector search with their code does not find.
async fn not_found(user: &Session, count: usize) -> Vec<usize> {
    let mut missing = Vec::new();
    for i in 0..count {
        let hits = user.dense(&format!("pub fn item_{i:02}() -> &'static str {{ \"word{i:02}\" }}")).await;
        if !hits.contains(&format!("item_{i:02}")) {
            missing.push(i);
        }
    }
    missing
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d9_after_a_failure() {
    const COUNT: usize = 20;
    for (label, from, to) in [("third request refused once", 2, 3), ("first request refused once", 0, 1)] {
        let folder = Folder::new(&[("Cargo.toml", &package("many")), ("src/lib.rs", &many(COUNT))]);
        let service = Embeddings::start().await;
        let mut user = Session::with_embedder(&folder.1, service.processor(8)).await;
        service.refuse(from, to);
        let shown = user.index().await;
        let left = user.unembedded();
        say(&format!("D9.1 {label}: the user is told"), shown.contains("refused by the test") || shown.contains("ailed"), format!("left without embedding: {left} ## {shown}"));
        let shown = user.index().await;
        let (left, missing, words) = (user.unembedded(), not_found(&user, COUNT).await, user.words("word05").await);
        say(&format!("D9.2 {label}: the next /index takes the rest"), left == 0 && missing.is_empty() && words == ["item_05"], format!("left {left}, not found by vector {missing:?}, word search {words:?} ## {shown}"));
        let shown = user.index().await;
        let (left, missing) = (user.unembedded(), not_found(&user, COUNT).await);
        note(&format!("D9.2 {label}"), format!("after a third /index: left {left}, not found {missing:?} ## {shown}"));
    }
    // Fails while it embeds an edit, then another edit.
    let folder = Folder::new(&[("Cargo.toml", &package("many")), ("src/lib.rs", &many(COUNT))]);
    let service = Embeddings::start().await;
    let mut user = Session::with_embedder(&folder.1, service.processor(8)).await;
    user.index().await;
    service.refuse(1, 2);
    folder.write("src/lib.rs", &format!("// moved\n{}", many(COUNT)));
    let (_, shown) = user.rescan().await;
    let left = user.unembedded();
    folder.write("src/lib.rs", &format!("// moved again\n// moved\n{}", many(COUNT)));
    let (_, second) = user.rescan().await;
    let (now, missing, words) = (user.unembedded(), not_found(&user, COUNT).await, user.words("word05").await);
    say("D9.3 failed after an edit: the next edit takes the rest", now == 0 && missing.is_empty() && words == ["item_05"], format!("left after the failure {left}, now {now}, not found {missing:?}, words {words:?} ## {shown} ## {second}"));
}

/// More items than one batch, and a second run in the same session.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d9_more_in_later_runs() {
    let folder = Folder::new(&[("Cargo.toml", &package("many")), ("src/lib.rs", &many(5))]);
    let mut user = Session::new(&folder.1).await;
    user.index().await;
    let mut wrong = Vec::new();
    for count in [20, 45, 46] {
        folder.write("src/lib.rs", &many(count));
        let (_, shown) = user.rescan().await;
        let (left, missing) = (user.unembedded(), not_found(&user, count).await);
        if left != 0 || !missing.is_empty() {
            wrong.push(format!("{count} functions: left {left}, not found {missing:?} ({shown})"));
        }
    }
    say("D9.4 later runs without a failure take everything", wrong.is_empty(), wrong.join("; "));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d10_history() {
    let two = Folder::named("pair", &[
        ("Cargo.toml", "[workspace]\nmembers = [\"alpha\", \"beta\"]\nresolver = \"2\"\n"),
        ("alpha/Cargo.toml", &package("alpha")),
        ("alpha/src/lib.rs", SOURCE),
        ("alpha/src/other.rs", OTHER),
        ("beta/Cargo.toml", &format!("{}[dependencies]\nalpha = {{ path = \"../alpha\" }}\n", package("beta"))),
        ("beta/src/lib.rs", "use alpha::Lamp;\n#[cfg(test)]\nmod tests { #[test] fn t() {} }\npub fn hold<T: Clone>(l: Lamp, t: T) -> Lamp where T: Send { l }\n"),
        ("beta/tests/it.rs", "#[test]\nfn it() {}\n"),
    ]);
    let one = lamps();
    for (label, folder) in [("a package", &one), ("a workspace", &two)] {
        let mut user = Session::new(&folder.1).await;
        user.index().await;
        let first = user.history();
        user.index().await;
        let second = user.history();
        let grown: Vec<_> = second.iter().filter(|(name, rows)| first.get(*name) != Some(rows)).map(|(name, rows)| format!("{name} {} -> {rows}", first.get(name).unwrap_or(&0))).collect();
        say(&format!("D10.1 /index again, {label}"), grown.is_empty(), grown.join(", "));
        user.rescan().await;
        let third = user.history();
        let grown: Vec<_> = third.iter().filter(|(name, rows)| second.get(*name) != Some(rows)).map(|(name, rows)| format!("{name} {} -> {rows}", second.get(name).unwrap_or(&0))).collect();
        say(&format!("D10.2 a rescan without a change, {label}"), grown.is_empty(), grown.join(", "));
        let names: BTreeSet<_> = second.keys().filter(|n| second[*n] > 0).cloned().collect();
        note("D10", format!("{label}: {} tables with rows", names.len()));
    }
    // One function edited: how many tables get new rows, as an extent of what an edit costs.
    let mut user = Session::new(&one.1).await;
    user.index().await;
    let first = user.history();
    one.write("src/lib.rs", &SOURCE.replace("zanzibar", "madagascar"));
    user.rescan().await;
    let second = user.history();
    let grown: Vec<_> = second.iter().filter(|(name, rows)| first.get(*name) != Some(rows)).map(|(name, rows)| format!("{name} {} -> {rows}", first.get(name).unwrap_or(&0))).collect();
    note("D10.3 one function edited", grown.join(", "));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d12_words_of_docs() {
    let source = r#"//! cratedocword
/// structdocword
pub struct Lamp {
    /// fielddocword
    pub watts: u32,
}
/// enumdocword
pub enum Color {
    /// variantdocword
    Red,
    /// variantfieldvariant
    Mixed {
        /// variantfielddocword
        share: u8,
    },
}
/// impldocword
impl Lamp {
    /// methoddocword
    pub fn glow(&self) {}
    /// assocconstdocword
    pub const MAX: u32 = 1;
}
/// traitdocword
pub trait Shine {
    /// traitmethoddocword
    fn shine(&self);
    /// assoctypedocword
    type Out;
}
/// functiondocword
pub fn plain() {}
/// constdocword
pub const LIMIT: u32 = 1;
/// staticdocword
pub static NAME: &str = "";
/// aliasdocword
pub type Alias = Lamp;
/// macrodocword
#[macro_export]
macro_rules! lit { () => {}; }
/// moduledocword
pub mod inner {
    //! innermoduledocword
    pub fn x() {}
}
/// uniondocword
pub union Both { pub a: u8, pub b: i8 }
#[doc = "attributedocword"]
pub fn attr() {}
/** blockdocword */
pub fn block() {}
"#;
    let folder = Folder::new(&[("Cargo.toml", &package("docs")), ("src/lib.rs", source)]);
    let mut user = Session::new(&folder.1).await;
    user.index().await;
    for (word, wanted) in [
        ("fielddocword", vec!["Lamp", "watts"]),
        ("variantdocword", vec!["Color", "Red"]),
        ("variantfielddocword", vec!["Color", "Mixed", "share"]),
        ("impldocword", vec!["Lamp", "glow", "MAX", "impl"]),
        ("methoddocword", vec!["glow"]),
        ("assocconstdocword", vec!["MAX"]),
        ("traitmethoddocword", vec!["shine", "Shine"]),
        ("assoctypedocword", vec!["Out", "Shine"]),
        ("structdocword", vec!["Lamp"]),
        ("enumdocword", vec!["Color"]),
        ("traitdocword", vec!["Shine"]),
        ("functiondocword", vec!["plain"]),
        ("constdocword", vec!["LIMIT"]),
        ("staticdocword", vec!["NAME"]),
        ("aliasdocword", vec!["Alias"]),
        ("macrodocword", vec!["lit"]),
        ("moduledocword", vec!["inner"]),
        ("innermoduledocword", vec!["inner"]),
        ("uniondocword", vec!["Both"]),
        ("attributedocword", vec!["attr"]),
        ("blockdocword", vec!["block"]),
        ("cratedocword", vec![]),
    ] {
        let found = user.words(word).await;
        let context = user.context(word).await.map(|j| j["context"].as_array().unwrap().iter().filter(|c| c.to_string().contains(word)).count());
        let right = if wanted.is_empty() { !found.is_empty() } else { found.iter().any(|f| wanted.contains(&f.as_str())) };
        say(&format!("D12 {word}"), right, format!("word search {found:?}; request_code_context shows the word in {context:?} parts"));
    }
}

fn related(json: &serde_json::Value) -> Vec<String> {
    let parts = json["context"].as_array().unwrap().iter();
    let parts = parts.filter(|part| !part["type_context"].is_null());
    let mut names: Vec<_> = parts.map(|p| p["canon_path"].as_str().unwrap_or("?").to_string()).collect();
    names.sort();
    names
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d13_related_types() {
    let mut source = "pub struct Hub { hubword: u8 }\n".to_string();
    for i in 0..30 {
        source += &format!("pub fn user_{i:02}(a: Hub, b: &Hub, c: Option<Hub>, d: Vec<Hub>) {{}}\npub struct Holder{i:02} {{ a: Hub, b: Box<Hub>, c: Vec<Hub> }}\n");
    }
    let folder = Folder::new(&[("Cargo.toml", &package("hub")), ("src/lib.rs", &source)]);

    // Everything embedded.
    let mut user = Session::new(&folder.1).await;
    user.index().await;
    let json = user.context("hubword").await.expect("search");
    let whole = related(&json);
    note("D13.0 the app itself, all embedded", format!("{} related items shown; note {:?}", whole.len(), json["note"]));
    say("D13.0 related items in the app", !whole.is_empty(), format!("{} shown", whole.len()));
    let whole = user.related_from_new_service("hubword").await.expect("search");
    // 30 functions and 30 structs have the type, and 48 is the limit: each place goes to an item that can be shown.
    let count = |word: &str| whole.iter().filter(|name| name.contains(word)).count();
    let (users, holders) = (count("::user_"), count("::Holder"));
    say("D13.1 limit", users + holders == 48 && whole.len() == 49, format!("{users} functions and {holders} structs of {} related items shown", whole.len() - 1));

    // Nothing embedded: the service refuses while it indexes, and answers the search.
    let service = Embeddings::start().await;
    let mut user = Session::with_embedder(&folder.1, service.processor(8)).await;
    service.refuse(0, 1000);
    let shown = user.index().await;
    service.refuse(0, 0);
    let rebuilt = user.type_command("/bm25 rebuild").await;
    let words = user.words("hubword").await;
    match user.related_from_new_service("hubword").await {
        Ok(bare) => {
            say("D13.2 related items without embeddings are shown", bare.len() == whole.len() && bare.len() > 1, format!("{} shown, {} with embeddings; unembedded {}; words {words:?}; {:?} ## {shown} ## {rebuilt}", bare.len() - 1, whole.len() - 1, user.unembedded(), bare.first()));
        }
        Err(error) => say("D13.2 related items without embeddings are shown", false, format!("{error}; words {words:?} ## {shown}")),
    }

    // A small one: a few related items, some of them just edited while the service refuses.
    let small = "pub struct Hub { hubword: u8 }\npub fn first(a: Option<Hub>) {}\n";
    let folder = Folder::new(&[("Cargo.toml", &package("hub")), ("src/lib.rs", &format!("{small}pub mod more;\n")), ("src/more.rs", "use crate::Hub;\npub fn second(a: Hub) {}\n")]);
    let service = Embeddings::start().await;
    let mut user = Session::with_embedder(&folder.1, service.processor(8)).await;
    user.index().await;
    let before = user.related_from_new_service("hubword").await;
    service.refuse(0, 1000);
    folder.write("src/more.rs", "use crate::Hub;\npub fn second(a: Hub) { let _ = a; }\n");
    let (_, shown) = user.rescan().await;
    service.refuse(0, 0);
    let after = user.related_from_new_service("hubword").await;
    say("D13.3 a related item that was edited and not embedded again", before == after && before.as_ref().is_ok_and(|b| b.len() == 3), format!("before {before:?}, after {after:?} ## {shown}"));

    let folder = Folder::new(&[("Cargo.toml", &package("hub")), ("src/lib.rs", "pub struct Hub { hubword: u8 }\npub struct Holder { a: Hub }\npub enum Either { A(Hub) }\npub fn first(a: Hub) {}\n")]);
    let mut user = Session::new(&folder.1).await;
    user.index().await;
    note("D13.4 no generic type anywhere: related types", format!("{:?}", user.related_from_new_service("hubword").await));
    folder.write("src/lib.rs", "pub struct Hub { hubword: u8 }\npub struct Holder { a: Hub }\npub enum Either { A(Hub) }\npub fn first(a: Option<Hub>) {}\n");
    let mut user = Session::new(&folder.1).await;
    user.index().await;
    note("D13.5 a struct and an enum with the type in a field", format!("{:?}", user.related_from_new_service("hubword").await));
}
