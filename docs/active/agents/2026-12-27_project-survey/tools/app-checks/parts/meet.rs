//! D16 to D25: places where the work of both sides meets. Items made by macros are nomon's; exact related types, safe saving and
//! vectors that go with their text are Wren's.
use super::driver::*;
use super::made::*;
use std::path::Path;

/// The rows of a script, or none if this version does not have the table.
fn count(user: &Session, script: &str) -> Option<usize> {
    user.state.db.raw_query(script).ok().map(|found| found.rows.len())
}

/// Calls and gaps that are stored. `None`: this version does not store them.
fn calls(user: &Session) -> (Option<usize>, Option<usize>) {
    (count(user, "?[id] := *macro_call { id @ 'NOW' }"), count(user, "?[id] := *macro_gap { call_id: id @ 'NOW' }"))
}

/// Vectors of items that are not there, and items that have more than one vector.
fn strays(user: &Session) -> Vec<String> {
    let set = user.state.db.with_active_set(|set| set.rel_name.clone()).unwrap();
    let tables = ["function", "method", "struct", "enum", "union", "trait", "type_alias", "const", "static", "macro", "module", "impl", "import", "assoc_const", "assoc_type"];
    let mut there = std::collections::HashSet::new();
    for table in tables {
        if let Ok(found) = user.state.db.raw_query(&format!("?[id] := *{table} {{ id @ 'NOW' }}")) {
            there.extend(found.rows.iter().map(|row| format!("{:?}", row[0])));
        }
    }
    let rows = user.rows(&format!("?[id, set] := *{set} {{ node_id: id, embedding_set_id: set @ 'NOW' }}"));
    let mut seen = std::collections::HashSet::new();
    let mut wrong = Vec::new();
    for row in rows {
        let id = format!("{:?}", row[0]);
        if !there.contains(&id) {
            wrong.push(format!("vector of the missing item {id}"));
        }
        if !seen.insert(id.clone()) {
            wrong.push(format!("second vector of {id}"));
        }
    }
    wrong.truncate(4);
    wrong
}

fn made(kind: &'static str, module: &'static str, name: &'static str, file: &'static str, word: &'static str) -> Made {
    Made { kind, module, name, file, word }
}

/// The code of all these items is current, and nothing is found by the old bulb.
async fn all_current(user: &Session, root: &Path, items: &[Made], bulb: &str, gone: &[&str], old: &[String]) -> Vec<String> {
    let mut wrong = Vec::new();
    for item in items {
        wrong.extend(found(user, root, item, bulb, item.word).await.0);
    }
    for word in gone {
        let hits = words(user, word).await;
        if !hits.is_empty() {
            wrong.push(format!("word search for the old {word}: {hits:?}"));
        }
    }
    for code in old {
        let hits = dense(user, code).await;
        if !hits.is_empty() {
            wrong.push(format!("vector search for old code: {hits:?}"));
        }
    }
    wrong.extend(strays(user));
    wrong
}

async fn codes(user: &Session, root: &Path, items: &[Made]) -> Vec<String> {
    let mut all = Vec::new();
    for item in items {
        all.push(code(user, root, item).await.map(|(bare, _)| bare).unwrap_or_default());
    }
    all.retain(|code| !code.is_empty());
    all
}

/// A Cargo folder of its own, with the package `lampcrate 1.0.0` as if downloaded.
fn cargo_home(files: &[(&str, &str)]) -> &'static Path {
    let home = config_folder().join("cargo");
    for (file, text) in files {
        let path = home.join("registry/src/index.crates.io-1949cf8c6b5b557f/lampcrate-1.0.0").join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    // Before any thread reads it: the first statement of a test.
    unsafe { std::env::set_var("CARGO_HOME", &home) };
    Box::leak(home.into_boxed_path())
}

const LOCK: &str = "version = 4\n\n[[package]]\nname = \"house\"\nversion = \"0.1.0\"\ndependencies = [\n \"lampcrate\",\n]\n\n[[package]]\nname = \"lampcrate\"\nversion = \"1.0.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"0000000000000000000000000000000000000000000000000000000000000000\"\n";

/// Items of a macro of a downloaded package: indexed, edited, saved, loaded, updated.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d16_macro_of_a_downloaded_package() {
    cargo_home(&[("Cargo.toml", "[package]\nname = \"lampcrate\"\nversion = \"1.0.0\"\nedition = \"2021\"\n"), ("src/lib.rs", MACROS)]);
    let house = "lampcrate::lamp!(porch \"veranda\");\nuse lampcrate::lamp;\nlamp!(gate \"driveway\");\npub fn door() -> &'static str { \"doorword\" }\n";
    let folder = Folder::new(&[
        ("Cargo.toml", &format!("{}[dependencies]\nlampcrate = \"1\"\n", package("house"))),
        ("Cargo.lock", LOCK),
        ("src/lib.rs", house),
    ]);
    let items = [made("function", "crate", "porch", "src/lib.rs", "veranda"), made("function", "crate", "gate", "src/lib.rs", "driveway")];
    let mut user = Session::new(&folder.1).await;
    let shown = user.index().await;
    let wrong = all_current(&user, &folder.1, &items, "tungsten", &[], &[]).await;
    say("D16.1 items of a macro of a downloaded package are found", wrong.is_empty(), format!("{} ## {shown}", wrong.join("; ")));
    note("D16.1", format!("lookup shows {:?}", code(&user, &folder.1, &items[0]).await));
    let answer = edit(&user, &folder.path("src/lib.rs"), "crate::porch", "function", "pub fn changed() {}").await;
    say("D16.2 an edit of one is refused, with the macro named", answer.as_ref().is_err_and(|reason| reason.contains("lamp")), format!("{answer:?}"));

    let (_, saved) = user.save().await;
    let mut next = Session::new(&folder.1).await;
    let shown = next.type_command("/load workspace ws").await;
    let mut wrong = all_current(&next, &folder.1, &items, "tungsten", &[], &[]).await;
    if calls(&next) != calls(&user) {
        wrong.push(format!("calls and gaps {:?}, before {:?}", calls(&next), calls(&user)));
    }
    say("D16.3 the same after save and load", wrong.is_empty(), format!("{} ## {saved} ## {shown}", wrong.join("; ")));
    folder.write("src/lib.rs", &house.replace("veranda", "terrace"));
    let (_, shown) = next.rescan().await;
    let edited = [made("function", "crate", "porch", "src/lib.rs", "terrace"), made("function", "crate", "gate", "src/lib.rs", "driveway")];
    let wrong = all_current(&next, &folder.1, &edited, "tungsten", &["veranda"], &[]).await;
    say("D16.4 call edited after the load", wrong.is_empty(), format!("{} ## {shown}", wrong.join("; ")));
}

/// Made items: the macro is edited in another file, after a load, and edited back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d17_macro_edited_elsewhere() {
    let folder = lamps();
    let mut first = Session::new(&folder.1).await;
    first.index().await;
    let old = codes(&first, &folder.1, &ITEMS).await;
    let before = calls(&first);
    first.save().await;
    let mut user = Session::new(&folder.1).await;
    let shown = user.type_command("/load workspace ws").await;
    say("D17.1 macro calls and gaps after save and load", before.0.is_some_and(|n| n > 0) && calls(&user) == before, format!("before {before:?}, after {:?} ## {shown}", calls(&user)));

    folder.write("src/macros.rs", &MACROS.replace("tungsten", "halogen"));
    let (_, shown) = user.rescan().await;
    let wrong = all_current(&user, &folder.1, &ITEMS, "halogen", &["tungsten"], &old).await;
    say("D17.2 macro edited after a load: all made items are current", wrong.is_empty(), format!("{} ## {shown}", wrong.join("; ")));

    // The same without a save, and then edited back.
    folder.write("src/macros.rs", MACROS);
    let mut user = Session::new(&folder.1).await;
    user.index().await;
    folder.write("src/macros.rs", &MACROS.replace("tungsten", "halogen"));
    user.rescan().await;
    let new = codes(&user, &folder.1, &ITEMS).await;
    let wrong = strays(&user);
    say("D17.3 macro edited: no vector without an item", wrong.is_empty() && !new.is_empty(), format!("{}; items read {}", wrong.join("; "), new.len()));
    folder.write("src/macros.rs", MACROS);
    user.rescan().await;
    let wrong = all_current(&user, &folder.1, &ITEMS, "tungsten", &["halogen"], &new).await;
    say("D17.4 macro edited back: all as at first", wrong.is_empty(), wrong.join("; "));
    let written = (words(&user, "handwritten").await, dense(&user, "pub fn written() -> &'static str { \"handwritten\" }").await);
    say("D17.5 the written item beside them is still found", written.0 == ["written"] && written.1 == ["written"], format!("{written:?}"));

    // A comment before the call moves it; nothing that was made changes.
    folder.write("src/lib.rs", &format!("// moved\n{LIB}"));
    user.rescan().await;
    let wrong = all_current(&user, &folder.1, &ITEMS, "tungsten", &[], &[]).await;
    say("D17.6 call moved by a line above it", wrong.is_empty(), wrong.join("; "));
}

fn lamp_and_house() -> Folder {
    Folder::named("street", &[
        ("Cargo.toml", "[workspace]\nmembers = [\"lamps_pkg\", \"house\", \"other\"]\nresolver = \"2\"\n"),
        ("lamps_pkg/Cargo.toml", &package("lamps_pkg")),
        ("lamps_pkg/src/lib.rs", LIB),
        ("lamps_pkg/src/macros.rs", MACROS),
        ("lamps_pkg/src/room.rs", ROOM),
        ("house/Cargo.toml", &format!("{}[dependencies]\nlamps_pkg = {{ path = \"../lamps_pkg\" }}\n", package("house"))),
        ("house/src/lib.rs", HOUSE),
        // A macro of the same name that makes something else.
        ("other/Cargo.toml", &package("other")),
        ("other/src/lib.rs", "macro_rules! lamp { ($name:ident $word:literal) => { pub fn $name() -> [&'static str; 2] { [\"candle\", $word] } }; }\nlamp!(desk \"cellar\");\n"),
    ])
}
const PORCH: Made = Made { kind: "function", module: "crate", name: "porch", file: "house/src/lib.rs", word: "veranda" };
const CELLAR: Made = Made { kind: "function", module: "crate", name: "desk", file: "other/src/lib.rs", word: "cellar" };

/// Three packages loaded, one in use.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d18_several_packages() {
    let folder = lamp_and_house();
    note_rustc(&folder);
    let mut user = Session::new(&folder.1).await;
    user.index().await;
    user.state.system.set_crate_focus_for_test(folder.path("other")).await;
    let mut wrong = found(&user, &folder.1, &PORCH, "tungsten", "veranda").await.0;
    wrong.extend(found(&user, &folder.1, &CELLAR, "candle", "cellar").await.0);
    say("D18.1 macros of one name in two packages, another package in use", wrong.is_empty(), wrong.join("; "));
    let old = codes(&user, &folder.1, &[PORCH]).await;

    folder.write("lamps_pkg/src/macros.rs", &MACROS.replace("tungsten", "halogen"));
    let (changed, shown) = user.rescan().await;
    let mut wrong = all_current(&user, &folder.1, &[PORCH], "halogen", &["tungsten"], &old).await;
    wrong.extend(found(&user, &folder.1, &CELLAR, "candle", "cellar").await.0);
    say("D18.2 macro of a loaded package edited: the item in the other package is current", wrong.is_empty(), format!("{}; changed {changed:?} ## {shown}", wrong.join("; ")));
    let (_, status) = user.status().await;
    note("D18.2", format!("status after that rescan: {status}"));
    let shown = user.index().await;
    let wrong = all_current(&user, &folder.1, &[PORCH], "halogen", &["tungsten"], &old).await;
    say("D18.3 the same after /index", wrong.is_empty(), format!("{} ## {shown}", wrong.join("; ")));

    // The package of the macro is no longer loaded.
    let before = calls(&user).0;
    let (typed, shown) = user.remove("lamps_pkg").await;
    let mut wrong = found(&user, &folder.1, &PORCH, "halogen", "veranda").await.0;
    wrong.extend(strays(&user));
    let hits = words(&user, "zanzibar").await;
    if !hits.is_empty() {
        wrong.push(format!("word search finds {hits:?} of the removed package"));
    }
    let after = calls(&user).0;
    if after != Some(2) {
        wrong.push(format!("macro calls {before:?} -> {after:?}, two packages with one each are left"));
    }
    say("D18.4 the package with the macro is taken out", wrong.is_empty(), format!("{}; typed {typed} ## {shown}", wrong.join("; ")));
    folder.write("lamps_pkg/src/macros.rs", &MACROS.replace("tungsten", "neonlight"));
    let (changed, shown) = user.rescan().await;
    let (_, status) = user.status().await;
    let wrong = found(&user, &folder.1, &PORCH, "neonlight", "veranda").await.0;
    let told = status.contains("house [stale]") || shown.contains("lamps_pkg");
    say("D18.5 macro edited in a package that is not loaded: current, or the user is told", wrong.is_empty() || told, format!("{}; changed {changed:?} ## {shown} ## {status}", wrong.join("; ")));
    let shown = user.index().await;
    let wrong = found(&user, &folder.1, &PORCH, "neonlight", "veranda").await.0;
    say("D18.6 the same after /index", wrong.is_empty(), format!("{} ## {shown}", wrong.join("; ")));
}

/// A workspace member that is indexed alone uses the macro of its neighbour.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d19_one_member_with_a_path_dependency() {
    let folder = lamp_and_house();
    let mut user = Session::new(&folder.path("house")).await;
    let shown = user.index().await;
    let wrong = found(&user, &folder.1, &PORCH, "tungsten", "veranda").await.0;
    say("D19.1 the macro of a path dependency that is not loaded", wrong.is_empty(), format!("{}; members {:?} ## {shown}", wrong.join("; "), user.members().await));
    let old = codes(&user, &folder.1, &[PORCH]).await;
    folder.write("lamps_pkg/src/macros.rs", &MACROS.replace("tungsten", "halogen"));
    let (changed, shown) = user.rescan().await;
    let (_, status) = user.status().await;
    let wrong = all_current(&user, &folder.1, &[PORCH], "halogen", &["tungsten"], &old).await;
    let told = status.contains("[stale]");
    say("D19.2 that macro edited: current, or status says stale", wrong.is_empty() || told, format!("{}; changed {changed:?} ## {shown} ## {status}", wrong.join("; ")));
    let shown = user.index().await;
    let wrong = all_current(&user, &folder.1, &[PORCH], "halogen", &["tungsten"], &old).await;
    say("D19.3 the same after /index", wrong.is_empty(), format!("{} ## {shown}", wrong.join("; ")));
}

/// Related types between items that are written and items that are made.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d20_related_types() {
    let macros = "#[macro_export]\nmacro_rules! user { ($name:ident $kept:ident $ty:ty) => { pub fn $name(a: $ty) {} pub struct $kept { pub inner: $ty } }; }\n#[macro_export]\nmacro_rules! part { ($name:ident) => { pub struct $name { madeword: u8 } }; }\n";
    let lib = "#[macro_use]\npub mod macros;\npub struct Hub { hubword: u8 }\npub fn by_hand(a: Hub) {}\npub struct KeptByHand { pub inner: Hub }\nuser!(by_macro Kept Hub);\nuser!(in_option KeptOption Option<Hub>);\npart!(Part);\npub fn takes_part(a: Part) {}\npub struct HasPart { part: Vec<Part> }\n";
    let folder = Folder::new(&[("Cargo.toml", &package("hub")), ("src/lib.rs", lib), ("src/macros.rs", macros)]);
    note_rustc(&folder);
    let mut user = Session::new(&folder.1).await;
    user.index().await;
    for (label, word, wanted) in [
        ("D20.1 made functions that use a written type", "hubword", vec!["by_hand", "by_macro", "in_option"]),
        ("D20.2 written functions that use a made type", "madeword", vec!["takes_part"]),
        ("D20.4 written structs with the type in a field", "hubword", vec!["KeptByHand"]),
        ("D20.5 made structs with the type in a field", "hubword", vec!["Kept", "KeptOption"]),
        ("D20.6 written structs with a made type in a field", "madeword", vec!["HasPart"]),
    ] {
        let shown = user.related_from_new_service(word).await;
        let missing: Vec<_> = wanted.iter().filter(|name| !shown.as_ref().is_ok_and(|all| all.iter().any(|path| path.ends_with(&format!("::{name}"))))).collect();
        say(label, missing.is_empty(), format!("missing {missing:?} in {shown:?}"));
    }
    let before = user.related_from_new_service("hubword").await.unwrap_or_default().iter().any(|path| path.ends_with("::by_macro"));
    // The macro makes something else of its argument: no longer related.
    folder.write("src/macros.rs", &macros.replace("(a: $ty)", "(a: u8)"));
    user.rescan().await;
    let shown = user.related_from_new_service("hubword").await;
    let left = |name: &str| shown.as_ref().is_ok_and(|all| all.iter().any(|path| path.ends_with(&format!("::{name}"))));
    say("D20.3 macro edited so that a made function no longer uses the type", before && left("by_hand") && !left("by_macro") && !left("in_option"), format!("{shown:?}"));
}

/// An edit breaks a macro, in two ways, and is undone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d21_undo_of_a_broken_macro() {
    for (label, broken) in [
        ("no longer fits its calls", MACROS.replace("($name:ident $word:literal)", "($name:ident)")),
        ("does not parse", format!("{MACROS}\nmacro_rules! more {{ (")),
        ("makes no items", MACROS.replace("pub fn $name() -> [&'static str; 2] { [\"tungsten\", $word] }", "$name + $word")),
    ] {
        let folder = lamps();
        let mut user = Session::new(&folder.1).await;
        user.index().await;
        let before = calls(&user);
        folder.write("src/macros.rs", &broken);
        let (_, shown) = user.rescan().await;
        let lookup = user.lookup("function", "crate", "desk", &folder.path("src/lib.rs")).await;
        let there = lookup.is_ok();
        let reason = lookup.err().unwrap_or_default();
        let told = shown.contains("lamp") || shown.contains("macros.rs") || shown.contains("macro");
        say(&format!("D21.1 macro {label}: the user is told at once"), told, format!("desk still there: {there}; calls and gaps {:?}, before {before:?} ## {shown}", calls(&user)));
        say(&format!("D21.2 macro {label}: a lookup of the lost item says why"), there || reason.contains("macro") || reason.contains("lamp"), &reason);
        let left = strays(&user);
        say(&format!("D21.3 macro {label}: no vector without an item"), left.is_empty() && before.0.is_some_and(|n| n > 0), left.join("; "));
        folder.write("src/macros.rs", MACROS);
        let (_, shown) = user.rescan().await;
        let mut wrong = all_current(&user, &folder.1, &ITEMS, "tungsten", &[], &[]).await;
        if calls(&user) != before {
            wrong.push(format!("calls and gaps {:?}, before {before:?}", calls(&user)));
        }
        say(&format!("D21.4 macro {label}: undone, all is as before"), wrong.is_empty(), format!("{} ## {shown}", wrong.join("; ")));
    }
}

/// Two packages that are no workspace, indexed in one session; then saved, loaded, updated.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d22_two_packages_in_one_session() {
    let one = Folder::named("one_ws", &[("Cargo.toml", &package("lamps_pkg")), ("src/lib.rs", LIB), ("src/macros.rs", MACROS), ("src/room.rs", ROOM)]);
    let two_macros = MACROS.replace("tungsten", "candle");
    let two = Folder::named("two_ws", &[("Cargo.toml", &package("candles")), ("src/lib.rs", "#[macro_use]\nmod macros;\nlamp!(altar \"chapel\");\n"), ("src/macros.rs", &two_macros)]);
    let altar = made("function", "crate", "altar", "src/lib.rs", "chapel");
    let mut user = Session::new(&one.1).await;
    const WRITTEN: &str = "pub fn written() -> &'static str { \"handwritten\" }";
    user.index().await;
    let before = (words(&user, "handwritten").await, words(&user, "zanzibar").await, dense(&user, WRITTEN).await);
    user.save().await;
    let shown = user.type_command(&format!("/index start {}", two.1.display())).await;
    let wrong = found(&user, &two.1, &altar, "candle", "chapel").await.0;
    say("D22.1 a second package in the same session is found", wrong.is_empty(), format!("{}; members {:?} ## {shown}", wrong.join("; "), user.members().await));
    let after = (words(&user, "handwritten").await, words(&user, "zanzibar").await, dense(&user, WRITTEN).await);
    for (label, before, after) in [
        ("D22.6 the first package is no longer open: its written items are not found by word", before.0, after.0),
        ("D22.7 the first package is no longer open: its made items are not found by word", before.1, after.1),
        ("D22.8 the first package is no longer open: its written items are not found by vector", before.2, after.2),
    ] {
        say(label, !before.is_empty() && after.is_empty(), format!("before {before:?}, after {after:?}; functions {:?}", user.functions()));
    }
    let (_, saved) = user.save().await;

    let mut next = Session::new(&two.1).await;
    let shown = next.type_command("/load workspace two_ws").await;
    let mut wrong = found(&next, &two.1, &altar, "candle", "chapel").await.0;
    wrong.extend(strays(&next));
    let refused = saved.contains("not saved");
    say("D22.2 saved and loaded", wrong.is_empty() || refused, format!("refused with a message: {refused}; {} ## {saved} ## {shown}", wrong.join("; ")));
    let extra: Vec<_> = next.functions().into_iter().filter(|name| name != "altar").collect();
    say("D22.3 the saved file of the second has nothing of the first", (shown.contains("Success") && extra.is_empty()) || refused, format!("{extra:?}"));
    if refused {
        next.index().await;
    }
    two.write("src/macros.rs", &two_macros.replace("candle", "lantern"));
    let (typed, shown) = next.update().await;
    let wrong = all_current(&next, &two.1, &[made("function", "crate", "altar", "src/lib.rs", "chapel")], "lantern", &["candle"], &[]).await;
    say("D22.4 then a macro edited and /workspace update", wrong.is_empty(), format!("{}; typed {typed} ## {shown}", wrong.join("; ")));
    // The first is still whole.
    let mut back = Session::new(&one.1).await;
    let shown = back.type_command("/load workspace one_ws").await;
    let wrong = all_current(&back, &one.1, &ITEMS, "tungsten", &[], &[]).await;
    say("D22.5 the first package, saved before, loads whole", wrong.is_empty(), format!("{} ## {shown}", wrong.join("; ")));
}

/// Each reason for which items are missing: it is stored, and the user hears of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d23_gaps() {
    cargo_home(&[("Cargo.toml", "[package]\nname = \"lampcrate\"\nversion = \"1.0.0\"\nedition = \"2021\"\n"), ("src/lib.rs", "")]);
    let none = "";
    for (gap, name, lib, dependency) in [
        ("NotFound", "nowhere", "nowhere! { pub fn lost() {} }\n", none),
        ("OtherPackage", "thread_local", "thread_local! { pub static LOST: u8 = 1; }\n", none),
        ("NotOnDisk", "one", "absent::one! { lost }\n", "absent = \"1\"\n"),
        ("NotInPackage", "none", "tools::none! { lost }\n", "tools = { path = \"../tools\" }\n"),
        ("Procedural", "build", "derive::build! { lost }\n", "derive = { path = \"../derive\" }\n"),
        ("Definition", "bad", "macro_rules! bad { ($x:nosuch) => { pub fn $x() {} } }\nbad! { lost }\n", none),
        ("Call", "two", "macro_rules! two { ($a:ident $b:ident) => { pub fn $a() {} } }\ntwo! { lost }\n", none),
        ("Items", "sum", "macro_rules! sum { ($a:ident) => { $a + 1 } }\nsum! { lost }\n", none),
        ("TooDeep", "deep", "macro_rules! deep { ($a:ident) => { deep! { $a } } }\ndeep! { lost }\n", none),
        ("Attribute", "make", "macro_rules! make { ($a:ident) => { pub fn $a() {} } }\n#[rustversion::since(1.61)] make! { lost }\n", none),
        ("BuiltIn", "make", "macro_rules! make { ($a:ident) => { pub fn $a() {} } }\n#[coverage(off)] make! { lost }\n", none),
    ] {
        let folder = Folder::new(&[
            ("app/Cargo.toml", &format!("{}[dependencies]\n{dependency}", package("app"))),
            ("app/src/lib.rs", &format!("{lib}pub fn good() -> &'static str {{ \"goodword\" }}\n")),
            ("tools/Cargo.toml", &package("tools")),
            ("tools/src/lib.rs", "pub fn tool() {}\n"),
            ("derive/Cargo.toml", &format!("{}[lib]\nproc-macro = true\n", package("derive"))),
            ("derive/src/lib.rs", "use proc_macro::TokenStream;\n#[proc_macro]\npub fn build(input: TokenStream) -> TokenStream { input }\n"),
        ]);
        let mut user = Session::new(&folder.path("app")).await;
        let shown = user.index().await;
        let stored: Vec<String> = user.state.db.raw_query("?[id, cause] := *macro_gap { call_id: id, cause @ 'NOW' }")
            .map(|found| found.rows.iter().map(|row| row[1].get_str().unwrap_or("?").to_string()).collect())
            .unwrap_or_default();
        let columns = user.state.db.raw_query("::columns macro_gap").map(|c| c.rows.iter().map(|row| row[0].get_str().unwrap_or("?").to_string()).collect::<Vec<_>>());
        say(&format!("D23 gap {gap}: stored"), stored == [gap] || (gap == "Attribute" && stored == ["NotFound"]), format!("{stored:?}; columns {:?}", columns.ok()));
        // The macro itself has to be named. What is not expanded under an attribute is that one. Its cause was `Attribute`
        // and it was written `rustversion::since!` until the package of an attribute macro was looked up.
        let call = match gap {
            "Attribute" => "rustversion::since",
            "BuiltIn" => "#[coverage]",
            _ => &format!("{name}!"),
        };
        say(&format!("D23 gap {gap}: told when indexed"), shown.contains(call), &shown);
        let lookup = user.lookup("function", "crate", "lost", &folder.path("app/src/lib.rs")).await;
        say(&format!("D23 gap {gap}: told by a lookup of a lost item"), lookup.as_ref().is_err_and(|e| e.contains(call)), format!("{lookup:?}"));
        let rest = user.words("goodword").await;
        say(&format!("D23 gap {gap}: the rest is found"), rest == ["good"], format!("{rest:?}"));
    }
}

/// The modules have the word too, since the call stands in them.
async fn desks(user: &Session, word: &str) -> Vec<String> {
    words(user, word).await.into_iter().filter(|name| name == "desk").collect()
}

/// The same call with the same argument in two modules makes equal texts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d24_equal_made_items() {
    let lib = "#[macro_use]\nmod macros;\npub mod left { lamp!(desk \"zanzibar\"); }\npub mod right { lamp!(desk \"zanzibar\"); }\n";
    let folder = Folder::new(&[("Cargo.toml", &package("twins")), ("src/lib.rs", lib), ("src/macros.rs", MACROS)]);
    let mut user = Session::new(&folder.1).await;
    user.index().await;
    let twin = |module| made("function", module, "desk", "src/lib.rs", "zanzibar");
    let bare = code(&user, &folder.1, &twin("crate::left")).await.map(|(bare, _)| bare).unwrap_or("pub fn desk() -> [&'static str; 2] { [\"tungsten\", \"zanzibar\"] }".into());
    let (near, far) = (dense(&user, &bare).await, desks(&user, "zanzibar").await);
    say("D24.1 equal items in two modules are both found", near == ["desk", "desk"] && far == ["desk", "desk"], format!("vector {near:?}, words {far:?}; unembedded {}", user.unembedded()));
    // One of the two goes away.
    folder.write("src/lib.rs", &lib.replace("pub mod right { lamp!(desk \"zanzibar\"); }", "pub mod right {}"));
    user.rescan().await;
    let (near, far) = (dense(&user, &bare).await, desks(&user, "zanzibar").await);
    say("D24.2 one call removed: the other is still found", near == ["desk"] && far == ["desk"], format!("vector {near:?}, words {far:?}"));
    // One of the two changes.
    folder.write("src/lib.rs", &lib.replace("right { lamp!(desk \"zanzibar\")", "right { lamp!(desk \"patagonia\")"));
    user.rescan().await;
    let (near, far, new) = (dense(&user, &bare).await, desks(&user, "zanzibar").await, desks(&user, "patagonia").await);
    say("D24.3 one call changed: each is found by its own text", near == ["desk"] && far == ["desk"] && new == ["desk"], format!("vector {near:?}, words {far:?}, new word {new:?}"));
}

/// Methods that a macro makes for a written type, and written methods for a made type.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d25_owners() {
    let lib = "macro_rules! part { ($name:ident) => { pub struct $name; }; }\nmacro_rules! glow { ($ty:ident $word:literal) => { impl $ty { pub fn glow(&self) -> [&'static str; 2] { [\"tungsten\", $word] } } }; }\npart!(Made);\nimpl Made { pub fn by_hand(&self) -> &'static str { \"handword\" } }\npub struct Written;\nglow!(Written \"writtenword\");\n";
    let folder = Folder::new(&[("Cargo.toml", &package("owners")), ("src/lib.rs", lib)]);
    note_rustc(&folder);
    let file = folder.path("src/lib.rs");
    let mut user = Session::new(&folder.1).await;
    user.index().await;
    let glow = made("method", "crate::Written", "glow", "src/lib.rs", "writtenword");
    let wrong = found(&user, &folder.1, &glow, "tungsten", "writtenword").await.0;
    say("D25.1 a made method of a written type", wrong.is_empty(), wrong.join("; "));
    let lookup = user.lookup("method", "crate::Made", "by_hand", &file).await;
    let edges = user.edges("struct", "crate", "Made", &file).await;
    say("D25.2 a written method of a made type", lookup.is_ok() && edges.as_ref().is_ok_and(|text| text.contains("by_hand")), format!("lookup {:?}, edges {edges:?}", lookup.err()));
    let answer = edit(&user, &file, "crate::Made::by_hand", "method", "pub fn by_hand(&self) -> &'static str { \"otherword\" }").await;
    say("D25.3 that method can be edited", answer.is_ok(), format!("{answer:?}"));
}
