//! Whose code names an item, and what the code of an item names, also in other members of a workspace.

use std::path::Path;

use ploke_db::code_uses::{CodeUse, Unlinked, UnlinkedName, users_of, users_of_path, uses_of};
use ploke_db::{Database, to_uuid};
use tempfile::TempDir;
use uuid::Uuid;

use super::links_between_packages::{assert_like_new, index, store, write};

const CORE: &str = "\
pub mod light {
    pub struct Lamp { pub on: bool }
    impl Lamp {
        pub fn new() -> Self { Lamp { on: true } }
        pub fn glow(&self) {}
    }
    impl Default for Lamp { fn default() -> Self { Self::new() } }
    pub struct Cord(pub u8);
    pub enum Mode { Off, Dim(u8) }
    impl Mode { pub const TOP: u8 = 1; }
    pub type Lantern = Lamp;
    pub trait Shine { fn shine(&self) {} }
    pub const MAX: u8 = 1;
    pub fn glow() {}
}
pub mod prelude { pub use crate::light::*; }
pub fn here() { light::glow(); }
";

const MIDDLE: &str = "\
pub use core_lib;
pub use core_lib::light::glow as shine_on;
";

const APP: &str = "\
use core_lib::light::{self, glow, Lamp, Mode, Shine};
use core_lib::light::glow as other;
use renamed::shine_on;
pub fn by_import() { glow(); glow(); }
pub fn by_rename() { other(); }
pub fn by_path() { core_lib::light::glow(); light::glow(); }
pub fn by_middle() { shine_on(); renamed::core_lib::light::glow(); }
pub fn as_value() { run(glow); }
pub fn run(call: fn()) { call() }
pub fn in_code() { use core_lib::light::glow as inner; inner(); }
pub fn local() { let glow = || (); glow(); }
pub fn method(lamp: Lamp) { lamp.glow(); }
pub fn of_types(mode: Mode) -> u8 {
    Lamp::new(); light::Lantern::new(); light::Cord(1); Lamp { on: true };
    Shine::shine(&1);
    match mode { Mode::Off => light::MAX, Mode::Dim(at) => Mode::TOP }
}
pub fn unknown() { Lamp::default(); serde::call(); std::mem::drop(1); println!(); }
mod globs {
    use core_lib::prelude::*;
    pub fn by_glob() { glow(); let mode = Mode::Dim(MAX); drop(mode); }
}
";

fn write_member(root: &Path, folder: &str, text: &str) {
    write(root, &format!("{folder}/src/lib.rs"), text);
}

fn workspace() -> TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    let shared = "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"core\", \"middle\"]\n";
    write(root, "Cargo.toml", shared);
    let core = "core-lib = { path = \"../core\" }\n";
    let app = "core-lib = { path = \"../core\" }\nserde = \"1\"\n\
               renamed = { package = \"middle\", path = \"../middle\" }\n";
    for (folder, name, dependencies, text) in [
        ("core", "core-lib", "", CORE),
        ("middle", "middle", core, MIDDLE),
        ("app", "app", app, APP),
    ] {
        let manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\n{dependencies}"
        );
        write(root, &format!("{folder}/Cargo.toml"), &manifest);
        write_member(root, folder, text);
    }
    folder
}

fn id(db: &Database, table: &str, name: &str) -> Uuid {
    let script = format!("?[id] := *{table}{{ id, name: '{name}' @ 'NOW' }}");
    let rows = db.raw_query(&script).expect("items").rows;
    let [row] = &rows[..] else {
        panic!("{} items `{name}` in `{table}`", rows.len())
    };
    to_uuid(&row[0]).expect("an ID")
}

/// `by_import Call 2`
fn short(uses: &[CodeUse]) -> Vec<String> {
    let uses = uses.iter().map(|one| {
        let kind = one.kind.as_str();
        format!("{} {kind} {}", one.address.name, one.places.len())
    });
    let mut uses: Vec<_> = uses.collect();
    uses.sort();
    uses
}

fn unlinked(path: &str, cause: Unlinked) -> UnlinkedName {
    let path = path.to_string();
    UnlinkedName { path, cause }
}

const USERS_OF_GLOW: [&str; 8] = [
    "as_value Value 1",
    "by_glob Call 1",
    "by_import Call 2",
    "by_middle Call 2",
    "by_path Call 2",
    "by_rename Call 1",
    "here Call 1",
    "in_code Call 1",
];

#[test]
fn users_are_found_in_all_members() {
    let folder = workspace();
    let db = index(folder.path());
    let glow = id(&db, "function", "glow");
    let users = users_of(&db, glow).expect("users");
    assert_eq!(short(&users.known), USERS_OF_GLOW);
    assert_eq!(users.possible, []);

    let by_import = &users
        .known
        .iter()
        .find(|one| one.address.name == "by_import");
    let by_import = by_import.expect("a user");
    let text = "pub fn by_import() { glow(); glow(); }";
    let names = by_import.places.iter().map(|place| &text[place.clone()]);
    assert_eq!(names.collect::<Vec<_>>(), ["glow", "glow"]);
    assert!(by_import.address.file_path.ends_with("app/src/lib.rs"));

    // The type of `lamp` is not known, only the name of the method
    let method = users_of(&db, id(&db, "method", "glow")).expect("users");
    assert_eq!(method.known, []);
    let [possible] = &method.possible[..] else {
        panic!("one user is possible, not {:?}", method.possible)
    };
    assert_eq!(possible.address.name, "method");
    assert_eq!(possible.name, unlinked("glow", Unlinked::MethodCall));
}

#[test]
fn uses_of_code_are_found_in_all_members() {
    let folder = workspace();
    let db = index(folder.path());
    let of = |name: &str| uses_of(&db, id(&db, "function", name)).expect("uses");

    let types = of("of_types");
    let wanted = [
        "Cord Call 1",
        "Dim Pattern 1",
        "Lamp Literal 1",
        "MAX Value 1",
        "Off Pattern 1",
        "TOP Value 1",
        "new Call 2",
        "shine Call 1",
    ];
    assert_eq!(short(&types.known), wanted);
    assert_eq!(types.unlinked, []);
    let dim = types.known.iter().find(|one| one.address.name == "Dim");
    let dim = &dim.expect("a variant").address;
    assert_eq!(dim.module_path, ["crate", "light", "Mode"]);
    assert_eq!(dim.kind, "variant");

    let globs = of("by_glob");
    assert_eq!(
        short(&globs.known),
        ["Dim Call 1", "MAX Value 1", "glow Call 1"]
    );

    let unknown = of("unknown");
    assert_eq!(unknown.known, []);
    let of_trait = Unlinked::Other("OfTrait".to_string());
    let wanted = [
        unlinked("core_lib::light::Lamp::default", of_trait),
        unlinked("println", Unlinked::MacroCall),
        unlinked("serde::call", Unlinked::NotStored),
        unlinked("std::mem::drop", Unlinked::NotStored),
    ];
    assert_eq!(unknown.unlinked, wanted);

    assert_eq!(of("run").unlinked, [unlinked("call", Unlinked::OfValue)]);
    assert_eq!(of("local").unlinked, [unlinked("glow", Unlinked::OfValue)]);
    for path in [&["std", "mem", "drop"][..], &["serde", "call"]] {
        let users = users_of_path(&db, path).expect("users");
        assert_eq!(short(&users), ["unknown Call 1"], "{path:?}");
    }
    // Its `drop` may come from the glob import or from the prelude
    let users = users_of_path(&db, &["std"]).expect("users");
    assert_eq!(short(&users), ["by_glob Call 1", "unknown Call 1"]);
    assert_eq!(users_of_path(&db, &["std", "me"]).expect("users"), []);

    let of_struct = uses_of(&db, id(&db, "struct", "Lamp")).expect_err("a struct has no code");
    assert!(
        of_struct.to_string().contains("`Lamp` is a struct"),
        "{of_struct}"
    );
}

#[test]
fn links_follow_changes_of_either_member() {
    let folder = workspace();
    let root = folder.path();
    let db = index(root);
    let glow = id(&db, "function", "glow");
    let new = id(&db, "method", "new");
    assert_eq!(
        short(&users_of(&db, new).expect("users").known),
        ["default Call 1", "of_types Call 2"]
    );

    // Another item takes the name, and the one before is gone
    write_member(
        root,
        "core",
        &CORE.replace("pub fn glow() {}", "pub fn beam() {}"),
    );
    store(&db, &root.join("core"));
    let by_path = uses_of(&db, id(&db, "function", "by_path")).expect("uses");
    assert_eq!(by_path.known, []);
    let missing = Unlinked::Other("NotExported".to_string());
    assert_eq!(
        by_path.unlinked,
        [unlinked("core_lib::light::glow", missing)]
    );

    write_member(root, "core", CORE);
    store(&db, &root.join("core"));
    assert_eq!(
        short(&users_of(&db, glow).expect("users").known),
        USERS_OF_GLOW
    );

    // Others cannot see it any more
    write_member(root, "core", &CORE.replace("pub fn new", "fn new"));
    store(&db, &root.join("core"));
    assert_eq!(
        short(&users_of(&db, new).expect("users").known),
        ["default Call 1"]
    );

    write_member(root, "core", CORE);
    store(&db, &root.join("core"));
    write_member(root, "app", &APP.replace("other();", ""));
    store(&db, &root.join("app"));
    let users = short(&users_of(&db, glow).expect("users").known);
    assert!(!users.contains(&"by_rename Call 1".to_string()));
    assert_eq!(users.len(), USERS_OF_GLOW.len() - 1);
}

/// A member that uses `core`. Its edits are followed by the database, which is compared with a new one.

struct Edited {
    folder: TempDir,
    db: Database,
}

impl Edited {
    fn new(text: &str) -> Self {
        let folder = workspace();
        write_member(folder.path(), "app", text);
        let db = index(folder.path());
        Self { folder, db }
    }

    fn write(&self, text: &str) {
        let root = self.folder.path();
        write_member(root, "app", text);
        store(&self.db, &root.join("app"));
        assert_like_new(&self.db, root);
    }

    /// What the function `go` names, with the module and kind.
    fn of_go(&self) -> Vec<String> {
        let uses = uses_of(&self.db, id(&self.db, "function", "go")).expect("uses");
        assert_eq!(uses.unlinked, []);
        let known = uses.known.iter().map(|one| {
            let module = one.address.module_path.join("::");
            let kind = one.kind.as_str();
            format!("{module}::{} {kind} {:?}", one.address.name, one.places)
        });
        known.collect()
    }
}

/// The text of `go` stays, so its tree and the IDs in it could stay too. What its names lead to cannot.
#[test]
fn an_edited_import_leads_unchanged_code_to_another_function() {
    let source = "\
mod disk { pub fn save(_: u8) {} }
mod network { pub fn save(_: u8) {} }
use disk::save;
pub fn go(file: u8) { save(file) }
";
    let one = Edited::new(source);
    let hash = || {
        let script = "?[tracking_hash] := *function{ name: 'go', tracking_hash @ 'NOW' }";
        one.db.raw_query(script).expect("the function").rows
    };
    let before = hash();
    assert_eq!(before.len(), 1);
    assert_eq!(one.of_go(), ["crate::disk::save Call [22..26]"]);
    one.write(&source.replace("use disk::", "use network::"));
    assert_eq!(hash(), before);
    assert_eq!(one.of_go(), ["crate::network::save Call [22..26]"]);
}

#[test]
fn no_row_leads_to_a_function_that_the_code_no_longer_calls() {
    let source = "\
pub fn send(_: u8) {}
pub fn receive(_: u8) {}
pub fn go(blah: u8) { send(blah); send(blah) }
";
    let one = Edited::new(source);
    let send = id(&one.db, "function", "send");
    assert_eq!(one.of_go(), ["crate::send Call [22..26, 34..38]"]);
    one.write(&source.replacen("send(blah)", "receive(blah)", 1));
    assert_eq!(
        one.of_go(),
        ["crate::receive Call [22..29]", "crate::send Call [37..41]"]
    );
    one.write(&source.replace("send(blah)", "receive(blah)"));
    assert_eq!(one.of_go(), ["crate::receive Call [22..29, 37..44]"]);
    assert_eq!(users_of(&one.db, send).expect("users").known, []);
}
