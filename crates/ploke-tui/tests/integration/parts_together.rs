//! A workspace that is edited several times, with the parts of the pipeline that meet in it: macros, derives, `include!`
//! and what a build script gave Cargo in one member, and their users in others. The app decides what to read again.
//!
//! After each edit the session has the rows, words and vectors of a new index, also after it is saved and loaded.

use std::collections::BTreeSet;
use std::path::Path;

use ploke_core::RetrievalScope;
use ploke_tui::app_state::commands::WorkspaceCmd;
use ploke_tui::app_state::{StateCommand, scan_for_change_for_test};
use ploke_tui::{AppEvent, EventPriority};

use super::load_workspace::{Registry, load, load_crate, run};
use super::rescan_equals_index::{assert_same_rows, assert_same_vectors};
use super::search_after_indexing::Indexed;

const BULB: &str = "#[derive(Clone, Debug, PartialEq)]\npub struct Bulb;";

const PARTS: &str = r#"
#[derive(Clone, Debug, PartialEq)]
pub struct Bulb;
pub trait Shine { fn shine(&self); }
pub fn dark() {}
pub mod deep { #[derive(Clone, Debug, PartialEq)] pub struct Wire; pub struct Rope; }
"#;

/// Edition 2015: `$crate::parts` leads out through an `extern crate`.
const TOOLS: &str = r#"
pub extern crate parts;
#[derive(Clone, Debug, PartialEq)]
pub struct Switch;
#[macro_export]
macro_rules! lamp {
    ($name:ident) => {
        #[derive(Clone, Debug)]
        pub struct $name { pub bulb: $crate::parts::Bulb, pub switch: $crate::Switch }
        impl $crate::parts::Shine for $name { fn shine(&self) {} }
    };
}
#[cfg(bright)]
#[macro_export]
macro_rules! bright { ($name:ident) => { pub struct $name { pub bulb: $crate::parts::Bulb } }; }
#[cfg(not(bright))]
#[macro_export]
macro_rules! bright { ($name:ident) => { pub fn $name() -> &'static str { "tungsten" } }; }
"#;

const BUILD: &str = "fn main() { println!(\"cargo:rustc-check-cfg=cfg(bright)\"); }\n";

const LAMPS: &str = r#"
tools::lamp!(Lamp);
include!("shelves.in");
pub struct Desk { pub lamp: Lamp, pub shelf: Shelf }
"#;

const SHELVES: &str = "pub struct Shelf { pub wire: parts::deep::Wire }\n";

const ROOM: &str = r#"
use lamps::{Lamp, Shelf};
#[derive(Clone)]
pub struct Room<T> { pub lamp: Lamp, pub more: T }
pub struct Hall { pub shelf: Vec<Shelf> }
tools::lamp!(Night);
tools::bright!(Noon);
"#;

struct Session {
    registry: Registry,
    app: Indexed,
}

impl Session {
    async fn new() -> Self {
        let app = Indexed::with_files(&[]).await;
        let root = app.root();
        std::fs::remove_dir_all(root.join("src")).expect("no package at the root");
        let members = "[workspace]\nresolver = \"2\"\nmembers = [\"lamps\", \"parts\", \"room\", \"tools\"]\n";
        write(&root, "Cargo.toml", members);
        for (name, edition, needs, source) in [
            ("lamps", "2021", &["parts", "tools"][..], LAMPS),
            ("parts", "2018", &[], PARTS),
            ("room", "2024", &["lamps", "tools"], ROOM),
            ("tools", "2015", &["parts"], TOOLS),
        ] {
            let needs = needs
                .iter()
                .map(|name| format!("{name} = {{ path = \"../{name}\" }}\n"));
            let needs = needs.collect::<String>();
            let manifest = format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n[dependencies]\n{needs}"
            );
            write(&root, &format!("{name}/Cargo.toml"), &manifest);
            write(&root, &format!("{name}/src/lib.rs"), source);
        }
        write(&root, "lamps/src/shelves.in", SHELVES);
        write(&root, "tools/build.rs", BUILD);
        build(&root);
        let app = app.with_new_state();
        app.index(true).await;
        Self {
            registry: Registry::new().await,
            app,
        }
    }

    /// Looks for changes as the app does, and compares the session with a new index. Then the same after a save and a load.
    async fn check(&self, label: &str) {
        let fresh = self.app.with_new_state();
        fresh.index(true).await;
        self.scan().await;
        assert_same_rows(label, &self.app.state.db, &fresh.state.db);
        self.app.index(false).await;
        assert_same_vectors(label, &self.app.state.db, &fresh.state.db);
        let expected = words(&fresh).await;
        assert_eq!(words(&self.app).await, expected, "{label}");

        let entry = self.registry.save(&self.app).await;
        let loaded = self.app.with_new_state();
        let seen = load(&loaded, &entry).await;
        assert_eq!(seen.done, Some(true), "{label}: {}", seen.text);
        assert_same_rows(
            &format!("{label}, loaded"),
            &loaded.state.db,
            &fresh.state.db,
        );
        assert_eq!(words(&loaded).await, expected, "{label}, loaded");
    }

    async fn scan(&self) {
        let (sender, _receiver) = tokio::sync::oneshot::channel();
        scan_for_change_for_test(&self.app.state, &self.app.event_bus, sender)
            .await
            .expect("scan");
    }

    fn edit(&self, file: &str, old: &str, new: &str) {
        let root = self.app.root();
        let text = std::fs::read_to_string(root.join(file)).expect("the source");
        assert!(text.contains(old), "{text}");
        write(&root, file, &text.replace(old, new));
    }
}

/// The items that keyword search finds for some words.
async fn words(app: &Indexed) -> Vec<BTreeSet<String>> {
    let mut all = Vec::new();
    for word in [
        "Bulb", "Wire", "Rope", "Shelf", "Lamp", "shine", "tungsten", "Noon",
    ] {
        let found = app
            .keyword_hits(word, RetrievalScope::LoadedWorkspace)
            .await;
        all.push(found.into_iter().collect());
    }
    all
}

fn write(root: &Path, file: &str, text: &str) {
    let file = root.join(file);
    std::fs::create_dir_all(file.parent().expect("a folder")).expect("folders");
    std::fs::write(file, text).expect("write file");
}

/// The user builds the workspace, which runs the build script. ploke only reads what is saved then.
pub(super) fn build(root: &Path) {
    let cargo = std::env::var_os("CARGO").expect("the Cargo that runs this test");
    let done = std::process::Command::new(cargo)
        .args(["check", "--offline", "--workspace", "--target-dir"])
        .arg(root.join("target"))
        .current_dir(root)
        .output()
        .expect("cargo starts");
    let told = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "{told}");
}

#[tokio::test]
async fn nothing_changed() {
    Session::new().await.check("nothing").await;
}

#[tokio::test]
async fn an_included_file_changes() {
    let session = Session::new().await;
    session.edit("lamps/src/shelves.in", "deep::Wire", "deep::Rope");
    session.check("another type").await;
    session.edit(
        "lamps/src/shelves.in",
        "pub struct Shelf",
        "/// Holds.\npub struct Shelf",
    );
    session.check("a comment").await;
    let file = session.app.root().join("lamps/src/shelves.in");
    let text = std::fs::read(&file).expect("the file");
    std::fs::remove_file(&file).expect("removed");
    session.check("no file").await;
    std::fs::write(&file, text).expect("written");
    session.check("the file is back").await;
}

#[tokio::test]
async fn a_build_script_gives_another_setting() {
    let session = Session::new().await;
    session.edit(
        "tools/build.rs",
        "fn main() {",
        "fn main() { println!(\"cargo:rustc-cfg=bright\");",
    );
    session.check("not built yet").await;
    build(&session.app.root());
    session.check("built").await;
}

#[tokio::test]
async fn an_item_beside_a_macro_changes() {
    let session = Session::new().await;
    session.edit(
        "tools/src/lib.rs",
        "pub struct Switch;",
        "pub struct Switch; pub struct Plug;",
    );
    session.check("beside the macros").await;
}

#[tokio::test]
async fn edits_in_a_row() {
    let session = Session::new().await;
    let moved =
        "pub use glass::Bulb; mod glass { #[derive(Clone, Debug, PartialEq)] pub struct Bulb; }";
    session.edit("parts/src/lib.rs", BULB, moved);
    session.check("a type moves").await;
    session.edit(
        "tools/src/lib.rs",
        "#[derive(Clone, Debug)]",
        "#[derive(Clone, PartialEq)]",
    );
    session.edit(
        "tools/src/lib.rs",
        "$crate::Switch",
        "$crate::parts::deep::Wire",
    );
    session.check("a macro changes").await;
    session.edit(
        "lamps/src/lib.rs",
        "lamp!(Lamp);",
        "lamp!(Torch); pub use Torch as Lamp;",
    );
    session.check("another name").await;
    session.edit("parts/src/lib.rs", "pub struct Rope;", "");
    session.edit("room/src/lib.rs", "tools::lamp!(Night);", "");
    session.check("items go").await;
    for (file, text) in [
        ("parts", PARTS),
        ("tools", TOOLS),
        ("lamps", LAMPS),
        ("room", ROOM),
    ] {
        write(&session.app.root(), &format!("{file}/src/lib.rs"), text);
    }
    session.check("undone").await;
}

/// What a session needs to follow edits is in the saved file, not only in its memory.
#[tokio::test]
async fn a_loaded_session_follows_edits() {
    let mut session = Session::new().await;
    let entry = session.registry.save(&session.app).await;
    let loaded = session.app.with_new_state();
    let seen = load(&loaded, &entry).await;
    assert_eq!(seen.done, Some(true), "{}", seen.text);
    session.app = loaded;
    session.edit(
        "tools/src/lib.rs",
        "$crate::Switch",
        "$crate::parts::deep::Wire",
    );
    session.edit("lamps/src/shelves.in", "deep::Wire", "deep::Rope");
    session.check("a macro and an included file").await;
}

/// `room` is not there while the macro that it uses, a type that it names and its own file change, and comes back as it was
/// saved before.
#[tokio::test]
async fn a_member_comes_back_after_edits() {
    let session = Session::new().await;
    let entry = session.registry.save(&session.app).await;
    let list = session.registry.folder.path().join("workspaces.toml");
    let files = [&list, &entry.snapshot_file];
    let old = files.map(|file| std::fs::read(file).expect("saved"));
    let remove = WorkspaceCmd::WorkspaceRemove {
        crate_ref: "room".to_string(),
    };
    let seen = run(&session.app, StateCommand::Workspace(remove)).await;
    assert!(
        seen.text.contains("Removed workspace crate 'room'"),
        "{}",
        seen.text
    );
    session.edit(
        "tools/src/lib.rs",
        "$crate::Switch",
        "$crate::parts::deep::Wire",
    );
    session.edit(
        "lamps/src/shelves.in",
        "pub struct Shelf",
        "pub struct Board; pub struct Shelf",
    );
    session.edit(
        "lamps/src/lib.rs",
        "lamp!(Lamp);",
        "lamp!(Torch); pub use Torch as Lamp;",
    );
    session.scan().await;

    // As another session with `room` would have left it.
    for (file, bytes) in files.into_iter().zip(old) {
        std::fs::write(file, bytes).expect("restored");
    }
    let seen = load_crate(&session.app, &entry, "room").await;
    assert!(
        seen.text.contains("Loaded workspace crate 'room'"),
        "{}",
        seen.text
    );
    session.check("back").await;
}

/// Who uses a library names it as its manifest says. Its users change first, as while somebody is typing.
#[tokio::test]
async fn a_library_gets_another_name() {
    let session = Session::new().await;
    session.edit("room/src/lib.rs", "lamps::", "light::");
    session.check("a name that nobody has").await;
    let links = || {
        let script = "?[count(source)] := *crate_context { name: 'room', id: crate @ 'NOW' },
            *struct { name: 'Lamp', id: target @ 'NOW' },
            *outside_user { crate_id: crate, target_id: target, source_id: source @ 'NOW' }";
        let found = session.app.state.db.raw_query(script).expect("links").rows;
        found[0][0].get_int().expect("a count")
    };
    assert_eq!(links(), 0);
    session.edit(
        "lamps/Cargo.toml",
        "[dependencies]",
        "[lib]\nname = \"light\"\n[dependencies]",
    );
    session.check("the library has it").await;
    assert_ne!(links(), 0);
    session.edit("lamps/Cargo.toml", "name = \"light\"\n", "");
    session.edit("room/src/lib.rs", "light::", "lamps::");
    session.check("undone").await;
}

/// The four members have one lock file, and the user reads one message about it.
#[tokio::test]
async fn an_unreadable_lock_file_is_told_once() {
    fn told(events: &mut tokio::sync::broadcast::Receiver<AppEvent>) -> Vec<String> {
        let events = std::iter::from_fn(|| events.try_recv().ok());
        let errors = events.filter_map(|event| match event {
            AppEvent::Error(error) => Some(error.message),
            _ => None,
        });
        errors.filter(|text| text.contains("Cargo.lock")).collect()
    }
    let session = Session::new().await;
    let file = session.app.root().join("Cargo.lock");
    let good = std::fs::read_to_string(&file).expect("the lock file");
    std::fs::write(&file, format!("<<<<<<< HEAD\n{good}")).expect("written");
    let start = format!("Cannot read {}: ", file.display());

    let mut events = session.app.event_bus.subscribe(EventPriority::Background);
    session.scan().await;
    let messages = told(&mut events);
    assert_eq!(messages.len(), 1, "{messages:#?}");
    assert!(messages[0].starts_with(&start), "{messages:#?}");

    let fresh = session.app.with_new_state();
    let mut of_fresh = fresh.event_bus.subscribe(EventPriority::Background);
    fresh.index(true).await;
    assert_eq!(told(&mut of_fresh), messages);

    std::fs::write(&file, good).expect("written");
    session.check("the lock file is whole again").await;
    assert_eq!(told(&mut events), [] as [String; 0]);
}

/// `syn` 1, which reads edition 2015, stopped the whole program at such a string.
#[tokio::test]
async fn a_file_that_a_parser_cannot_take_is_told() {
    fn told(events: &mut tokio::sync::broadcast::Receiver<AppEvent>) -> Vec<String> {
        let events = std::iter::from_fn(|| events.try_recv().ok());
        let errors = events.filter_map(|event| match event {
            AppEvent::Error(error) => Some(error.message),
            _ => None,
        });
        errors.collect()
    }
    let session = Session::new().await;
    let file = session.app.root().join("tools/src/lib.rs");
    let place = format!("needs edition 2021 or later (file: {}:", file.display());
    let (good, wrong) = (
        "pub struct Switch;",
        "pub struct Switch; fn f() { c\"x\"; }",
    );
    session.edit("tools/src/lib.rs", good, wrong);

    let mut events = session.app.event_bus.subscribe(EventPriority::Background);
    let (sender, _receiver) = tokio::sync::oneshot::channel();
    let scan = scan_for_change_for_test(&session.app.state, &session.app.event_bus, sender).await;
    assert!(scan.is_err());
    let messages = told(&mut events);
    assert!(
        messages.iter().any(|text| text.contains(&place)),
        "{messages:#?}"
    );

    let fresh = session.app.with_new_state();
    fresh.index(true).await;
    let failure = fresh
        .state
        .with_system_read(|system| system.last_parse_failure().cloned())
        .await
        .expect("a failure");
    assert!(failure.message.contains(&place), "{}", failure.message);

    session.edit("tools/src/lib.rs", wrong, good);
    session.check("the string is gone").await;
}
