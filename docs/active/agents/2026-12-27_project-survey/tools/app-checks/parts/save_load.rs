//! D1, D2
use super::driver::*;
use std::path::Path;

const LAMPS: &str = r#"
pub struct Lamp;
impl Lamp {
    pub fn glow(&self) -> &'static str { "tungsten" }
}
pub fn plain() -> &'static str { "zanzibar" }
"#;
const KETTLES: &str = r#"
pub struct Kettle;
impl Kettle {
    pub fn boil(&self) -> &'static str { "samovar" }
}
pub fn pour() -> &'static str { "teacup" }
"#;
const GLOW: &str = "pub fn glow(&self) -> &'static str { \"tungsten\" }";
const BOIL: &str = "pub fn boil(&self) -> &'static str { \"samovar\" }";

fn lamps() -> Folder {
    Folder::named("lamps_ws", &[("Cargo.toml", &package("lamps")), ("src/lib.rs", LAMPS)])
}
fn kettles() -> Folder {
    Folder::named("kettles_ws", &[("Cargo.toml", &package("kettles")), ("src/lib.rs", KETTLES)])
}

/// The file that the registry names for the workspace with this folder name.
fn snapshot_of(name: &str) -> Option<std::path::PathBuf> {
    let registry: toml::Value = toml::from_str(&registry_text()).ok()?;
    let entries = registry.get("entries")?.as_array()?;
    let entry = entries.iter().rev().find(|e| {
        e["workspace_name"].as_str() == Some(name)
            && Path::new(e["workspace_root"].as_str().unwrap()).exists()
    })?;
    Some(entry["snapshot_file"].as_str()?.into())
}

/// Every test has folders of the same names, and a name has to be unique in the registry.
fn forget_saved() {
    let _ = std::fs::remove_file(config_folder().join("config/ploke/workspaces.toml"));
}

/// What a user can ask about an item: its code, its neighbours, by word, by meaning, and through the model's search.
async fn answers(s: &Session, file: &Path, owner: &str, name: &str, word: &str, code: &str) -> Vec<String> {
    let module = format!("crate::{owner}");
    let mut wrong = Vec::new();
    match s.lookup("method", &module, name, file).await {
        Ok(found) if found.contains(word) => {}
        other => wrong.push(format!("lookup: {other:?}")),
    }
    match s.edges("method", &module, name, file).await {
        Ok(found) if found.contains(owner) => {}
        other => wrong.push(format!("edges: {other:?}")),
    }
    let words = s.words(word).await;
    if words != [name] {
        wrong.push(format!("word search: {words:?}"));
    }
    let dense = s.dense(code).await;
    if !dense.iter().any(|n| n == name) {
        wrong.push(format!("vector search: {dense:?}"));
    }
    match s.context(word).await {
        Ok(found) if found["context"].to_string().contains(word) => {}
        other => wrong.push(format!("request_code_context: {}", format!("{other:?}").chars().take(300).collect::<String>())),
    }
    wrong
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d1_save_and_load() {
    forget_saved();
    let (lamp, kettle) = (lamps(), kettles());
    let (lamp_file, kettle_file) = (lamp.path("src/lib.rs"), kettle.path("src/lib.rs"));
    let mut first = Session::new(&lamp.1).await;
    note("D1", first.index().await);
    let wrong = answers(&first, &lamp_file, "Lamp", "glow", "tungsten", GLOW).await;
    say("D1.0 answers before saving", wrong.is_empty(), wrong.join("; "));
    let (typed, shown) = first.save().await;
    say("D2 /save db typed", typed && snapshot_of("lamps_ws").is_some(), format!("shown by the typed command: {typed}; {shown}"));
    let mut other = Session::new(&kettle.1).await;
    other.index().await;
    other.save().await;

    // A new start of the program in the same folder.
    let mut second = Session::new(&lamp.1).await;
    let shown = second.type_command("/load workspace lamps_ws").await;
    let wrong = answers(&second, &lamp_file, "Lamp", "glow", "tungsten", GLOW).await;
    say("D1.1 load in a new session", wrong.is_empty() && shown.contains("Success"), format!("{} ## {shown}", wrong.join("; ")));
    note("D1.1", format!("files: {:?}, members {:?}, focus {:?}", second.state.db.get_crate_files("lamps").map(|f| f.len()), second.members().await, second.focus().await));

    // Over another workspace that is open.
    let shown = second.type_command("/load workspace kettles_ws").await;
    let mut wrong = answers(&second, &kettle_file, "Kettle", "boil", "samovar", BOIL).await;
    let old = second.words("tungsten").await;
    if !old.is_empty() {
        wrong.push(format!("word search still finds the workspace that was open before: {old:?}"));
    }
    let old = second.dense(GLOW).await;
    if old.contains(&"glow".to_string()) {
        wrong.push(format!("vector search still finds {old:?}"));
    }
    say("D1.2 load over another workspace", wrong.is_empty(), format!("{} ## {shown}", wrong.join("; ")));

    // After a load, an edit is noticed and searchable.
    kettle.write("src/lib.rs", &KETTLES.replace("samovar", "percolator"));
    let (found, shown) = second.rescan().await;
    let wrong = answers(&second, &kettle_file, "Kettle", "boil", "percolator", &BOIL.replace("samovar", "percolator")).await;
    say("D1.3 edit after a load", wrong.is_empty(), format!("changed {found:?}; {} ## {shown}", wrong.join("; ")));

    // Index again after a load.
    let shown = second.index().await;
    let wrong = answers(&second, &kettle_file, "Kettle", "boil", "percolator", &BOIL.replace("samovar", "percolator")).await;
    say("D1.4 /index after a load", wrong.is_empty(), format!("{} ## {shown}", wrong.join("; ")));
}

/// The first answer of a language model that calls a tool creates tables that a new database does not have.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d1_save_and_load_after_a_tool_call() {
    use ploke_db::observability::{ObservabilityStore, ToolCallReq, Validity};
    forget_saved();
    let lamp = lamps();
    let mut first = Session::new(&lamp.1).await;
    first.index().await;
    let call = ToolCallReq {
        request_id: uuid::Uuid::from_u128(1),
        call_id: "call".into(),
        parent_id: uuid::Uuid::from_u128(2),
        model: "a model".to_string(),
        provider_slug: None,
        tool_name: "read_file".into(),
        args_sha256: "00".to_string(),
        arguments_json: Some("{}".to_string()),
        started_at: Validity { at: 1, is_valid: true },
    };
    first.state.db.record_tool_call_requested(call).expect("a tool call");
    let (_, saved) = first.save().await;
    let mut second = Session::new(&lamp.1).await;
    let shown = second.type_command("/load workspace lamps_ws").await;
    let mut wrong = answers(&second, &lamp.path("src/lib.rs"), "Lamp", "glow", "tungsten", GLOW).await;
    let calls = second.state.db.raw_query("?[id] := *tool_call { call_id: id @ 'NOW' }").map(|r| r.rows.len());
    if !matches!(calls, Ok(1)) {
        wrong.push(format!("the tool call that was saved: {:?}", calls.map_err(|e| e.to_string())));
    }
    say("D1.5 saved after a tool call", wrong.is_empty(), format!("{} ## {saved} ## {shown}", wrong.join("; ")));
}

/// Changes a saved database with Cozo alone.
fn damage(file: &Path, scripts: &[&str]) {
    let db = cozo::DbInstance::new("mem", "", "").unwrap();
    db.restore_backup(file).expect("restore");
    for script in scripts {
        db.run_default(script).expect(script);
    }
    std::fs::remove_file(file).unwrap();
    db.backup_db(file).expect("backup");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d1_load_that_fails() {
    forget_saved();
    let (lamp, kettle) = (lamps(), kettles());
    let lamp_file = lamp.path("src/lib.rs");
    let mut other = Session::new(&kettle.1).await;
    other.index().await;
    other.save().await;
    let file = snapshot_of("kettles_ws").expect("saved");
    let whole = std::fs::read(&file).unwrap();
    let registry = registry_text();
    let no_table = ["::remove method"];
    let other_columns = [
        "?[id, at, name] := *function { id, at, name } :create other { id: Uuid, at: Validity => name: String }",
        "::remove function",
        "::rename other -> function",
    ];
    let more = [":create something_new { id: Int => name: String }"];
    for (label, expected_failure) in [
        ("garbage", true),
        ("truncated", true),
        ("missing file", true),
        ("table missing", true),
        ("table with other columns", true),
        ("unknown table", false),
        ("registry names another embedding set", true),
        ("registry names another member", true),
        ("unknown name", true),
    ] {
        std::fs::write(&file, &whole).unwrap();
        let registry_file = config_folder().join("config/ploke/workspaces.toml");
        std::fs::write(&registry_file, &registry).unwrap();
        let mut name = "kettles_ws";
        match label {
            "garbage" => std::fs::write(&file, b"this is no database").unwrap(),
            "truncated" => std::fs::write(&file, &whole[..whole.len() / 2]).unwrap(),
            "missing file" => std::fs::remove_file(&file).unwrap(),
            "table missing" => damage(&file, &no_table),
            "table with other columns" => damage(&file, &other_columns),
            "unknown table" => damage(&file, &more),
            "registry names another embedding set" => {
                let mut table: toml::Table = toml::from_str(&registry).unwrap();
                table["entries"][0].as_table_mut().unwrap().insert("active_embedding_set_rel".into(), "other_set".into());
                std::fs::write(&registry_file, toml::to_string(&table).unwrap()).unwrap();
            }
            "registry names another member" => {
                let mut table: toml::Table = toml::from_str(&registry).unwrap();
                table["entries"][0]["member_roots"] = toml::Value::Array(vec!["/no/such".into()]);
                std::fs::write(&registry_file, toml::to_string(&table).unwrap()).unwrap();
            }
            _ => name = "no_such_ws",
        }
        // A session of its own for each, with lamps open.
        let mut user = Session::new(&lamp.1).await;
        user.index().await;
        let shown = user.type_command(&format!("/load workspace {name}")).await;
        let mut wrong = Vec::new();
        if !user.is_alive() {
            wrong.push("the app is dead for commands".to_string());
        }
        let told = shown.lines().any(|line| !line.starts_with("Loading snapshot") && !line.starts_with("<<"));
        if expected_failure {
            wrong.extend(answers(&user, &lamp_file, "Lamp", "glow", "tungsten", GLOW).await);
            if !told {
                wrong.push("no error is shown".into());
            }
            if shown.contains("Success") {
                wrong.push("success is shown".into());
            }
            let root = user.state.system.loaded_workspace_root_for_test().await;
            if root.as_deref() != Some(&*lamp.1) {
                wrong.push(format!("open workspace is now {root:?}"));
            }
        } else {
            note("D1.6 unknown table", format!("lookup of boil: {:?}", user.lookup("method", "crate::Kettle", "boil", &kettle.path("src/lib.rs")).await.is_ok()));
        }
        say(&format!("D1.6 failing load: {label}"), wrong.is_empty(), format!("{} ## {shown}", wrong.join("; ")));
        // The same through /load crates
        if ["table missing", "missing file", "unknown name"].contains(&label) {
            let (typed, shown) = user.load_crate(name, "kettles").await;
            let alive = user.is_alive();
            say(&format!("D2 /load crates failing: {label}"), typed && alive && !shown.is_empty(), format!("typed command shows something: {typed}; alive {alive}; {shown}"));
        }
    }
}

mod limits {
    #[repr(C)]
    pub struct Limit { pub soft: u64, pub hard: u64 }
    unsafe extern "C" {
        pub fn signal(number: i32, handler: usize) -> usize;
        pub fn getrlimit(what: i32, limit: *mut Limit) -> i32;
        pub fn setrlimit(what: i32, limit: *const Limit) -> i32;
    }
    /// No file may grow beyond this size, as on a full disk.
    pub fn file_size(bytes: Option<u64>) {
        unsafe {
            signal(25, 1); // SIGXFSZ is ignored, so that the write fails
            let mut now = Limit { soft: 0, hard: 0 };
            assert_eq!(getrlimit(1, &mut now), 0);
            now.soft = bytes.unwrap_or(now.hard);
            assert_eq!(setrlimit(1, &now), 0);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d1_save_that_fails() {
    forget_saved();
    let lamp = lamps();
    let lamp_file = lamp.path("src/lib.rs");
    let mut user = Session::new(&lamp.1).await;
    user.index().await;
    user.save().await;
    let file = snapshot_of("lamps_ws").expect("saved");
    let before = std::fs::read(&file).unwrap();
    note("D1.7", format!("saved database: {} bytes", before.len()));

    limits::file_size(Some(40_000));
    let (_, shown) = user.save().await;
    limits::file_size(None);
    let after = std::fs::read(&file).ok();
    let kept = after.as_ref() == Some(&before);
    let told = shown.contains("rror") || shown.contains("ailed");
    say("D1.7 save on a full disk", kept && told, format!("last one kept: {kept} (now {:?} bytes of {}), told: {told} ## {shown}", after.map(|a| a.len()), before.len()));
    let left: Vec<_> = std::fs::read_dir(file.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name()).collect();
    note("D1.7", format!("files in the folder: {left:?}"));

    let mut next = Session::new(&lamp.1).await;
    let shown = next.type_command("/load workspace lamps_ws").await;
    let wrong = answers(&next, &lamp_file, "Lamp", "glow", "tungsten", GLOW).await;
    say("D1.8 load after the failed save", wrong.is_empty(), format!("{} ## {shown}", wrong.join("; ")));

    // And a later save works again.
    let (_, shown) = user.save().await;
    let mut next = Session::new(&lamp.1).await;
    next.type_command("/load workspace lamps_ws").await;
    let wrong = answers(&next, &lamp_file, "Lamp", "glow", "tungsten", GLOW).await;
    say("D1.9 save after the failed save", wrong.is_empty(), format!("{} ## {shown}", wrong.join("; ")));
}

/// Two packages that are no workspace, indexed one after the other in one session, then saved.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d1_two_packages_in_one_session() {
    forget_saved();
    let (lamp, kettle) = (lamps(), kettles());
    let mut user = Session::new(&lamp.1).await;
    user.index().await;
    user.save().await;
    let shown = user.type_command(&format!("/index start {}", kettle.1.display())).await;
    note("D1.10", format!("index of a second package: {shown}; members {:?}; functions {:?}", user.members().await, user.functions()));
    let (_, saved) = user.save().await;
    let mut next = Session::new(&kettle.1).await;
    let shown = next.type_command("/load workspace kettles_ws").await;
    let wrong = answers(&next, &kettle.path("src/lib.rs"), "Kettle", "boil", "samovar", BOIL).await;
    let refused = saved.contains("not saved");
    say("D1.10 second package saved and loaded", wrong.is_empty() || refused, format!("save refused with a message: {refused}; {} ## {saved} ## {shown}", wrong.join("; ")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d2_commands() {
    forget_saved();
    let two = Folder::named("pair", &[
        ("Cargo.toml", "[workspace]\nmembers = [\"alpha\", \"beta\"]\nresolver = \"2\"\n"),
        ("alpha/Cargo.toml", &package("alpha")),
        ("alpha/src/lib.rs", "pub fn alpha_one() -> &'static str { \"apricot\" }\n"),
        ("beta/Cargo.toml", &package("beta")),
        ("beta/src/lib.rs", "pub fn beta_one() -> &'static str { \"banana\" }\n"),
    ]);
    let mut user = Session::new(&two.1).await;
    let shown = user.type_command("/workspace status").await;
    say("D2 /workspace status, nothing open", !shown.is_empty(), shown);
    user.index().await;
    let (typed, shown) = user.save().await;
    say("D2 /save db", typed && snapshot_of("pair").is_some_and(|f| f.exists()), format!("typed: {typed} ## {shown}"));
    let (typed, shown) = user.status().await;
    say("D2 /workspace status", typed && shown.contains("alpha [fresh]") && shown.contains("beta [fresh]"), format!("typed: {typed} ## {shown}"));
    two.write("beta/src/lib.rs", "pub fn beta_one() -> &'static str { \"blueberry\" }\n");
    let (typed, shown) = user.status().await;
    say("D2 /workspace status after an edit", typed && shown.contains("beta [stale]") && shown.contains("alpha [fresh]"), format!("typed: {typed} ## {shown}"));
    let (typed, shown) = user.update().await;
    let found = user.lookup("function", "crate", "beta_one", &two.path("beta/src/lib.rs")).await;
    let words = user.words("blueberry").await;
    say("D2 /workspace update", typed && words == ["beta_one"] && found.as_ref().is_ok_and(|f| f.contains("blueberry")), format!("typed: {typed}; {words:?} ## {shown}"));
    let (typed, shown) = user.remove("beta").await;
    let members = user.members().await;
    say("D2 /workspace rm", typed && members == ["alpha"] && user.functions() == ["alpha_one"], format!("typed: {typed}; members {members:?}; {:?} ## {shown}", user.functions()));
    let (typed, shown) = user.remove("no_such_crate").await;
    say("D2 /workspace rm of an unknown crate", typed && !shown.is_empty(), format!("typed: {typed} ## {shown}"));
    // The last save of `pair` is by now without beta; save it whole from another session.
    let mut whole = Session::new(&two.1).await;
    whole.index().await;
    whole.save().await;
    let (typed, shown) = user.load_crate("pair", "beta").await;
    let words = user.words("blueberry").await;
    let found = user.lookup("function", "crate", "beta_one", &two.path("beta/src/lib.rs")).await;
    say("D2 /load crates", typed && found.is_ok(), format!("typed: {typed}; members {:?}; functions {:?}; lookup {:?}; word search {words:?} ## {shown}", user.members().await, user.functions(), found.as_ref().err()));
    say("D2 word search after /load crates", words == ["beta_one"], format!("{words:?}; after words(apricot) {:?}", user.words("apricot").await));
    let (typed, shown) = user.load_crate("pair", "nobody").await;
    say("D2 /load crates of an unknown crate", typed && user.is_alive() && !shown.is_empty(), format!("typed: {typed}; alive {} ## {shown}", user.is_alive()));
}

const OLD_ROOT: &str = "/tmp/app-checks-old/lamps_ws";

fn old_folder() -> std::path::PathBuf {
    let root = Path::new(OLD_ROOT);
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("Cargo.toml"), package("lamps")).unwrap();
    std::fs::write(root.join("src/lib.rs"), LAMPS).unwrap();
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/app_checks_data")
}

/// Run on the start only: a database as the program before all changes saved it. It is kept in `tests/app_checks_data`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn old_make() {
    let data = old_folder();
    forget_saved();
    let mut user = Session::new(Path::new(OLD_ROOT)).await;
    user.index().await;
    note("D1.11 make", user.save().await.1);
    std::fs::create_dir_all(&data).unwrap();
    std::fs::copy(snapshot_of("lamps_ws").unwrap(), data.join("old.sqlite")).unwrap();
    std::fs::write(data.join("old.toml"), registry_text()).unwrap();
}

/// A database that the program before all changes saved, with this one's program.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn old_load() {
    let data = old_folder();
    let kettle = kettles();
    let file = config_folder().join("old.sqlite");
    std::fs::copy(data.join("old.sqlite"), &file).unwrap();
    let mut table: toml::Table = toml::from_str(&std::fs::read_to_string(data.join("old.toml")).unwrap()).unwrap();
    table["entries"][0].as_table_mut().unwrap().insert("snapshot_file".into(), file.display().to_string().into());
    let mut user = Session::new(&kettle.1).await;
    user.index().await;
    std::fs::create_dir_all(config_folder().join("config/ploke")).unwrap();
    std::fs::write(config_folder().join("config/ploke/workspaces.toml"), toml::to_string(&table).unwrap()).unwrap();
    let before = std::fs::read(&file).unwrap();
    let shown = user.type_command("/load workspace lamps_ws").await;
    let open = answers(&user, &kettle.path("src/lib.rs"), "Kettle", "boil", "samovar", BOIL).await;
    let loaded = answers(&user, &Path::new(OLD_ROOT).join("src/lib.rs"), "Lamp", "glow", "tungsten", GLOW).await;
    let same = std::fs::read(&file).unwrap() == before;
    say("D1.11 database of the program before the changes", user.is_alive() && (open.is_empty() || loaded.is_empty()) , format!("alive {}; the open workspace still answers: {}; the old one answers: {}; file unchanged {same} ## {shown}", user.is_alive(), open.is_empty(), loaded.is_empty()));
}
