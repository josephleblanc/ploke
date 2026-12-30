//! D15
use super::driver::*;
use ploke_core::{ArcStr, RetrievalScope};
use ploke_tui::app_state::events::SystemEvent;
use ploke_tui::tools::{Ctx, GatCodeEdit, Tool};
use ploke_tui::{AppEvent, EventPriority};
use std::path::Path;
use std::sync::Arc;
use uuid::Uuid;

pub(super) const MACROS: &str = r#"
#[macro_export]
macro_rules! lamp {
    ($name:ident $word:literal) => {
        pub fn $name() -> [&'static str; 2] { ["tungsten", $word] }
    };
}
macro_rules! lamps {
    ($($name:ident $word:literal)*) => { $( lamp!($name $word); )* };
}
macro_rules! stand {
    ($name:ident $word:literal) => {
        pub struct $name;
        impl $name {
            pub fn glow(&self) -> [&'static str; 2] { ["tungsten", $word] }
        }
    };
}
"#;
pub(super) const LIB: &str = r#"#[macro_use]
pub mod macros;
pub mod room;
lamp!(desk "zanzibar");
stand!(Stand "bolivia");
pub fn written() -> &'static str { "handwritten" }
"#;
pub(super) const ROOM: &str = "lamps! {\n    floor \"mongolia\"\n    wall \"patagonia\"\n}\n";
pub(super) const HOUSE: &str = "lamps_pkg::lamp!(porch \"veranda\");\npub fn door() {}\n";

pub(super) struct Made {
    pub(super) kind: &'static str,
    pub(super) module: &'static str,
    pub(super) name: &'static str,
    pub(super) file: &'static str,
    pub(super) word: &'static str,
}

pub(super) const ITEMS: [Made; 4] = [
    Made { kind: "function", module: "crate", name: "desk", file: "src/lib.rs", word: "zanzibar" },
    Made { kind: "method", module: "crate::Stand", name: "glow", file: "src/lib.rs", word: "bolivia" },
    Made { kind: "function", module: "crate::room", name: "floor", file: "src/room.rs", word: "mongolia" },
    Made { kind: "function", module: "crate::room", name: "wall", file: "src/room.rs", word: "patagonia" },
];

/// The names of these items, from whichever table has them.
pub(super) fn names(user: &Session, hits: Vec<(Uuid, f32)>) -> Vec<String> {
    let tables = [
        "function", "method", "struct", "enum", "union", "trait", "type_alias", "const", "static", "macro", "module",
        "assoc_const", "assoc_type",
    ];
    let name = |id: Uuid| {
        for table in tables {
            let script = format!("?[name] := *{table} {{ id, name @ 'NOW' }}, id = to_uuid(\"{id}\")");
            if let Some(row) = user.rows(&script).first() {
                return row[0].get_str().unwrap().to_string();
            }
        }
        format!("<<no item {id}>>")
    };
    hits.into_iter().map(|(id, _)| name(id)).collect()
}

pub(super) async fn words(user: &Session, query: &str) -> Vec<String> {
    let rag = user.state.rag.as_ref().unwrap();
    match rag.search_bm25_strict(query, 10, RetrievalScope::LoadedWorkspace).await {
        Ok(hits) => names(user, hits),
        Err(error) => vec![format!("<<{error}>>")],
    }
}

pub(super) async fn dense(user: &Session, code: &str) -> Vec<String> {
    let rag = user.state.rag.as_ref().unwrap();
    match rag.search(code, 10, RetrievalScope::LoadedWorkspace).await {
        Ok(hits) => names(user, hits),
        Err(error) => vec![format!("<<{error}>>")],
    }
}

/// The code that lookup shows, without lines of comment before it.
pub(super) async fn code(user: &Session, root: &Path, item: &Made) -> Result<(String, String), String> {
    let found = user.lookup(item.kind, item.module, item.name, &root.join(item.file)).await?;
    let json: serde_json::Value = serde_json::from_str(&found).expect("json");
    let shown = json["snippet"].as_str().expect("a snippet").to_string();
    let bare: Vec<_> = shown.lines().skip_while(|line| line.starts_with("//")).collect();
    Ok((bare.join("\n"), shown))
}

/// What is wrong with an item that should be there with these two words, and its code.
pub(super) async fn found(user: &Session, root: &Path, item: &Made, bulb: &str, word: &str) -> (Vec<String>, String) {
    let mut wrong = Vec::new();
    let name = item.name;
    let bare = match code(user, root, item).await {
        Ok((bare, _)) => {
            if !bare.contains(bulb) || !bare.contains(word) || !bare.contains(name) {
                wrong.push(format!("lookup {name} shows other code: {bare}"));
            }
            bare
        }
        Err(error) => {
            wrong.push(format!("lookup {name}: {}", error.chars().take(110).collect::<String>()));
            // What rustc would make of it
            format!("pub fn {name}() -> [&'static str; 2] {{ [\"{bulb}\", \"{word}\"] }}")
        }
    };
    if let Err(error) = user.edges(item.kind, item.module, name, &root.join(item.file)).await {
        wrong.push(format!("edges {name}: {}", error.chars().take(110).collect::<String>()));
    }
    for (query, hits) in [(word, words(user, word).await), (bulb, words(user, bulb).await)] {
        if !hits.iter().any(|hit| hit == name) {
            wrong.push(format!("word search {query} for {name}: {hits:?}"));
        }
    }
    let hits = dense(user, &bare).await;
    if hits != [name] {
        wrong.push(format!("vector search for the code of {name}: {hits:?}"));
    }
    match user.context(word).await {
        Ok(json) => {
            let parts = json["context"].as_array().cloned().unwrap_or_default();
            let mut texts = parts.iter().map(|part| part["snippet"].as_str().unwrap_or_default());
            let has = |text: &str| text.contains(&format!("fn {name}")) && text.contains(bulb) && text.contains(word);
            if !texts.any(has) {
                wrong.push(format!("request_code_context {word}: no part with {name} among {}", parts.len()));
            }
        }
        Err(error) => wrong.push(format!("request_code_context {word}: {}", error.chars().take(110).collect::<String>())),
    }
    (wrong, bare)
}

/// `apply_code_edit` as the language model calls it: whether it was staged, and else the reason that was sent.
pub(super) async fn edit(user: &Session, file: &Path, canon: &str, kind: &str, code: &str) -> Result<String, String> {
    let mut events = user.bus.subscribe(EventPriority::Realtime);
    let ctx = Ctx {
        state: Arc::clone(&user.state),
        event_bus: Arc::clone(&user.bus),
        request_id: Uuid::new_v4(),
        parent_id: Uuid::new_v4(),
        call_id: ArcStr::from("edit"),
    };
    let args = serde_json::json!({"edits": [{"file": file.display().to_string(), "canon": canon, "node_type": kind, "code": code}]});
    let args = args.to_string();
    let params = GatCodeEdit::deserialize_params(&args).map_err(|e| format!("{e:?}"))?;
    match GatCodeEdit::execute(params, ctx).await {
        Ok(result) => Ok(result.content),
        Err(error) => {
            let mut reason = error.to_string();
            while let Ok(event) = events.try_recv() {
                if let AppEvent::System(SystemEvent::ToolCallFailed { error, .. }) = event {
                    reason = error;
                }
            }
            Err(reason)
        }
    }
}

pub(super) fn lamps() -> Folder {
    Folder::new(&[("Cargo.toml", &package("lamps_pkg")), ("src/lib.rs", LIB), ("src/macros.rs", MACROS), ("src/room.rs", ROOM)])
}

/// The code has to be right for rustc, or the test asks for something that is not there.
pub(super) fn note_rustc(folder: &Folder) {
    let mut check = std::process::Command::new("cargo");
    let done = check.args(["check", "--offline", "-q"]).current_dir(&folder.1).output().expect("cargo");
    let _ = std::fs::remove_dir_all(folder.path("target"));
    note("D15.0 rustc takes the code", format!("{} {}", done.status.success(), String::from_utf8_lossy(&done.stderr).chars().take(400).collect::<String>()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d15_made_items() {
    let folder = lamps();
    note_rustc(&folder);
    let mut user = Session::new(&folder.1).await;
    let shown = user.index().await;
    note("D15.0", format!("functions {:?} ## {shown}", user.functions()));
    let mut before = Vec::new();
    for item in &ITEMS {
        let (wrong, code) = found(&user, &folder.1, item, "tungsten", item.word).await;
        say(&format!("D15.1 made item {} is found", item.name), wrong.is_empty(), wrong.join("; "));
        before.push(code);
    }
    let shown = code(&user, &folder.1, &ITEMS[3]).await;
    note("D15.1", format!("lookup shows {shown:?}"));

    // An edit of a made item; and of a written one, to see that the tool works.
    for (item, canon) in ITEMS.iter().zip(["crate::desk", "crate::Stand::glow", "crate::room::floor", "crate::room::wall"]) {
        let file = folder.path(item.file);
        let text = std::fs::read_to_string(&file).unwrap();
        let answer = edit(&user, &file, canon, item.kind, "pub fn changed() {}").await;
        let same = std::fs::read_to_string(&file).unwrap() == text;
        let staged = user.state.proposals.read().await.len();
        let right = same && staged == 0 && answer.as_ref().is_err_and(|reason| reason.contains("macro"));
        say(&format!("D15.2 edit of made item {} is refused with the reason", item.name), right, format!("{answer:?}; file unchanged {same}; staged {staged}"));
    }
    let answer = edit(&user, &folder.path("src/lib.rs"), "crate::written", "function", "pub fn written() {}").await;
    say("D15.3 edit of a written item beside them is staged", answer.is_ok(), format!("{answer:?}"));
    user.state.proposals.write().await.clear();

    // The macro is edited, in a file that has none of the calls.
    folder.write("src/macros.rs", &MACROS.replace("tungsten", "halogen"));
    let (changed, shown) = user.rescan().await;
    note("D15.4", format!("changed {changed:?} ## {shown}; unembedded {}", user.unembedded()));
    for (item, old) in ITEMS.iter().zip(&before) {
        let (mut wrong, _) = found(&user, &folder.1, item, "halogen", item.word).await;
        let hits = dense(&user, old).await;
        if !hits.is_empty() {
            wrong.push(format!("vector search still finds {hits:?} by the code before"));
        }
        say(&format!("D15.4 macro edited: made item {} is current", item.name), wrong.is_empty(), wrong.join("; "));
    }
    let old = words(&user, "tungsten").await;
    say("D15.5 macro edited: nothing is found by its old word", old.is_empty(), format!("{old:?}"));

    // A call is edited, and one is taken away.
    folder.write("src/lib.rs", &LIB.replace("zanzibar", "madagascar").replace("stand!(Stand \"bolivia\");\n", ""));
    user.rescan().await;
    let (mut wrong, _) = found(&user, &folder.1, &ITEMS[0], "halogen", "madagascar").await;
    for word in ["zanzibar", "bolivia"] {
        let hits = words(&user, word).await;
        if !hits.is_empty() {
            wrong.push(format!("word search {word} still finds {hits:?}"));
        }
    }
    if code(&user, &folder.1, &ITEMS[1]).await.is_ok() {
        wrong.push("lookup still finds glow".into());
    }
    say("D15.6 call edited, another call removed", wrong.is_empty(), wrong.join("; "));

    // The macro no longer takes the calls.
    folder.write("src/macros.rs", &MACROS.replace("($name:ident $word:literal)", "($name:ident)"));
    let (_, shown) = user.rescan().await;
    let there = code(&user, &folder.1, &ITEMS[0]).await;
    note("D15.7 macro that no longer fits its calls", format!("lookup of desk {there:?}; words {:?} ## shown: {shown}", words(&user, "madagascar").await));

    // The file of the macro does not parse, and then does again.
    folder.write("src/macros.rs", "macro_rules! lamp { (");
    let (_, shown) = user.rescan().await;
    note("D15.8 file of the macro does not parse", shown);
    folder.write("src/macros.rs", MACROS);
    user.rescan().await;
    let (wrong, _) = found(&user, &folder.1, &ITEMS[0], "tungsten", "madagascar").await;
    say("D15.8 macro repaired: made item is current", wrong.is_empty(), wrong.join("; "));
}

/// What a save and a load make of them, and a second `/index`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d15_saved_and_indexed_again() {
    let folder = lamps();
    let mut user = Session::new(&folder.1).await;
    user.index().await;
    let before = user.history();
    user.index().await;
    let after = user.history();
    let grown: Vec<_> = after.iter().filter(|(name, rows)| before.get(*name) != Some(rows)).map(|(name, rows)| format!("{name} {:?} -> {rows}", before.get(name))).collect();
    note("D15.9 /index again", format!("tables that grew: {grown:?}"));
    let (_, saved) = user.save().await;
    let mut next = Session::new(&folder.1).await;
    let shown = next.type_command("/load workspace ws").await;
    let mut wrong = Vec::new();
    for item in &ITEMS {
        wrong.extend(found(&next, &folder.1, item, "tungsten", item.word).await.0);
    }
    say("D15.10 made items after save and load", wrong.is_empty(), format!("{} ## {saved} ## {shown}", wrong.join("; ")));
}

/// A macro of another package of the workspace.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d15_macro_of_another_package() {
    let folder = Folder::new(&[
        ("Cargo.toml", "[workspace]\nmembers = [\"lamps_pkg\", \"house\"]\nresolver = \"2\"\n"),
        ("lamps_pkg/Cargo.toml", &package("lamps_pkg")),
        ("lamps_pkg/src/lib.rs", LIB),
        ("lamps_pkg/src/macros.rs", MACROS),
        ("lamps_pkg/src/room.rs", ROOM),
        ("house/Cargo.toml", &format!("{}[dependencies]\nlamps_pkg = {{ path = \"../lamps_pkg\" }}\n", package("house"))),
        ("house/src/lib.rs", HOUSE),
    ]);
    note_rustc(&folder);
    let mut user = Session::new(&folder.1).await;
    let shown = user.index().await;
    let porch = Made { kind: "function", module: "crate", name: "porch", file: "house/src/lib.rs", word: "veranda" };
    let (wrong, _) = found(&user, &folder.1, &porch, "tungsten", "veranda").await;
    say("D15.11 item made by a macro of another package", wrong.is_empty(), format!("{} ## {shown}", wrong.join("; ")));
    folder.write("lamps_pkg/src/macros.rs", &MACROS.replace("tungsten", "halogen"));
    user.rescan().await;
    let (wrong, _) = found(&user, &folder.1, &porch, "halogen", "veranda").await;
    say("D15.12 that macro edited: made item is current", wrong.is_empty(), wrong.join("; "));
}
