//! D26 to D36: what a user does in a day with an indexed workspace. After each, the rows are compared with those that a
//! new database gets from the same folder.
use super::driver::*;
use ploke_db::Database;
use ploke_tui::parser::{resolve_index_target, run_parse_resolved};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const LIB: &str = "//! Docs of the root.\npub mod other;\npub struct Lamp;\nimpl Lamp {\n    pub fn glow(&self) -> &'static str { \"tungsten\" }\n}\npub fn plain() -> &'static str { \"zanzibar\" }\n";
const OTHER: &str = "pub struct Vase;\npub fn hold(v: Vase) -> Vase { v }\npub fn jar() -> &'static str { \"ceramic\" }\n";

fn lamps() -> Folder {
    Folder::named("lamps", &[("Cargo.toml", &package("lamps")), ("src/lib.rs", LIB), ("src/other.rs", OTHER)])
}

fn function(name: &str, word: &str) -> String {
    format!("pub fn {name}() -> &'static str {{ \"{word}\" }}\n")
}

fn current_rows(db: &Database) -> BTreeMap<String, BTreeSet<String>> {
    let mut rows = BTreeMap::new();
    for relation in db.relations_vec().expect("relations") {
        let derived = ["bm25_doc_meta", "embedding_set", "active_embedding_set", "conversation_turn"];
        if relation.contains(':') || relation.starts_with("emb_") || derived.contains(&relation.as_str()) {
            continue;
        }
        let columns = db.raw_query(&format!("::columns {relation}")).expect("columns").rows;
        let mut columns: Vec<_> = columns.iter().map(|row| row[0].get_str().unwrap().to_string()).collect();
        let all = columns.len();
        columns.retain(|name| name != "at");
        let now = if columns.len() < all { "@ 'NOW'" } else { "" };
        let columns = columns.join(", ");
        let found = db.raw_query(&format!("?[{columns}] := *{relation} {{ {columns} {now} }}")).expect("rows").rows;
        rows.insert(relation, found.iter().map(|row| format!("{row:?}")).collect());
    }
    rows
}

/// Where the session differs from a database that is made now from the same folder: rows, vectors, words.
async fn differences(user: &Session, root: &Path) -> Vec<String> {
    let fresh = Database::init_with_schema().map(std::sync::Arc::new).expect("database");
    let resolved = resolve_index_target(Some(root.to_path_buf()), root).expect("a target");
    if let Err(error) = run_parse_resolved(std::sync::Arc::clone(&fresh), &resolved) {
        return vec![format!("the folder cannot be read: {error}")];
    }
    let (now, wanted) = (current_rows(&user.state.db), current_rows(&fresh));
    let mut found = Vec::new();
    for (table, wanted) in &wanted {
        let empty = BTreeSet::new();
        let now = now.get(table).unwrap_or(&empty);
        let (lost, left) = (wanted.difference(now).count(), now.difference(wanted).count());
        if lost + left > 0 {
            found.push(format!("{table} lacks {lost}, has {left} too many"));
        }
    }
    let missing = user.unembedded();
    if missing > 0 {
        found.push(format!("{missing} items without a vector"));
    }
    found
}

async fn found_words(user: &Session, words: &[(&str, &[&str])]) -> Vec<String> {
    let mut wrong = Vec::new();
    for (word, wanted) in words {
        let found = user.words(word).await;
        if &found.iter().map(String::as_str).collect::<Vec<_>>()[..] != *wanted {
            wrong.push(format!("word search for {word}: {found:?}, not {wanted:?}"));
        }
    }
    wrong
}

async fn wrong_now(user: &Session, root: &Path, words: &[(&str, &[&str])]) -> Vec<String> {
    let mut wrong = differences(user, root).await;
    wrong.extend(found_words(user, words).await);
    wrong
}

fn said(label: &str, wrong: &[String], shown: &str) {
    say(label, wrong.is_empty(), format!("{} ## {shown}", wrong.join("; ")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d26_renamed_and_deleted_files() {
    let folder = lamps();
    let mut user = Session::new(&folder.1).await;
    user.index().await;
    // Renamed together with its `mod` line.
    std::fs::rename(folder.path("src/other.rs"), folder.path("src/second.rs")).unwrap();
    folder.write("src/lib.rs", &LIB.replace("mod other", "mod second"));
    let (_, shown) = user.rescan().await;
    said("D26.1 file renamed with its mod line", &wrong_now(&user, &folder.1, &[("ceramic", &["jar"])]).await, &shown);
    let old = user.lookup("function", "crate::other", "jar", &folder.path("src/other.rs")).await;
    let new = user.lookup("function", "crate::second", "jar", &folder.path("src/second.rs")).await;
    say("D26.2 renamed: lookup by the new place only", old.is_err() && new.is_ok(), format!("old {old:?}, new {new:?}"));
    // Only the file, as when the editor has not saved the other yet.
    std::fs::rename(folder.path("src/second.rs"), folder.path("src/third.rs")).unwrap();
    let (_, shown) = user.rescan().await;
    let wrong = found_words(&user, &[("ceramic", &[]), ("zanzibar", &["plain"])]).await;
    said("D26.3 file renamed without its mod line: its items are gone", &wrong, &shown);
    say("D26.4 the same: the user is told", shown.contains("second"), &shown);
    folder.write("src/lib.rs", &LIB.replace("mod other", "mod third"));
    let (_, shown) = user.rescan().await;
    said("D26.5 then the mod line", &wrong_now(&user, &folder.1, &[("ceramic", &["jar"])]).await, &shown);
    // From `third.rs` to `third/mod.rs`, which changes no name.
    std::fs::create_dir(folder.path("src/third")).unwrap();
    std::fs::rename(folder.path("src/third.rs"), folder.path("src/third/mod.rs")).unwrap();
    let (_, shown) = user.rescan().await;
    said("D26.6 file moved to mod.rs", &wrong_now(&user, &folder.1, &[("ceramic", &["jar"])]).await, &shown);
    std::fs::remove_dir_all(folder.path("src/third")).unwrap();
    let (_, shown) = user.rescan().await;
    say("D26.7 file deleted, mod line left: told", shown.contains("third"), &shown);
    said("D26.8 the same: its items are gone", &found_words(&user, &[("ceramic", &[]), ("zanzibar", &["plain"])]).await, &shown);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d27_another_branch() {
    let write = |folder: &Folder, branch: &str, range: std::ops::Range<usize>| {
        let _ = std::fs::remove_dir_all(folder.path("src"));
        let mods: String = range.clone().map(|i| format!("pub mod m{i};\n")).collect();
        folder.write("src/lib.rs", &mods);
        for i in range {
            // Every third file is the same on both branches
            let word = if i % 3 == 0 { format!("same{i}") } else { format!("{branch}{i}") };
            folder.write(&format!("src/m{i}.rs"), &(function(&format!("in_{i}"), &word) + "pub struct Thing;\n"));
        }
        folder.write("Cargo.toml", &format!("{}[features]\n{branch} = []\n", package("lamps")));
    };
    let folder = Folder::named("lamps", &[]);
    write(&folder, "left", 0..40);
    let mut user = Session::new(&folder.1).await;
    user.index().await;
    write(&folder, "right", 20..60);
    let start = Instant::now();
    let (changed, shown) = user.rescan().await;
    let took = start.elapsed().as_secs_f32();
    let words: &[(&str, &[&str])] = &[("right50", &["in_50"]), ("left5", &[]), ("same21", &["in_21"]), ("left22", &[]), ("right22", &["in_22"])];
    said("D27.1 another branch with 40 other files", &wrong_now(&user, &folder.1, words).await, &format!("{:?} changed, {took:.1} s ## {shown}", changed.map(|c| c.len())));
    write(&folder, "left", 0..40);
    let (_, shown) = user.rescan().await;
    let words: &[(&str, &[&str])] = &[("right50", &[]), ("left5", &["in_5"]), ("left22", &["in_22"]), ("right22", &[])];
    said("D27.2 and back", &wrong_now(&user, &folder.1, words).await, &shown);
}

/// A package with enough items for some requests, and its embedding service.
async fn slow(count: usize) -> (Folder, Embeddings, Session) {
    let items: String = (0..count).map(|i| function(&format!("item_{i:02}"), &format!("word{i:02}"))).collect();
    let folder = Folder::named("lamps", &[("Cargo.toml", &package("lamps")), ("src/lib.rs", &items)]);
    let service = Embeddings::start().await;
    let user = Session::with_embedder(&folder.1, service.processor(4)).await;
    (folder, service, user)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d28_an_edit_while_indexing_runs() {
    let (folder, service, mut user) = slow(40).await;
    service.delay.store(100, Ordering::SeqCst);
    let source = std::fs::read_to_string(folder.path("src/lib.rs")).unwrap();
    user.type_only("/index").await;
    service.wait_for(3).await;
    // Fewer items than were counted at the start of the run
    let edited: String = source.lines().take(20).map(|line| line.replace("word", "edit") + "\n").collect();
    folder.write("src/lib.rs", &edited);
    let first = user.wait_for_quiet().await;
    let (_, shown) = user.rescan().await;
    said("D28.1 edited while /index runs, then a message", &wrong_now(&user, &folder.1, &[("edit05", &["item_05"]), ("word05", &[])]).await, &format!("{first} ## {shown}"));

    let (folder, service, mut user) = slow(40).await;
    service.delay.store(100, Ordering::SeqCst);
    user.type_only("/index").await;
    service.wait_for(3).await;
    folder.write("src/lib.rs", &edited);
    user.scan_only().await;
    let shown = user.wait_for_quiet().await;
    said("D28.2 edited and scanned while /index runs", &wrong_now(&user, &folder.1, &[("edit05", &["item_05"]), ("word05", &[])]).await, &shown);
    say("D28.3 the same: told that items were deleted, and to index again", shown.contains("items were deleted while indexing ran; run `/index` again"), &shown);

    let (folder, service, mut user) = slow(40).await;
    service.delay.store(100, Ordering::SeqCst);
    user.type_only("/index").await;
    service.wait_for(2).await;
    user.type_only("/index").await;
    let shown = user.wait_for_quiet().await;
    let asked = service.requests.load(Ordering::SeqCst);
    said("D28.4 /index typed again while it runs", &wrong_now(&user, &folder.1, &[("word05", &["item_05"])]).await, &shown);
    say("D28.5 the same: nothing is embedded twice", asked <= 10, format!("{asked} requests for 40 items in batches of 4"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d29_two_edits_after_one_another() {
    let (folder, service, mut user) = slow(20).await;
    user.index().await;
    service.delay.store(100, Ordering::SeqCst);
    let source = std::fs::read_to_string(folder.path("src/lib.rs")).unwrap();
    for word in ["second", "third", "fourth"] {
        folder.write("src/lib.rs", &source.replace("word", word));
        user.scan_only().await;
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    let shown = user.wait_for_quiet().await;
    let words: &[(&str, &[&str])] = &[("word05", &[]), ("second05", &[]), ("third05", &[]), ("fourth05", &["item_05"])];
    let mut wrong = wrong_now(&user, &folder.1, words).await;
    for (word, wanted) in [("second", 0), ("third", 0), ("fourth", 1)] {
        let found = user.dense(function("item_05", &format!("{word}05")).trim()).await.iter().filter(|name| *name == "item_05").count();
        if found != wanted && wanted == 1 {
            wrong.push(format!("vector search for {word}05: {found}"));
        }
    }
    said("D29.1 three edits, each scanned at once", &wrong, &shown);
    say("D29.2 the same: no failure is told", !shown.contains("ailed"), &shown);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d30_cancel_and_pause() {
    let (folder, service, mut user) = slow(80).await;
    service.delay.store(100, Ordering::SeqCst);
    user.type_only("/index").await;
    service.wait_for(3).await;
    let shown = user.type_command("/index cancel").await;
    let (left, asked) = (user.unembedded(), service.requests.load(Ordering::SeqCst));
    say("D30.1 /index cancel stops it", left > 40 && asked < 10, format!("{left} of 80 without a vector after {asked} requests ## {shown}"));
    say("D30.2 the user is told that it was cancelled", shown.to_lowercase().contains("cancelled") && !shown.contains("fix the underlying"), &shown);
    said("D30.3 word search works after that", &found_words(&user, &[("word75", &["item_75"])]).await, "");
    let context = user.context("word75").await;
    say("D30.4 the search tool works after that", context.as_ref().is_ok_and(|c| c.to_string().contains("word75")), format!("{:?}", context.map(|c| c["context"].as_array().map(Vec::len))));
    service.delay.store(0, Ordering::SeqCst);
    let shown = user.index().await;
    said("D30.5 the next /index takes the rest", &wrong_now(&user, &folder.1, &[("word75", &["item_75"])]).await, &shown);

    // A second run in one session, cancelled: the items of the first do not count for it.
    let source = std::fs::read_to_string(folder.path("src/lib.rs")).unwrap();
    folder.write("src/lib.rs", &source.replace("word", "again"));
    service.delay.store(100, Ordering::SeqCst);
    user.type_only("/index").await;
    service.wait_for(3).await;
    let shown = user.type_command("/index cancel").await;
    say("D30.6 a later run cancelled: not told as a success", !shown.contains("Succeeded") && user.unembedded() > 40, format!("{} left ## {shown}", user.unembedded()));
    said("D30.7 the same: word search has the edit", &found_words(&user, &[("again75", &["item_75"]), ("word75", &[])]).await, "");
    service.delay.store(0, Ordering::SeqCst);
    user.index().await;

    folder.write("src/lib.rs", &source.replace("word", "third"));
    service.delay.store(50, Ordering::SeqCst);
    user.type_only("/index").await;
    service.wait_for(3).await;
    user.type_only("/index pause").await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    let before = service.requests.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(600)).await;
    let after = service.requests.load(Ordering::SeqCst);
    say("D30.8 /index pause stops the requests", before == after && user.unembedded() > 0, format!("{before} then {after}, {} left", user.unembedded()));
    let shown = user.type_command("/index resume").await;
    said("D30.9 /index resume takes the rest", &wrong_now(&user, &folder.1, &[("third75", &["item_75"])]).await, &shown);
    let shown = user.type_command("/index cancel").await;
    say("D30.10 /index cancel with nothing running says so", shown.contains("othing") || shown.contains("not running") || shown.contains("No index"), &shown);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d31_members_come_and_go() {
    let manifest = |members: &str| format!("[workspace]\nmembers = [{members}]\nresolver = \"2\"\n");
    let folder = Folder::named("some", &[
        ("Cargo.toml", &manifest("\"alpha\", \"beta\"")),
        ("alpha/Cargo.toml", &package("alpha")), ("alpha/src/lib.rs", &function("alpha_one", "alphaword")),
        ("beta/Cargo.toml", &package("beta")), ("beta/src/lib.rs", &function("beta_one", "betaword")),
    ]);
    let mut user = Session::new(&folder.1).await;
    user.index().await;
    folder.write("zeta/Cargo.toml", &package("zeta"));
    folder.write("zeta/src/lib.rs", &function("zeta_one", "zetaword"));
    folder.write("Cargo.toml", &manifest("\"alpha\", \"beta\", \"zeta\""));
    let (_, shown) = user.rescan().await;
    let found = user.words("zetaword").await;
    say("D31.1 member added, then a message: found, or told", found == ["zeta_one"] || shown.contains("zeta"), format!("{found:?} ## {shown}"));
    let (_, again) = user.rescan().await;
    say("D31.7 the same is told once", !again.contains("zeta"), &again);
    let (_, shown) = user.update().await;
    let found = user.words("zetaword").await;
    say("D31.2 /workspace update after that: found, or told", found == ["zeta_one"] || shown.contains("zeta"), format!("{found:?} ## {shown}"));
    let shown = user.index().await;
    said("D31.3 /index after that", &wrong_now(&user, &folder.1, &[("zetaword", &["zeta_one"])]).await, &shown);

    std::fs::remove_dir_all(folder.path("beta")).unwrap();
    folder.write("Cargo.toml", &manifest("\"alpha\", \"zeta\""));
    let (_, shown) = user.rescan().await;
    let found = user.words("betaword").await;
    say("D31.4 member deleted, then a message: gone, or told", found.is_empty() || shown.contains("beta"), format!("{found:?} ## {shown}"));
    folder.write("alpha/src/lib.rs", &function("alpha_one", "alphaedited"));
    let (_, shown) = user.rescan().await;
    said("D31.5 an edit in another member after that is found", &found_words(&user, &[("alphaedited", &["alpha_one"])]).await, &shown);
    let shown = user.index().await;
    said("D31.6 /index after that", &wrong_now(&user, &folder.1, &[("betaword", &[]), ("alphaedited", &["alpha_one"])]).await, &shown);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d32_broken_and_repaired() {
    let folder = lamps();
    let mut user = Session::new(&folder.1).await;
    user.index().await;
    folder.write("src/other.rs", &OTHER.replace("{ v }", "{ v "));
    let (_, shown) = user.rescan().await;
    say("D32.1 saved with a syntax error: the file is named", shown.contains("other.rs"), &shown);
    let lookup = user.lookup("function", "crate", "plain", &folder.path("src/lib.rs")).await;
    let edges = user.edges("function", "crate", "plain", &folder.path("src/lib.rs")).await;
    let context = user.context("zanzibar").await;
    note("D32", format!("while broken: lookup {lookup:?} edges {edges:?} search {context:?}"));
    let told = |answer: Result<String, String>| answer.map_or_else(|e| e.contains("other.rs"), |found| found.contains("zanzibar"));
    say("D32.2 while broken: tools find what is in other files, or name the broken one", told(lookup) && told(context.map(|c| c.to_string())), "");
    folder.write("src/other.rs", &OTHER.replace("ceramic", "porcelain"));
    let (_, shown) = user.rescan().await;
    said("D32.3 repaired with another edit", &wrong_now(&user, &folder.1, &[("porcelain", &["jar"]), ("ceramic", &[])]).await, &shown);
    let lookup = user.lookup("function", "crate::other", "jar", &folder.path("src/other.rs")).await;
    say("D32.4 repaired: tools work again", lookup.is_ok() && user.context("porcelain").await.is_ok(), format!("{lookup:?}"));

    // Broken from the start, then repaired.
    folder.write("src/other.rs", "pub fn broken( {\n");
    let mut user = Session::new(&folder.1).await;
    let shown = user.index().await;
    say("D32.5 /index of a package with a syntax error: the file is named", shown.contains("other.rs"), &shown);
    folder.write("src/other.rs", OTHER);
    let (_, shown) = user.rescan().await;
    note("D32.6", format!("repaired, then a message: {shown}"));
    let shown = user.index().await;
    said("D32.6 repaired, then /index", &wrong_now(&user, &folder.1, &[("ceramic", &["jar"])]).await, &shown);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d33_large_files() {
    let many: String = (0..600).map(|i| function(&format!("item_{i:04}"), &format!("word{i:04}"))).collect();
    let numbers: String = (0..60_000).map(|i| format!("{i}, ")).collect();
    let folder = Folder::named("lamps", &[
        ("Cargo.toml", &package("lamps")),
        ("src/lib.rs", "pub mod many;\npub mod table;\n"),
        ("src/many.rs", &many),
        ("src/table.rs", &format!("pub const TABLE: &[u32] = &[{numbers}];\n{}", function("after", "afterword"))),
    ]);
    // More of them take minutes in a debug build, nearly all of it to put the vectors in their index
    let service = Embeddings::start().await;
    let mut user = Session::with_embedder(&folder.1, service.processor(100)).await;
    let start = Instant::now();
    let shown = user.index().await;
    let took = start.elapsed().as_secs_f32();
    let words: &[(&str, &[&str])] = &[("word0599", &["item_0599"]), ("afterword", &["after"])];
    said("D33.1 a file with 600 functions and one with a table of 0.4 MB", &wrong_now(&user, &folder.1, words).await, &format!("{took:.1} s ## {shown}"));
    let context = user.context("TABLE").await;
    let longest = context.as_ref().map(|c| c["context"].as_array().unwrap().iter().map(|p| p["snippet"].as_str().unwrap_or("").len()).max());
    say("D33.2 the table is shown cut", longest.as_ref().is_ok_and(|l| l.is_some_and(|l| l < 40_000)), format!("{longest:?}"));
    let lookup = user.lookup("const", "crate::table", "TABLE", &folder.path("src/table.rs")).await;
    note("D33.3 length of a lookup of the table", format!("{:?}", lookup.map(|l| l.len())));
    folder.write("src/many.rs", &many.replace("word0599", "edited0599"));
    let start = Instant::now();
    let (_, shown) = user.rescan().await;
    let took = start.elapsed().as_secs_f32();
    said("D33.4 an edit in the large file", &wrong_now(&user, &folder.1, &[("edited0599", &["item_0599"]), ("word0599", &[])]).await, &format!("{took:.1} s ## {shown}"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d34_the_folder_is_moved() {
    let folder = lamps();
    let mut user = Session::new(&folder.1).await;
    user.index().await;
    user.save().await;
    let moved = folder.1.with_file_name("moved");
    std::fs::rename(&folder.1, &moved).unwrap();
    let (_, shown) = user.rescan().await;
    let old = folder.1.display().to_string();
    say("D34.1 moved while open, then a message: told", shown.contains(&old) || shown.contains("Cargo.toml"), &shown);
    say("D34.2 the app goes on", user.is_alive(), "");
    let (_, status) = user.status().await;
    say("D34.3 /workspace status after that is not `fresh`", !status.contains("[fresh]"), &status);
    let context = user.context("zanzibar").await;
    note("D34", format!("search after the move: {context:?}"));
    let shown = user.type_command(&format!("/index start {}", moved.display())).await;
    let found = user.words("zanzibar").await;
    let place = user.lookup("function", "crate", "plain", &moved.join("src/lib.rs")).await;
    say("D34.4 /index start in the new place", found == ["plain"] && place.is_ok(), format!("{found:?} {place:?} ## {shown}"));

    let mut next = Session::new(&moved).await;
    let shown = next.type_command("/load workspace lamps").await;
    say("D34.5 the save of the old place loaded: told that it is gone", shown.contains("not there any more"), &shown);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d35_a_folder_without_a_package() {
    let folder = Folder::named("notes", &[("readme.txt", "no code\n")]);
    let mut user = Session::new(&folder.1).await;
    let shown = user.index().await;
    say("D35.1 /index: told what is missing", shown.contains("Cargo.toml"), &shown);
    for (number, command) in [(2, "/workspace status"), (3, "/workspace update"), (4, "/save db"), (5, "/index pause"), (6, "/workspace rm lamps"), (7, "/index crate lamps")] {
        let shown = user.type_command(command).await;
        say(&format!("D35.{number} {command}: an answer"), !shown.is_empty() && user.is_alive(), &shown);
    }
    let context = user.context("lamp").await;
    say("D35.8 the search tool: an answer that says why", context.as_ref().map_or_else(|e| !e.is_empty(), |c| c.to_string().contains("No indexed")), format!("{context:?}"));
    // The package is made while the app runs, as `cargo new` does.
    folder.write("Cargo.toml", &package("lamps"));
    folder.write("src/lib.rs", LIB);
    folder.write("src/other.rs", OTHER);
    let shown = user.index().await;
    said("D35.9 a package made there, then /index", &wrong_now(&user, &folder.1, &[("zanzibar", &["plain"])]).await, &shown);
    let context = user.context("zanzibar").await;
    say("D35.10 the search tool after that", context.as_ref().is_ok_and(|c| c.to_string().contains("zanzibar")), format!("{context:?}"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d36_no_embedding_service() {
    let (folder, service, mut user) = slow(20).await;
    service.refuse(0, usize::MAX);
    let shown = user.index().await;
    say("D36.1 the service refuses all: told why", shown.contains("refused by the test"), &shown);
    said("D36.2 word search works without vectors", &found_words(&user, &[("word05", &["item_05"])]).await, "");
    let lookup = user.lookup("function", "crate", "item_05", &folder.path("src/lib.rs")).await;
    say("D36.3 lookup works without vectors", lookup.is_ok(), format!("{lookup:?}"));
}
