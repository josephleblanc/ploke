//! A file that several `mod` lines lead to: one text for who reads or edits it, and an item of its own in each place for
//! every question about what it means.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ploke_core::Answer;
use ploke_db::helpers::{find_item_texts, graph_resolve_exact};
use ploke_db::multi_embedding::db_ext::EmbeddingExt;
use ploke_db::multi_embedding::hnsw_ext::HnswExt;
use ploke_db::neighbors::neighbors;
use ploke_db::one_text::{OneText, target_roots};
#[cfg(not(feature = "body_uses"))]
use ploke_db::package_links::UserGap;
use ploke_db::package_links::{addresses_of, users_of};
use ploke_db::{Database, to_uuid};
use syn_parser::try_run_phases_and_merge;
use tempfile::TempDir;
use uuid::Uuid;

use super::source_to_rows::Tables;

fn write(root: &Path, file: &str, text: &str) {
    let file = root.join(file);
    std::fs::create_dir_all(file.parent().expect("a folder")).expect("folder");
    std::fs::write(file, text).expect("source file");
}

fn package(files: &[(&str, &str)]) -> TempDir {
    let folder = tempfile::tempdir().expect("temporary folder");
    let manifest = "[package]\nname = \"shared\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    write(folder.path(), "Cargo.toml", manifest);
    for (file, text) in files {
        write(folder.path(), file, text);
    }
    folder
}

fn store(db: &Database, root: &Path) {
    let mut output = try_run_phases_and_merge(root).expect("the package parses");
    let trees = output.extract_module_trees();
    let graph = output.extract_merged_graph().expect("a graph");
    db.store_crate(graph, &trees).expect("stored");
}

fn database() -> Database {
    let db = Database::init_with_schema().expect("database");
    let set = db.with_active_set(|set| set.clone()).expect("the set");
    db.ensure_embedding_set_relation()
        .expect("the table of sets");
    db.put_embedding_set(&set).expect("the set is listed");
    db.ensure_embedding_relation(&set).expect("embedding table");
    db
}

fn path(path: &str) -> Vec<String> {
    path.split("::").map(str::to_string).collect()
}

fn find(db: &Database, file: &Path, kind: &str, module: &str, name: &str) -> Vec<OneText> {
    find_item_texts(db, kind, Some(file), &path(module), name).expect("the lookup")
}

/// `module::name` of each item that uses this one, and each module with a `use` of it.
fn users(db: &Database, item: Uuid) -> Vec<String> {
    let users = match users_of(db, item).expect("users") {
        #[cfg(feature = "body_uses")]
        Answer::All(users) => users,
        #[cfg(not(feature = "body_uses"))]
        Answer::AtLeast(users) if matches!(users.gaps(), [UserGap::Bodies]) => users.found,
        other => panic!("{other:?}"),
    };
    let mut found = Vec::new();
    for users in users.into_values() {
        let items: BTreeSet<_> = users.items.into_keys().collect();
        for address in addresses_of(db, &items).expect("addresses") {
            found.push(format!(
                "{}::{}",
                address.module_path.join("::"),
                address.name
            ));
        }
        let imports = users.imports.iter();
        found.extend(imports.map(|module| format!("use in {}", module.module_path.join("::"))));
    }
    found.sort();
    found
}

/// Both `run` are one text, and `super::Save` is `Harmless` in one of them and `DeleteAll` in the other. The answers are
/// those for the same text written twice.
#[test]
fn who_uses_an_item_is_told_for_each_place_of_the_file() {
    let twice = "use super::Save;\npub fn run(_: Save) {}\n";
    let lib = |inner: &str| {
        format!(
            "pub struct Harmless;\npub struct DeleteAll;\n\
             pub mod safe {{ pub use crate::Harmless as Save; {inner} }}\n\
             pub mod risky {{ pub use crate::DeleteAll as Save; {inner} }}\n"
        )
    };
    let shared = lib("#[path = \"../twice.rs\"] pub mod inner;");
    let inline = lib(&format!("pub mod inner {{ {twice} }}"));
    for (lib, more) in [(shared, Some(("src/twice.rs", twice))), (inline, None)] {
        let files: Vec<_> = [("src/lib.rs", &lib[..])].into_iter().chain(more).collect();
        let package = package(&files);
        let db = database();
        store(&db, package.path());
        let lib = package.path().join("src/lib.rs");
        let users_of = |name: &str| {
            let found = find(&db, &lib, "struct", "crate", name);
            users(&db, found[0].text().id())
        };
        let expected = |module: &str| {
            [
                format!("crate::{module}::inner::run"),
                format!("use in crate::{module}"),
            ]
        };
        assert_eq!(users_of("DeleteAll"), expected("risky"));
        assert_eq!(users_of("Harmless"), expected("safe"));
    }
}

fn with_common(tests: &[&str]) -> TempDir {
    let folder = package(&[
        ("src/lib.rs", "pub fn product() {}\n"),
        (
            "tests/common/mod.rs",
            "pub struct Lamp;\nuse Lamp as Light;\npub fn help(_: Light) {}\nmacro_rules! made { () => { pub fn made() {} } }\nmade! {}\n",
        ),
    ]);
    for test in tests {
        let text = "mod common;\nfn test(_: common::Lamp) {}\n";
        write(folder.path(), &format!("tests/{test}.rs"), text);
    }
    folder
}

#[test]
fn an_item_in_two_programs_is_one_text() {
    let package = with_common(&["a", "b"]);
    let db = database();
    store(&db, package.path());
    let file = package.path().join("tests/common/mod.rs");
    for name in ["help", "made"] {
        let found = find(&db, &file, "function", "crate::common", name);
        let [one] = &found[..] else {
            panic!("{name}: {found:?}");
        };
        let ids: Vec<_> = one.items().map(|item| item.id()).collect();
        let mut roots: Vec<_> = ids
            .iter()
            .flat_map(|id| target_roots(&db, *id).expect("the targets"))
            .collect();
        roots.sort();
        let expected = ["tests/a.rs", "tests/b.rs"].map(|file| package.path().join(file));
        assert_eq!(roots, expected, "{name}");
        for id in ids {
            let around = neighbors(&db, id).expect("neighbors");
            assert_eq!(
                (around.parents.len(), around.siblings.len()),
                (1, 3),
                "{name}"
            );
        }
    }
    let each = graph_resolve_exact(&db, "struct", &file, &path("crate::common"), "Lamp");
    for lamp in each.expect("the lookup") {
        // `test` of one program, and its own `help`.
        let expected = ["crate::common::help", "crate::test", "use in crate::common"];
        assert_eq!(users(&db, lamp.id), expected);
    }
}

/// Two methods that one call makes are equal, but two texts: an edit cannot mean both.
#[test]
fn equal_items_of_one_call_are_two_texts() {
    let lib = "pub struct A;\npub struct B;\nmacro_rules! both { () => { impl A { pub fn new() {} } impl B { pub fn new() {} } } }\nboth! {}\n";
    let package = package(&[("src/lib.rs", lib)]);
    let db = database();
    store(&db, package.path());
    let lib = package.path().join("src/lib.rs");
    assert_eq!(find(&db, &lib, "method", "crate", "new").len(), 2);
}

/// The rows of all tables. `time` of a row and the state of the whole database do not count.
fn rows(db: &Database) -> BTreeMap<String, BTreeSet<String>> {
    let tables = Tables::read(db);
    let tables = tables.all().iter().map(|(table, rows)| {
        let rows = rows.iter().map(|row| format!("{row:?}")).collect();
        (table.clone(), rows)
    });
    tables.collect()
}

fn vectors(db: &Database) -> BTreeSet<Uuid> {
    let table = db.with_active_set(|set| set.rel_name.to_string());
    let script = format!(
        "?[node_id] := *{} {{ node_id @ 'NOW' }}",
        table.expect("a set")
    );
    let rows = db.raw_query(&script).expect("vectors").rows;
    rows.iter()
        .map(|row| to_uuid(&row[0]).expect("an ID"))
        .collect()
}

fn embed_all(db: &Database) {
    let dims = db
        .with_active_set(|set| set.dims() as usize)
        .expect("a set");
    let pending = db.list_pending().expect("items").into_iter();
    let all = pending.map(|item| (item.id, vec![0.5; dims])).collect();
    db.update_embeddings_batch(all).expect("embedded");
}

/// `tests/a.rs` has the IDs that the file has alone. When it goes, `tests/b.rs` takes them, with the vectors, and what
/// was only of `b` before is gone from every table. When it comes back, all is as it was.
#[test]
fn the_next_place_takes_over_the_ids_and_nothing_is_left() {
    let package = with_common(&["a", "b"]);
    let root = package.path();
    let db = database();
    store(&db, root);
    let fresh = || {
        let db = database();
        store(&db, root);
        rows(&db)
    };
    let of_vectors = db
        .with_active_set(|set| set.rel_name.to_string())
        .expect("a set");
    let without_vectors = |db: &Database| {
        let mut rows = rows(db);
        rows.remove(&of_vectors);
        rows
    };
    let expected = |mut rows: BTreeMap<String, BTreeSet<String>>| {
        rows.remove(&of_vectors);
        rows
    };
    embed_all(&db);
    let before = vectors(&db);

    let file = root.join("tests/common/mod.rs");
    let ids = |name: &str| -> Vec<Uuid> {
        let found = find(&db, &file, "function", "crate::common", name);
        found[0].items().map(|item| item.id()).collect()
    };
    let of_a = |ids: Vec<Uuid>| {
        let is_a = |id: &Uuid| target_roots(&db, *id).expect("roots") == [root.join("tests/a.rs")];
        ids.into_iter().partition::<Vec<_>, _>(is_a)
    };
    let (a, b) = of_a(ids("help"));
    assert_eq!((a.len(), b.len()), (1, 1));

    let text = std::fs::read_to_string(root.join("tests/a.rs")).expect("the file");
    std::fs::remove_file(root.join("tests/a.rs")).expect("removed");
    store(&db, root);
    assert_eq!(without_vectors(&db), expected(fresh()));
    assert_eq!(
        ids("help"),
        a,
        "the ID is that of `a`, the item that of `b`"
    );
    let after = vectors(&db);
    assert!(before.contains(&a[0]) && before.contains(&b[0]), "embedded");
    assert!(!after.contains(&b[0]), "nothing is left");
    assert!(after.contains(&a[0]), "the text is the same");
    assert!(after.is_subset(&before));
    assert_eq!(db.list_pending().expect("items").len(), 0, "no text is new");
    let lamp = find(&db, &file, "struct", "crate::common", "Lamp");
    let expected_users = ["crate::common::help", "crate::test", "use in crate::common"];
    assert_eq!(users(&db, lamp[0].text().id()), expected_users);

    write(root, "tests/a.rs", &text);
    store(&db, root);
    assert_eq!(without_vectors(&db), expected(fresh()));
    let (again_a, again_b) = of_a(ids("help"));
    assert_eq!((again_a, again_b), (a, b));
}

/// The code of `run` is one text: `super::save()`. Only in `risky` that deletes something.
#[cfg(feature = "body_uses")]
#[test]
fn who_calls_an_item_is_told_for_each_place_of_the_file() {
    use ploke_db::code_uses::{Target, uses_of};

    let package = package(&[
        (
            "src/lib.rs",
            "pub fn delete_all() {}\n\
             pub mod safe { pub fn save() {} #[path = \"../twice.rs\"] pub mod inner; }\n\
             pub mod risky { pub fn save() { crate::delete_all() } #[path = \"../twice.rs\"] pub mod inner; }\n\
             pub mod renamed { pub use crate::delete_all as save; #[path = \"../twice.rs\"] pub mod inner; }\n",
        ),
        ("src/twice.rs", "pub fn run() { super::save() }\n"),
    ]);
    let db = database();
    store(&db, package.path());
    let id_of = |file: &str, module: &str, name: &str| {
        let found = find(&db, &package.path().join(file), "function", module, name);
        found[0].text().id()
    };
    let callers = |item: Uuid| {
        let users = users_of(&db, item).expect("the users");
        let Answer::All(users) = users else {
            panic!("{users:?}")
        };
        let code = users.into_values().flat_map(|users| users.code.into_keys());
        let ids = code.collect();
        let addresses = addresses_of(&db, &ids).expect("addresses").into_iter();
        let mut paths: Vec<_> = addresses
            .map(|one| format!("{}::{}", one.module_path.join("::"), one.name))
            .collect();
        paths.sort();
        paths
    };
    let delete = id_of("src/lib.rs", "crate", "delete_all");
    assert_eq!(
        callers(delete),
        ["crate::renamed::inner::run", "crate::risky::save"]
    );
    let save = id_of("src/lib.rs", "crate::risky", "save");
    assert_eq!(callers(save), ["crate::risky::inner::run"]);
    let save = id_of("src/lib.rs", "crate::safe", "save");
    assert_eq!(callers(save), ["crate::safe::inner::run"]);

    let run = id_of("src/twice.rs", "crate::safe::inner", "run");
    let uses = uses_of(&db, run).expect("the uses");
    let Answer::All(uses) = uses else {
        panic!("{uses:?}")
    };
    let targets: Vec<_> = uses.iter().map(|one| one.target.clone()).collect();
    assert_eq!(targets, [Target::Item(save)]);
}
