//! A member is edited. What the others see of it decides whether they are stored again, and the database is like a new one either
//! way. `top` uses `base` only through `middle`.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::Path;

use ploke_core::Answer;
use ploke_db::code_uses::{Target, uses_of};
use ploke_db::{Database, to_uuid};
use syn_parser::parser::bodies::UseKind;
use syn_parser::{KnownPackages, parse_crate_with_packages};
use tempfile::TempDir;

use super::links_between_packages::{assert_like_new, index, write};

const BASE: &str = "\
pub struct Lamp;
impl Lamp { pub fn glow(&self) {} }
pub struct Cord;
impl Cord { pub fn glow(&self) {} }
pub trait Shine { fn shine(&self) {} }
impl Shine for Lamp {}
impl Shine for Cord {}
pub type Made = Lamp;
pub fn hidden() -> impl Shine { Lamp }
pub async fn later() { first(); }
pub const SIZE: usize = 1;
pub const fn size() -> usize { 1 }
pub static COUNT: [u8; SIZE] = [0; SIZE];
pub fn plain() { first(); }
fn first() {}
fn second() {}
mod light { pub struct Red; impl Red { pub fn glow(&self) {} } pub struct Blue; impl Blue { pub fn glow(&self) {} } }
pub use light::Red as Colour;
#[macro_export] macro_rules! pick { () => { $crate::Lamp } }
#[macro_export] macro_rules! block { ($e:expr) => { 1u8 }; (const $b:block) => { \"a\" } }
#[macro_export] macro_rules! either { ($p:pat) => { 1u8 }; ($($t:tt)*) => { \"a\" } }
#[cfg(feature = \"loud\")] impl Lamp { pub fn ring(&self) {} }
";

const MIDDLE: &str = "\
pub use base;
pub fn lamp() -> base::Made { loop {} }
pub fn colour() -> base::Colour { loop {} }
pub fn quiet() { lamp().glow(); }
";

const TOP: &str = "\
use middle::base::Shine;
pub fn by_type() { middle::lamp().glow(); middle::colour().glow(); middle::base::hidden().shine(); }
pub fn by_macro() { let lamp = middle::base::pick!(); lamp.glow(); }
pub fn by_const() -> [u8; middle::base::SIZE] { [0; middle::base::size()] }
pub trait Kind { fn kind(&self) {} }
impl Kind for u8 { fn kind(&self) {} }
impl Kind for &str { fn kind(&self) {} }
pub fn by_block() { middle::base::block!(const { 3 }).kind(); }
pub fn by_either() { middle::base::either!(1 | 2).kind(); }
";

fn workspace() -> TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    let shared = "[workspace]\nresolver = \"2\"\nmembers = [\"base\", \"middle\", \"top\"]\n";
    write(root, "Cargo.toml", shared);
    write(root, "rust-toolchain", "1.101.0\n");
    let middle = "[dependencies]\nbase = { path = \"../base\" }\n";
    let top = "[dependencies]\nmiddle = { path = \"../middle\" }\n";
    for (name, rest, text) in [
        ("base", "[features]\ndefault = []\nloud = []\n", BASE),
        ("middle", middle, MIDDLE),
        ("top", top, TOP),
    ] {
        let manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{rest}"
        );
        write(root, &format!("{name}/Cargo.toml"), &manifest);
        write(root, &format!("{name}/src/lib.rs"), text);
    }
    folder
}

/// Stores the member. Returns which packages were read, and which were stored.
fn store(db: &Database, root: &Path) -> [BTreeSet<String>; 2] {
    let name = |root: &Path| {
        let name = root.file_name().expect("a folder");
        name.to_string_lossy().into_owned()
    };
    let known = KnownPackages::default();
    let was_read = RefCell::new(BTreeSet::new());
    let read = |root: &Path| {
        let is_new = was_read.borrow_mut().insert(name(root));
        assert!(is_new, "{} is read twice", root.display());
        parse_crate_with_packages(root, &known)
    };
    let stored = db.store_member(root, &known, &read).expect("stored");
    assert!(stored.unread.is_empty(), "{:?}", stored.unread);
    let packages = stored.packages.into_iter().map(|(root, change)| {
        change.unwrap_or_else(|error| panic!("{}: {error}", root.display()));
        name(&root)
    });
    let stored = packages.collect();
    [was_read.into_inner(), stored]
}

fn names<const N: usize>(names: [&str; N]) -> BTreeSet<String> {
    names.map(str::to_string).into()
}

/// Edits a file of a member, stores the member, and undoes both. The database is like a new one each time.
#[track_caller]
fn edited(file: &str, from: &str, to: &str) -> [BTreeSet<String>; 2] {
    let folder = workspace();
    let root = folder.path();
    let db = index(root);
    let before = std::fs::read_to_string(root.join(file)).expect("a file");
    assert_eq!(before.matches(from).count(), 1, "`{from}` in {file}");
    write(root, file, &before.replace(from, to));
    let member = root.join(file.split('/').next().expect("a member"));
    let done = store(&db, &member);
    assert_like_new(&db, root);
    write(root, file, &before);
    assert_eq!(store(&db, &member), done, "undone");
    assert_like_new(&db, root);
    done
}

#[test]
fn an_edit_that_nobody_sees_is_not_looked_at_by_others() {
    for (from, to) in [
        ("plain() { first(); }", "plain() { second(); }"),
        (
            "plain() { first(); }",
            "plain() { let lamp = Lamp; lamp.glow(); }",
        ),
        ("fn second() {}", "// Not a doc.\n\nfn second() {}"),
        ("fn second() {}", "/// Docs.\nfn second() {}"),
    ] {
        let done = edited("base/src/lib.rs", from, to);
        assert_eq!(done, [names(["base"]), names(["base"])], "{to}");
    }
    // Its own code needs the signatures of `base`.
    let done = edited(
        "middle/src/lib.rs",
        "{ lamp().glow(); }",
        "{ colour().glow(); }",
    );
    assert_eq!(done, [names(["base", "middle"]), names(["middle"])]);
}

#[track_caller]
fn assert_seen(from: &str, to: &str) {
    let all = names(["base", "middle", "top"]);
    assert_eq!(
        edited("base/src/lib.rs", from, to),
        [all.clone(), all],
        "{to}"
    );
}

/// The signatures of `middle` stay the same.
#[test]
fn a_type_that_comes_through_another_member_is_seen() {
    assert_seen("type Made = Lamp;", "type Made = Cord;");
}

#[test]
fn an_impl_in_a_body_is_seen() {
    let to = "plain() { impl Lamp { pub fn dim(&self) {} } }";
    assert_seen("plain() { first(); }", to);
    let to = "plain() { impl std::ops::Deref for Cord { type Target = Lamp; fn deref(&self) -> &Lamp { &Lamp } } }";
    assert_seen("plain() { first(); }", to);
}

/// rustc tells others whether it is `Send`.
#[test]
fn the_type_behind_an_opaque_one_is_seen() {
    assert_seen("impl Shine { Lamp }", "impl Shine { Cord }");
    assert_seen("later() { first(); }", "later() { second(); }");
}

#[test]
fn a_value_that_a_type_can_need_is_seen() {
    assert_seen("SIZE: usize = 1", "SIZE: usize = 2");
    assert_seen("size() -> usize { 1 }", "size() -> usize { 2 }");
}

#[test]
fn what_a_macro_makes_is_seen() {
    assert_seen("{ $crate::Lamp }", "{ $crate::Cord }");
    // Nobody knows what it makes.
    assert_seen("fn second() {}", "fn second() {} absent!();");
}

#[test]
fn another_name_for_others_is_seen() {
    assert_seen("light::Red as Colour", "light::Blue as Colour");
}

#[test]
fn a_feature_is_seen() {
    let all = names(["base", "middle", "top"]);
    let done = edited("base/Cargo.toml", "default = []", "default = [\"loud\"]");
    assert_eq!(done, [all.clone(), all]);
}

/// The docs of what the calls in a function lead to. Nothing may be open.
fn docs_of(db: &Database, name: &str) -> Vec<String> {
    let rows = |script: &str| db.raw_query(script).expect("rows").rows;
    let found = rows(&format!(
        "?[id] := *function{{ id, name: '{name}' @ 'NOW' }}"
    ));
    let id = to_uuid(&found[0][0]).expect("an ID");
    let Answer::All(uses) = uses_of(db, id).expect("an answer") else {
        panic!("`{name}` is open");
    };
    let calls = uses
        .into_iter()
        .filter(|one| matches!(one.kind, UseKind::Call | UseKind::MethodCall));
    let mut docs: Vec<_> = calls
        .map(|one| {
            let Target::Item(id) = one.target else {
                panic!("{one:?}");
            };
            let found = rows(&format!(
                "?[text] := *function{{ id, docstring: text @ 'NOW' }}, id = to_uuid('{id}')
                 ?[text] := *method{{ id, docstring: text @ 'NOW' }}, id = to_uuid('{id}')"
            ));
            found[0][0].get_str().expect("docs").trim().to_string()
        })
        .collect();
    docs.sort();
    docs
}

/// A file that no build has gives no name and no impl, for `base` and for `middle`. With the feature it is as any other, also
/// if `middle` turns it on.
#[test]
fn a_file_that_a_feature_switches_on_is_seen() {
    let folder = workspace();
    let root = folder.path();
    let base = "pub struct Lamp;\n\
        pub trait Shine { /// shine of the trait\n fn shine(&self) {} }\n\
        impl Shine for Lamp {}\n\
        mod other { pub mod tint { /// other\n pub fn go() {} } }\n\
        pub use other::*;\n\
        pub mod tint;\n\
        pub fn own() { Lamp.shine(); tint::go(); }\n";
    write(root, "base/src/lib.rs", base);
    let tint = "#![cfg(feature = \"loud\")]\n\
        impl crate::Lamp { /// shine of the type\n pub fn shine(&self) {} }\n\
        /// tint\npub fn go() {}\n";
    write(root, "base/src/tint.rs", tint);
    let middle = "use base::{Shine, tint};\npub fn next() { base::Lamp.shine(); tint::go(); }\n";
    write(root, "middle/src/lib.rs", middle);
    write(root, "top/src/lib.rs", "");
    let db = index(root);
    let off = ["other", "shine of the trait"];
    let on = ["shine of the type", "tint"];
    let assert_docs = |wanted: [&str; 2]| {
        for name in ["own", "next"] {
            assert_eq!(docs_of(&db, name), wanted, "{name}");
        }
        assert_like_new(&db, root);
    };
    assert_docs(off);
    for (member, from, to) in [
        ("base", "default = []", "default = [\"loud\"]"),
        (
            "middle",
            "\"../base\"",
            "\"../base\", features = [\"loud\"]",
        ),
    ] {
        let file = format!("{member}/Cargo.toml");
        let manifest = std::fs::read_to_string(root.join(&file)).expect("a file");
        assert_eq!(manifest.matches(from).count(), 1);
        for (text, wanted) in [(manifest.replace(from, to), on), (manifest.clone(), off)] {
            write(root, &file, &text);
            store(&db, &root.join(member));
            assert_docs(wanted);
        }
    }
}

/// What the code of a function of `top` leads to.
fn code_of(db: &Database, name: &str) -> String {
    let script = format!(
        "?[links, in_members, gaps] := *function{{ id, name: '{name}' @ 'NOW' }}, *body{{ owner_id: id, links, in_members, gaps @ 'NOW' }}"
    );
    let found = db.raw_query(&script).expect("the code").rows;
    assert_eq!(found.len(), 1);
    format!("{found:?}")
}

/// `const { 3 }` is an `expr` from 2024 on, and `1 | 2` is a `pat` from 2021 on, by the edition of the package with the macro.
#[test]
fn the_edition_of_a_macro_is_seen() {
    let all = names(["base", "middle", "top"]);
    for (edition, changed, same) in [
        ("2024", "by_block", "by_either"),
        ("2018", "by_either", "by_block"),
    ] {
        let folder = workspace();
        let root = folder.path();
        let db = index(root);
        let before = [changed, same].map(|name| code_of(&db, name));
        let manifest = std::fs::read_to_string(root.join("base/Cargo.toml")).expect("a file");
        let library = format!("{manifest}[lib]\nedition = \"{edition}\"\n");
        let package = manifest.replace("\"2021\"", &format!("\"{edition}\""));
        for text in [library, manifest, package] {
            let is_before = text.contains("\"2021\"") && !text.contains("[lib]");
            write(root, "base/Cargo.toml", &text);
            let stored = store(&db, &root.join("base"));
            assert_eq!(stored, [all.clone(), all.clone()], "{text}");
            let now = [changed, same].map(|name| code_of(&db, name));
            assert_eq!(now[0] == before[0], is_before, "{text}");
            assert_eq!(now[1], before[1], "{text}");
            assert_like_new(&db, root);
        }
    }
}

/// What a derive of ploke makes is known for one source of it: `ModelledDerive::SOURCES`. An edit there, or another version of
/// what it needs, changes the package that uses it, whose own files stay the same.
#[test]
fn an_edited_derive_of_ploke_is_seen() {
    let own = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let read = |path: &str| std::fs::read_to_string(own.join(path)).expect("a file of ploke");
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    write(
        root,
        "Cargo.toml",
        "[workspace]\nresolver = \"2\"\nmembers = [\"ploke-db-derive\", \"user\", \"other\"]\n\
         [workspace.dependencies]\nsyn = \"2\"\nquote = \"1\"\nproc-macro2 = \"1\"\n",
    );
    write(root, "rust-toolchain", "1.101.0\n");
    let member = |name: &str, needs: &str| {
        format!("[[package]]\nname = \"{name}\"\nversion = \"0.1.0\"\n{needs}\n")
    };
    let user = member("user", "dependencies = [\"other\", \"ploke-db-derive\"]\n");
    let lock = [read("Cargo.lock"), user, member("other", "")].join("\n");
    write(root, "Cargo.lock", &lock);
    for file in ["Cargo.toml", "src/lib.rs"] {
        let text = read(&format!("proc_macros/ploke-db-derive/{file}"));
        write(root, &format!("ploke-db-derive/{file}"), &text);
    }
    for (name, needs, text) in [
        (
            "user",
            "ploke-db-derive = { path = \"../ploke-db-derive\" }\nother = { path = \"../other\" }\n",
            "#[derive(ploke_db_derive::CozoRow)] pub struct Lamp { size: u8 }\npub type Far = other::Far;\n",
        ),
        ("other", "", "pub struct Far;\n"),
    ] {
        let manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\n{needs}"
        );
        write(root, &format!("{name}/Cargo.toml"), &manifest);
        write(root, &format!("{name}/src/lib.rs"), text);
    }
    let db = index(root);
    let outcome = || {
        let script = "?[outcome] := *macro_call { outcome, place: 'Derive', path @ 'NOW' }, path == 'ploke_db_derive::CozoRow'";
        let rows = db.raw_query(script).expect("rows").rows;
        let [row] = &rows[..] else {
            panic!("one call: {rows:?}");
        };
        row[0].get_str().expect("a text").to_string()
    };
    assert_eq!(outcome(), "Expanded");

    let code = read("proc_macros/ploke-db-derive/src/lib.rs");
    let both = names(["ploke-db-derive", "user"]);
    let edited = format!("{code}// Another text\n");
    for (text, expected) in [(&edited, "Gap"), (&code, "Expanded")] {
        write(root, "ploke-db-derive/src/lib.rs", text);
        let [_, stored] = store(&db, &root.join("ploke-db-derive"));
        assert_eq!(stored, both);
        assert_eq!(outcome(), expected);
        assert_like_new(&db, root);
    }

    // The checksum of each package below it, for one that has nothing to do with the macro.
    let known = KnownPackages::default();
    let user = || {
        let read = parse_crate_with_packages(&root.join("user"), &known);
        let graph = read.expect("parses").extract_merged_graph();
        graph
            .and_then(|graph| graph.crate_context)
            .expect("a context")
    };
    assert!(db.is_crate_current(&user(), &known).expect("an answer"));
    let zeros = "0".repeat(64);
    let other = lock
        .split("checksum = \"")
        .map(|part| match part.get(64..65) {
            Some("\"") => format!("{zeros}{}", &part[64..]),
            _ => part.to_string(),
        });
    let other = other.collect::<Vec<_>>().join("checksum = \"");
    for (text, expected) in [(&other, "Gap"), (&lock, "Expanded")] {
        write(root, "Cargo.lock", text);
        assert!(!db.is_crate_current(&user(), &known).expect("an answer"));
        store(&db, &root.join("other"));
        // Nothing of `other` has changed, so nobody looked at the rest.
        let [_, stored] = store(&db, &root.join("user"));
        assert!(stored.contains("user"), "{stored:?}");
        assert_eq!(outcome(), expected);
        assert!(db.is_crate_current(&user(), &known).expect("an answer"));
        assert_like_new(&db, root);
    }
}

const SCRIPT: &str = r#"
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rustc-cfg=probed");
    let out = std::env::var("OUT_DIR").unwrap();
    println!("cargo:rustc-env=MADE={out}/made.rs");
    std::fs::write(format!("{out}/made.rs"), "pub fn made() {}").unwrap();
}
"#;

/// Its fingerprint is the same where it lies in another folder: worktrees can share what is stored.
#[test]
fn the_folder_is_not_seen() {
    let fingerprints = || {
        let folder = workspace();
        write(folder.path(), "base/build.rs", SCRIPT);
        let more = "pub fn more() {}";
        write(folder.path(), "base/src/more.in", more);
        let made =
            "include!(concat!(env!(\"OUT_DIR\"), \"/made.rs\")); #[cfg(probed)] pub fn probed() {}";
        let text = format!("{BASE}include!(\"more.in\");\n{made}\n");
        write(folder.path(), "base/src/lib.rs", &text);
        let mut build = std::process::Command::new("cargo");
        build.args(["check", "--offline"]).env_remove("RUSTFLAGS");
        let build = build.current_dir(folder.path()).output();
        let build = build.expect("it runs");
        let said = String::from_utf8_lossy(&build.stderr);
        assert!(build.status.success(), "{said}");
        let script = "?[id, hash] := *signatures { namespace: id, signatures_hash: hash @ 'NOW' }";
        let db = index(folder.path());
        let ran = "?[state, name] := *build_script{ state @ 'NOW' }, *function{ name @ 'NOW' }, name in ['made', 'probed']";
        let ran = db.raw_query(ran).expect("the script").rows;
        assert_eq!(ran.len(), 2, "{ran:?}");
        assert!(
            ran.iter().all(|row| row[0].get_str() == Some("Read")),
            "{ran:?}"
        );
        db.raw_query(script).expect("fingerprints").rows
    };
    let found = fingerprints();
    assert_eq!(found.len(), 3);
    assert_eq!(found, fingerprints());
}

/// The manifest of the workspace changes, so that `beta` is stored first, and then the others with it beside them. Each package
/// gets the others in another order then. What a loop can lead to in several of them is the same row.
#[test]
fn the_order_of_the_members_is_not_seen() {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    let list = |name: &str| {
        format!(
            "pub struct {name};\nimpl<'a> IntoIterator for &'a {name} {{ type Item = u8; type IntoIter = std::vec::IntoIter<u8>;\n\
             fn into_iter(self) -> Self::IntoIter {{ loop {{}} }} }}\n"
        )
    };
    let members = [
        ("zeta", "", list("One")),
        ("beta", "", list("Two")),
        ("alpha", "", list("Three")),
        (
            "user",
            "zeta beta alpha gone",
            "pub use {alpha::Three, beta::Two, zeta::One};\npub fn go() { for _ in &gone::all() {} let all = gone::all(); for _ in &all.part {} let n = Some(gone::all()); for _ in n.unwrap_or_default() {} }\n".to_string(),
        ),
    ];
    let names = members
        .each_ref()
        .map(|(name, ..)| format!("{name:?}"))
        .join(", ");
    let shared =
        format!("[workspace]\nresolver = \"2\"\nmembers = [{names}]\nexclude = [\"gone\"]\n");
    write(root, "Cargo.toml", &shared);
    write(root, "rust-toolchain", "1.101.0\n");
    let gone = (
        "gone",
        "",
        "pub struct All { pub part: Vec<u8> }\npub fn all() -> All { loop {} }\n".to_string(),
    );
    for (name, needs, text) in members.iter().chain([&gone]) {
        let needs = needs.split_whitespace();
        let needs = needs.map(|one| format!("{one} = {{ path = \"../{one}\" }}\n"));
        let needs: String = needs.collect();
        let manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\n{needs}"
        );
        write(root, &format!("{name}/Cargo.toml"), &manifest);
        write(root, &format!("{name}/src/lib.rs"), text);
    }
    let db = index(root);
    let code = code_of(&db, "go");
    assert!(code.contains("\"One\""), "{code}");
    write(root, "Cargo.toml", &format!("{shared}# More\n"));
    let rows = super::links_between_packages::store(&db, &root.join("beta"));
    assert_eq!(rows["user"], 1, "the hash of what it was read from");
    assert_eq!(code_of(&db, "go"), code);
}
