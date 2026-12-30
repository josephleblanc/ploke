//! What the queries for search and tools give for an item is what its rows say, for each kind and value.
//!
//! `nodes_as_rows` compares the rows with the nodes, so these tests start from the rows.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use cozo::DataValue;
use ploke_core::CompilationUnitTargetKind;
use ploke_core::file_hash::FileHash;
use ploke_core::{CallPlace, EmbeddingData, ItemText, MadeItem};
use ploke_db::helpers::find_item_texts;
use ploke_db::multi_embedding::hnsw_ext::HnswExt;
use ploke_db::{Database, NodeType, to_uuid};
use ploke_transform::transform::insert_structural_compilation_unit_slice;
use syn_parser::compilation_unit::{CompilationUnitKey, StructuralCompilationUnitSlice};
use syn_parser::try_run_phases_and_merge;
use uuid::Uuid;

use super::source_to_rows::{Row, Tables};

/// An item of each kind, without a `$`, so that it can stand in a file or in a macro.
const ITEMS: &str = r#"
/// A lamp.
#[derive(Clone)]
#[cfg(unix)]
pub struct Lamp<'a, T: Clone + Send = u8, const N: usize = 2> {
    /// Its name.
    #[allow(dead_code)]
    pub name: &'a mut str,
    pub(crate) parts: [T; N],
}
/// How it shines.
#[allow(dead_code)]
impl<'a, T: Clone + Send> Lamp<'a, T> where T: 'a {
    /// The power.
    pub const WATTS: u32 = 60;
    /// Lights up.
    #[inline]
    pub(crate) fn glow(&mut self, mut level: u8, _: *const T) -> bool { level += 1; level > 0 }
}
/// Outlines.
pub trait Shape: Send {
    /// Corners.
    const SIDES: usize;
    /// The measure.
    type Unit: Clone;
    /// How large.
    fn area(&self) -> Self::Unit;
}
impl Shape for Mode { const SIDES: usize = 4; type Unit = (u8, u16); fn area(&self) -> Self::Unit { (0, 0) } }
/// How it works.
#[repr(u8)]
pub enum Mode {
    /// Dark.
    Off = 3,
    #[allow(dead_code)]
    Bright = 4,
}
/// Two ways to read.
pub union Bits { pub whole: u32, half: [u16; 2] }
/// Many.
pub type Lamps<'a> = Vec<Lamp<'a>>;
/// How many.
pub const COUNT: usize = 2;
/// Changes.
static mut TOTAL: u8 = 0;
/// Makes one.
#[inline(always)]
pub fn sell<F>(price: F, _names: &[&str]) -> impl Iterator<Item = u8> where F: Fn(u8) -> u8 + Send { std::iter::once(price(1)) }
/// Rooms.
pub mod rooms {
    /// One of them.
    pub(super) struct Hall(pub u8, bool);
}
"#;

fn made(items: &str) -> String {
    format!(
        "macro_rules! make {{ () => {{ {items} }}; }}\nmacro_rules! again {{ () => {{ make!(); }}; }}\n\nagain!();\n"
    )
}

struct Stored {
    _folder: tempfile::TempDir,
    db: Database,
}

fn stored(edition: &str, source: &str) -> Stored {
    let folder = tempfile::tempdir().expect("a folder");
    fs::create_dir(folder.path().join("src")).expect("src");
    let manifest = format!(
        "[package]\nname = \"lamps\"\nversion = \"0.3.1\"\nedition = \"{edition}\"\n\
         [features]\ndefault = [\"warm\"]\nwarm = []\ncold = []\n"
    );
    fs::write(folder.path().join("Cargo.toml"), manifest).expect("manifest");
    fs::write(folder.path().join("src/lib.rs"), source).expect("lib.rs");
    let db = stored_package(folder.path());
    Stored {
        _folder: folder,
        db,
    }
}

fn stored_package(root: &Path) -> Database {
    let mut output = try_run_phases_and_merge(root).expect("parsed");
    let trees = output.extract_module_trees();
    let graph = output.extract_merged_graph().expect("a graph");
    let db = Database::init_with_schema().expect("database");
    db.store_crate(graph, &trees).expect("stored");
    let set = db.with_active_set(|set| set.clone()).expect("the set");
    db.ensure_embedding_relation(&set).expect("embedding table");
    db
}

fn id(row: &Row, column: &str) -> Uuid {
    to_uuid(&row[column]).unwrap_or_else(|e| panic!("{column}: {e}"))
}

fn text(value: &DataValue) -> String {
    value.get_str().expect("text").to_string()
}

fn ends(value: &DataValue) -> (usize, usize) {
    let ends = value.get_slice().expect("two numbers").iter();
    let ends: Vec<_> = ends
        .map(|end| end.get_int().expect("a number") as usize)
        .collect();
    (ends[0], ends[1])
}

/// An item as its rows describe it.
struct Expected {
    kind: NodeType,
    item: ItemText,
    module: Vec<String>,
    canon: String,
    /// The method of a `#[derive(..)]`, whose text is the same for every type. It gets no vector.
    is_of_derive: bool,
}

fn expected(tables: &Tables) -> Vec<Expected> {
    let by_id = |table: &str, column: &str| -> BTreeMap<Uuid, Row> {
        let rows = tables.of(table).iter();
        rows.map(|row| (id(row, column), row.clone())).collect()
    };
    let (modules, files) = (by_id("module", "id"), by_id("file_mod", "owner_id"));
    let (traits, impls) = (by_id("trait", "id"), by_id("impl", "id"));
    let (calls, of_call) = (by_id("macro_call", "id"), by_id("item_of_call", "item_id"));
    let named = by_id("named_type", "type_id");

    let mut all = Vec::new();
    for kind in NodeType::primary_and_assoc_nodes() {
        for row in tables.of(kind.relation_str()) {
            let name = text(&row["name"]);
            // The module around the item, and the name of its trait or type
            let (around, owner) = match row.get("owner_id") {
                Some(owner) => {
                    let owner = to_uuid(owner).expect("an owner");
                    match traits.get(&owner) {
                        Some(row) => (id(row, "module_id"), Some(text(&row["name"]))),
                        None => {
                            let row = &impls[&owner];
                            let path = &named[&id(row, "self_type")]["path"];
                            let last = path.get_slice().expect("a path").last();
                            (id(row, "module_id"), last.map(text))
                        }
                    }
                }
                None => match row["module_id"] == DataValue::Null {
                    true => continue, // a file; no query asks for its text
                    false => (id(row, "module_id"), None),
                },
            };
            let mut file = around;
            while !files.contains_key(&file) {
                file = id(&modules[&file], "module_id");
            }
            let file = &files[&file];
            let file_path = PathBuf::from(text(&file["file_path"]));
            let file_hash = FileHash::from_bytes(&fs::read(&file_path).expect("the file"));
            let namespace = id(file, "namespace");
            let hash = ploke_core::TrackingHash(id(row, "tracking_hash"));
            let is_of_derive = kind == NodeType::Method
                && of_call.get(&id(row, "id")).is_some_and(|of_call| {
                    calls[&id(of_call, "call_id")]["place"] == DataValue::from("Derive")
                });
            let item = if row["span"] == DataValue::Null {
                let of_call = &of_call[&id(row, "id")];
                let (start, end) = ends(&of_call["made_span"]);
                let mut call = &calls[&id(of_call, "call_id")];
                let made_text = text(&call["made_text"]);
                while call["span"] == DataValue::Null {
                    call = &calls[&id(call, "outer_id")];
                }
                let place = ends(&call["span"]);
                ItemText::Made(MadeItem {
                    id: id(row, "id"),
                    name: name.clone(),
                    node_tracking_hash: hash,
                    text: made_text[start..end].to_string(),
                    call: CallPlace {
                        id: id(call, "id"),
                        path: text(&call["path"]),
                        is_derive: call["place"] == DataValue::from("Derive"),
                        included: None,
                        file_path,
                        file_hash,
                        start_byte: place.0,
                        end_byte: place.1,
                        namespace,
                        doubt: None,
                    },
                })
            } else {
                let place = ends(&row["span"]);
                ItemText::InFile(EmbeddingData {
                    id: id(row, "id"),
                    name: name.clone(),
                    file_path,
                    file_hash,
                    start_byte: place.0,
                    end_byte: place.1,
                    node_tracking_hash: hash,
                    namespace,
                })
            };
            let module = modules[&around]["path"].get_slice().expect("a path").iter();
            let module: Vec<_> = module.map(text).collect();
            let mut canon = module.clone();
            canon.extend(owner);
            canon.push(name);
            all.push(Expected {
                kind,
                item,
                module,
                canon: canon.join("::"),
                is_of_derive,
            });
        }
    }
    all
}

/// Neither type can be compared, but each prints all of its fields.
fn printed(item: &ItemText) -> String {
    format!("{item:?}")
}

fn check(db: &Database, all: &[Expected]) {
    for kind in NodeType::primary_and_assoc_nodes() {
        let page = db
            .get_rel_with_cursor(kind, 10_000, Uuid::nil())
            .expect("a page");
        let mut found: Vec<_> = page.into_items().collect();
        // Files are items of the index too. Their text is not asked for one by one
        found.retain(|item| all.iter().any(|expected| expected.item.id() == item.id()));
        let mut found: Vec<_> = found.iter().map(printed).collect();
        let of_kind = all
            .iter()
            .filter(|expected| expected.kind == kind && !expected.is_of_derive);
        let mut expected: Vec<_> = of_kind.map(|expected| printed(&expected.item)).collect();
        (found.sort(), expected.sort());
        assert_eq!(found, expected, "to embed, {kind:?}");
    }
    // Backwards, so that an order of the query's own is noticed
    let ids: Vec<_> = all
        .iter()
        .rev()
        .map(|expected| expected.item.id())
        .collect();
    let found = db
        .get_snippet_context_nodes_ordered(ids)
        .expect("the items");
    assert_eq!(found.len(), all.len());
    for ((item, paths), expected) in found.iter().zip(all.iter().rev()) {
        assert_eq!(printed(item), printed(&expected.item), "found by search");
        assert_eq!(paths.canon, expected.canon);
        assert_eq!(Path::new(&paths.file), expected.item.file_path());
    }
    for expected in all {
        let (table, item) = (expected.kind.relation_str(), &expected.item);
        let found = find_item_texts(
            db,
            table,
            Some(item.file_path()),
            &expected.module,
            item.name(),
        );
        let found = found.expect("the lookup");
        let found: Vec<_> = found.iter().map(|one| printed(one.text())).collect();
        assert!(
            found.contains(&printed(item)),
            "looked up: {} in {found:?}",
            printed(item)
        );
    }
}

#[test]
fn queries_give_the_values_of_the_rows() {
    for edition in ["2015", "2021"] {
        for source in [ITEMS.to_string(), made(ITEMS)] {
            let package = stored(edition, &source);
            let all = expected(&Tables::read(&package.db));
            let of_derive = all.iter().filter(|item| item.is_of_derive);
            assert_eq!(of_derive.count(), 1, "`clone` of `Lamp`");
            let kinds = NodeType::primary_and_assoc_nodes().into_iter();
            let missing: Vec<_> = kinds
                .filter(|kind| all.iter().all(|item| item.kind != *kind))
                .collect();
            // A macro cannot stand inside the macro that makes the items
            let macros = match source == ITEMS {
                true => vec![NodeType::Macro],
                false => vec![],
            };
            assert_eq!(missing, macros, "kinds without an item");
            let is_made = |item: &&Expected| matches!(item.item, ItemText::Made(_));
            assert_eq!(all.iter().filter(is_made).count() > 10, source != ITEMS);
            check(&package.db, &all);
        }
    }
    let lamps = ploke_common::fixtures_crates_dir().join("fixture_lamps");
    let db = stored_package(&lamps);
    check(&db, &expected(&Tables::read(&db)));
}

/// What a column of `body` has for each name, whose last part is its places.
fn without_places(names: &DataValue) -> Vec<&[DataValue]> {
    let names = names.get_slice().expect("names").iter();
    let names = names.map(|name| match name.get_slice() {
        Some([rest @ .., DataValue::List(places)])
            if places
                .iter()
                .all(|place| matches!(place, DataValue::List(_))) =>
        {
            rest
        }
        _ => panic!("a name in another form: {name:?}"),
    });
    names.collect()
}

/// Every row without IDs and places, as text without spaces: tokens from a macro are printed with others.
fn values(tables: &Tables, skipped: &[&str]) -> Vec<String> {
    let mut lines = Vec::new();
    for (table, rows) in tables.all() {
        if skipped.contains(&table.as_str()) {
            continue;
        }
        for row in rows {
            let shown = row.iter().filter(|(column, value)| {
                let is_id = match value {
                    DataValue::Uuid(_) | DataValue::Bytes(_) => true,
                    DataValue::List(all) => matches!(all.first(), Some(DataValue::Uuid(_))),
                    _ => false,
                };
                let is_place = column.ends_with("span") || &column[..] == "places";
                !is_id && !is_place
            });
            let shown: Vec<_> = shown
                .map(|(column, value)| match (&table[..], &column[..]) {
                    ("body", "links" | "outside" | "gaps") => {
                        format!("{column}={:?}", without_places(value))
                    }

                    _ => format!("{column}={value}"),
                })
                .collect();
            let line: String = shown.join(";").split_whitespace().collect();
            lines.push(format!("{table}: {line}"));
        }
    }
    lines.sort();
    lines
}

#[test]
fn a_made_item_has_the_values_of_a_written_one() {
    // What only the package with the macros has
    let skipped = [
        "crate_ids",
        "macro",
        "macro_call",
        "used_macro",
        "included_file",
        "item_of_call",
        "macro_gap",
        "crate_context",
        "file_mod",
        "syntax_edge",
    ];
    for edition in ["2015", "2021"] {
        let written = Tables::read(&stored(edition, ITEMS).db);
        let made = Tables::read(&stored(edition, &made(ITEMS)).db);
        let (written, made) = (values(&written, &skipped), values(&made, &skipped));
        let only = |left: &[String], right: &[String]| -> Vec<String> {
            let count =
                |all: &[String], line: &String| all.iter().filter(|other| *other == line).count();
            let mut only = left.to_vec();
            only.retain(|line| count(left, line) != count(right, line));
            only
        };
        let (lost, new) = (only(&written, &made), only(&made, &written));
        assert!(
            lost.is_empty() && new.is_empty(),
            "{edition}\nwritten: {lost:#?}\nmade: {new:#?}"
        );
    }
}

#[test]
fn the_values_of_a_package_are_stored() {
    let package = stored("2021", ITEMS);
    let tables = Tables::read(&package.db);
    let [row] = tables.of("crate_context") else {
        panic!("one package");
    };
    assert_eq!(
        (text(&row["name"]), text(&row["version"])),
        ("lamps".into(), "0.3.1".into())
    );
    let root = PathBuf::from(text(&row["root_path"]));
    let files: Vec<_> = row["files"]
        .get_slice()
        .expect("files")
        .iter()
        .map(text)
        .collect();
    assert_eq!(files, [root.join("src/lib.rs").to_str().expect("path")]);

    let files = package.db.get_crate_files("lamps").expect("the files");
    let files: Vec<_> = files
        .into_iter()
        .map(|file| (file.file_path, file.file_hash, file.namespace))
        .collect();
    let hash = FileHash::from_bytes(ITEMS.as_bytes());
    assert_eq!(
        files,
        [(root.join("src/lib.rs"), hash, id(row, "namespace"))]
    );
}

/// A build unit is stored with the values of its key.
#[test]
fn the_values_of_a_build_unit_are_stored() {
    let package = stored("2021", ITEMS);
    let key = CompilationUnitKey::new(
        Uuid::from_u128(1),
        CompilationUnitTargetKind::Test,
        "glow".into(),
        PathBuf::from("tests/glow.rs"),
        "wasm32-unknown-unknown".into(),
        "release".into(),
        vec!["dim".into(), "bright".into()],
    );
    let slice = StructuralCompilationUnitSlice {
        cu_id: key.compilation_unit_id(),
        key: key.clone(),
        enabled_node_ids: HashSet::new(),
        enabled_edges: Vec::new(),
        enabled_file_paths: HashSet::new(),
    };
    insert_structural_compilation_unit_slice(&*package.db, &slice).expect("store the unit");

    let tables = Tables::read(&package.db);
    let mut rows = tables.of("compilation_unit").iter();
    let is_ours = |row: &&Row| to_uuid(&row["id"]).ok() == Some(slice.cu_id);
    let row = rows.find(is_ours).expect("a row of the unit");
    assert_eq!(to_uuid(&row["namespace"]).expect("an id"), key.namespace);
    let names = [
        "target_kind",
        "target_name",
        "target_root",
        "target_triple",
        "profile",
    ];
    let values = names.map(|name| text(&row[name]));
    let wanted = [
        "test",
        "glow",
        "tests/glow.rs",
        "wasm32-unknown-unknown",
        "release",
    ];
    assert_eq!(values, wanted);
    let features: Vec<_> = row["features"]
        .get_slice()
        .expect("features")
        .iter()
        .map(text)
        .collect();
    assert_eq!(features, ["bright", "dim"]);
    assert_eq!(
        to_uuid(&row["features_hash"]).expect("an id"),
        key.features_hash()
    );
}
