//! A name that leads to another member of the workspace is linked to the item there, and stays right when either changes.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use cozo::DataValue;
use ploke_core::Answer;
use ploke_db::neighbors::ItemAddress;
use ploke_db::package_links::{
    LinkGap, Package, PackageUsers, UserGap, addresses_of, package_links, users_of, uses_of,
};
use ploke_db::{Database, to_uuid};
use ploke_transform::transform::rows_of_crate;
use syn_parser::error::SynParserError;
use syn_parser::{KnownPackages, parse_crate_with_packages, parse_workspace};
use tempfile::TempDir;
use uuid::Uuid;

const CORE: &str = r#"
pub mod light {
    pub struct Lamp;
    pub enum Color { Red }
    pub trait Shine { fn shine(&self); }
    pub fn glow() {}
    pub(crate) struct Wick;
    pub mod deep { pub union Bits { a: u8 } }
}
mod hidden { pub struct Shade; pub struct Cord; }
pub use hidden::Shade;
pub use light::Lamp as Lantern;
pub enum Mode { Off, Dim(u8) }
pub use Mode::Off;
pub mod modes { pub use crate::Mode::*; }
pub mod prelude { pub use crate::light::*; pub use crate::hidden::Cord; }
#[macro_export]
macro_rules! light { () => {}; }
pub mod twice { pub struct Twin; pub fn Twin() {} }
#[cfg(feature = "extra")]
pub struct Extra;
"#;

/// Names of `core-lib` go through this package.
const MIDDLE: &str = r#"
pub use core_lib;
pub use core_lib::light::Color as Hue;
pub mod all { pub use core_lib::prelude::*; pub use core_lib::Extra; }
pub mod other { pub use serde::*; pub struct Own; }
pub type Alias = core_lib::Lantern;
"#;

const APP: &str = r#"
use core_lib::light::{self, Lamp, Shine};
use core_lib::prelude::*;
use renamed::Hue;
use renamed::all::Cord;
use core_lib::light;
use core_lib::twice::Twin;
use core_lib::light::Wick;
use core_lib::light::Color::Red;
use core_lib::light::Absent;
use renamed::other::Unknown;
use renamed::all::Extra;
use serde::Serialize;
use core_lib::Off;
use renamed::core_lib::modes::Dim;
mod inner { pub use core_lib::Shade; }
use inner::Shade;
pub struct Desk {
    pub lamp: Lamp,
    pub all: Vec<Option<light::deep::Bits>>,
    pub hue: Hue,
    pub cord: Cord,
    pub shade: Shade,
    pub through: renamed::core_lib::Lantern,
    pub by_glob: Color,
    pub alias: renamed::Alias,
    pub written: serde::Value,
}
impl Shine for Desk { fn shine(&self) {} }
impl core_lib::light::Shine for Lamp { fn shine(&self) { let _: Self; } }
"#;

pub(super) fn write(root: &Path, file: &str, text: &str) {
    let file = root.join(file);
    fs::create_dir_all(file.parent().expect("a folder")).expect("folders");
    fs::write(file, text).expect("write file");
}

fn workspace() -> TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    // Stored in the order of their names, so `app` comes before what it depends on.
    let shared = "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"core\", \"middle\"]\n\
                  [workspace.dependencies]\ncore-lib = { path = \"core\" }\n";
    write(root, "Cargo.toml", shared);
    let member = |folder: &str, name: &str, dependencies: &str, text: &str| {
        let manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\n{dependencies}"
        );
        write(root, &format!("{folder}/Cargo.toml"), &manifest);
        write(root, &format!("{folder}/src/lib.rs"), text);
    };
    member("core", "core-lib", "", CORE);
    let middle = "core-lib = { path = \"../core\" }\nserde = \"1\"\n";
    member("middle", "middle", middle, MIDDLE);
    let app = "core-lib = { workspace = true }\nserde = \"1\"\n\
               renamed = { package = \"middle\", path = \"../middle\" }\n";
    member("app", "app", app, APP);
    folder
}

/// Another member needs a package that is not on this machine, and the lock file does not have it. So nobody knows what that one
/// asks the members for.
fn hide_features(root: &Path) {
    let shared = fs::read_to_string(root.join("Cargo.toml")).expect("a manifest");
    let members = shared.replace("members = [", "members = [\"aside\", ");
    write(root, "Cargo.toml", &members);
    write(root, "Cargo.lock", "version = 4\n");
    let manifest = "[package]\nname = \"aside\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
                    [dependencies]\nploke-is-not-on-disk = \"1\"\n";
    write(root, "aside/Cargo.toml", manifest);
    write(root, "aside/src/lib.rs", "");
}

pub(super) fn index(root: &Path) -> Database {
    let db = Database::init_with_schema().expect("database");
    let parsed = parse_workspace(root, None).expect("the workspace parses");
    db.store_workspace(parsed).expect("stored");
    db
}

/// Returns how many rows were written, for each package that was stored.
pub(super) fn store(db: &Database, root: &Path) -> BTreeMap<String, usize> {
    store_beside(db, root, &[])
}

/// The same while the files of the packages in the folders `broken` cannot be read.
pub(super) fn store_beside(
    db: &Database,
    root: &Path,
    broken: &[PathBuf],
) -> BTreeMap<String, usize> {
    let known = KnownPackages::default();
    let read = |root: &Path| match broken.iter().any(|one| one == root) {
        true => Err(SynParserError::InternalState("broken".to_string())),
        false => parse_crate_with_packages(root, &known),
    };
    let stored = db.store_member(root, &known, &read).expect("stored");
    let unread: BTreeSet<_> = stored.unread.into_iter().map(|(root, _)| root).collect();
    assert_eq!(unread, broken.iter().cloned().collect());
    let packages = stored.packages.into_iter().map(|(root, change)| {
        let change = change.unwrap_or_else(|error| panic!("{}: {error}", root.display()));
        let folder = root.file_name().expect("a folder").to_string_lossy();
        (folder.into_owned(), change.rows)
    });
    packages.collect()
}

pub(super) fn text(value: &DataValue) -> String {
    match value {
        DataValue::Str(text) => text.to_string(),
        DataValue::List(names) => names.iter().map(text).collect::<Vec<_>>().join("::"),
        DataValue::Null => String::new(),
        other => panic!("not text: {other:?}"),
    }
}

/// The name of every item, with the path of its module.
fn places(db: &Database) -> BTreeMap<Uuid, String> {
    let mut places = BTreeMap::new();
    for table in ["struct", "enum", "union", "trait", "type_alias", "function"] {
        let script = format!(
            "?[id, path, name] := *{table} {{ id, name, module_id @ 'NOW' }}, *module {{ id: module_id, path @ 'NOW' }}"
        );
        for row in db.raw_query(&script).expect("items").rows {
            let place = format!("{table} {}::{}", text(&row[1]), text(&row[2]));
            places.insert(to_uuid(&row[0]).expect("an ID"), place);
        }
    }
    let script = "?[id, path, of, name] := *variant { id, name, owner_id @ 'NOW' },
        *enum { id: owner_id, name: of, module_id @ 'NOW' }, *module { id: module_id, path @ 'NOW' }";
    for row in db.raw_query(script).expect("variants").rows {
        let names = [text(&row[1]), text(&row[2]), text(&row[3])];
        places.insert(
            to_uuid(&row[0]).expect("an ID"),
            format!("variant {}", names.join("::")),
        );
    }
    for table in ["module", "macro"] {
        let column = if table == "module" { "path" } else { "name" };
        let script = format!("?[id, {column}] := *{table} {{ id, {column} @ 'NOW' }}");
        for row in db.raw_query(&script).expect("items").rows {
            let place = format!("{table} {}", text(&row[1]));
            places.insert(to_uuid(&row[0]).expect("an ID"), place);
        }
    }
    places
}

fn outcomes(db: &Database) -> BTreeSet<(String, String, String)> {
    outcomes_of(db, "app")
}

/// Every name that leads out of `member`: its path, the kind of what is written, and where it leads.
pub(super) fn outcomes_of(db: &Database, member: &str) -> BTreeSet<(String, String, String)> {
    let places = places(db);
    let mut found = BTreeSet::new();
    let of_member = format!(
        "of_member[id] := *crate_context {{ name, id: crate @ 'NOW' }}, name == '{member}',
            *crate_ids {{ namespace: crate, relation, ids }}, relation == 'outside_name', id in ids"
    );
    let script = "
        ?[path, kind, target, table] := of_member[id], *outside_name { source_id: id, kind, path @ 'NOW' },
            *outside_link { source_id: id, target_id: target, target_table: table @ 'NOW' }";
    for row in db
        .raw_query(&format!("{of_member}{script}"))
        .expect("links")
        .rows
    {
        let target = &places[&to_uuid(&row[2]).expect("an ID")];
        assert!(target.starts_with(&text(&row[3])), "{target}: {row:?}");
        found.insert((text(&row[0]), text(&row[1]), target.clone()));
    }
    let script = "
        ?[path, kind, cause, detail] := of_member[id], *outside_name { source_id: id, kind, path @ 'NOW' },
            *outside_gap { source_id: id, cause, detail @ 'NOW' }";
    for row in db
        .raw_query(&format!("{of_member}{script}"))
        .expect("gaps")
        .rows
    {
        let gap = format!("{} {}", text(&row[2]), text(&row[3]));
        found.insert((text(&row[0]), text(&row[1]), gap.trim().to_string()));
    }
    found
}

fn expected() -> BTreeSet<(String, String, String)> {
    let expected = [
        // Imports
        ("core_lib::light", "Import", "module crate::light"),
        (
            "core_lib::light::Lamp",
            "Import",
            "struct crate::light::Lamp",
        ),
        (
            "core_lib::light::Shine",
            "Import",
            "trait crate::light::Shine",
        ),
        ("core_lib::prelude", "Import", "module crate::prelude"),
        ("renamed::Hue", "Import", "enum crate::light::Color"),
        ("renamed::all::Cord", "Import", "struct crate::hidden::Cord"),
        ("core_lib::Off", "Import", "variant crate::Mode::Off"),
        (
            "renamed::core_lib::modes::Dim",
            "Import",
            "variant crate::Mode::Dim",
        ),
        // A module and a macro have the same name.
        ("core_lib::light", "Import", "macro light"),
        (
            "core_lib::twice::Twin",
            "Import",
            "struct crate::twice::Twin",
        ),
        (
            "core_lib::twice::Twin",
            "Import",
            "function crate::twice::Twin",
        ),
        ("core_lib::Shade", "Import", "struct crate::hidden::Shade"),
        // Types and traits
        (
            "core_lib::light::Lamp",
            "Ordinary",
            "struct crate::light::Lamp",
        ),
        (
            "core_lib::light::deep::Bits",
            "Ordinary",
            "union crate::light::deep::Bits",
        ),
        ("renamed::Hue", "Ordinary", "enum crate::light::Color"),
        (
            "renamed::all::Cord",
            "Ordinary",
            "struct crate::hidden::Cord",
        ),
        ("core_lib::Shade", "Ordinary", "struct crate::hidden::Shade"),
        (
            "renamed::core_lib::Lantern",
            "Ordinary",
            "struct crate::light::Lamp",
        ),
        (
            "core_lib::prelude::Color",
            "Ordinary",
            "enum crate::light::Color",
        ),
        ("renamed::Alias", "Ordinary", "type_alias crate::Alias"),
        (
            "core_lib::light::Shine",
            "Trait",
            "trait crate::light::Shine",
        ),
        // No link, with the cause
        (
            "core_lib::light::Wick",
            "Import",
            "NotExported core_lib::light::Wick",
        ),
        (
            "core_lib::light::Absent",
            "Import",
            "NotExported core_lib::light::Absent",
        ),
        ("core_lib::light::Color::Red", "Import", "InsideItem"),
        ("renamed::other::Unknown", "Import", "MaybeFromGlob serde"),
        ("serde::Serialize", "Import", "NotStored serde"),
        (
            "renamed::all::Extra",
            "Import",
            "NotExported core_lib::Extra",
        ),
        ("serde::Value", "Ordinary", "NotStored serde"),
        // A glob import could have brought these.
        ("core_lib::prelude::Vec", "Ordinary", "StandardLibrary"),
        ("std::prelude::v1::Vec", "Ordinary", "StandardLibrary"),
        ("core_lib::prelude::Option", "Ordinary", "StandardLibrary"),
        ("std::prelude::v1::Option", "Ordinary", "StandardLibrary"),
        // And a module called like each of these packages. It has none, so the package is meant.
        (
            "core_lib::prelude::core_lib::light::Shine",
            "Trait",
            "trait crate::light::Shine",
        ),
        (
            "core_lib::prelude::renamed::Alias",
            "Ordinary",
            "type_alias crate::Alias",
        ),
        (
            "core_lib::prelude::renamed::core_lib::Lantern",
            "Ordinary",
            "struct crate::light::Lamp",
        ),
        (
            "core_lib::prelude::serde::Value",
            "Ordinary",
            "NotStored serde",
        ),
    ];
    let expected = expected.into_iter();
    expected
        .map(|(path, kind, to)| (path.to_string(), kind.to_string(), to.to_string()))
        .collect()
}

#[track_caller]
pub(super) fn assert_same(
    found: BTreeSet<(String, String, String)>,
    expected: BTreeSet<(String, String, String)>,
) {
    let missing: Vec<_> = expected.difference(&found).collect();
    let extra: Vec<_> = found.difference(&expected).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "missing {missing:#?}\nnot expected {extra:#?}"
    );
}

/// `db` has the rows that a new database would have.
#[track_caller]
pub(super) fn assert_like_new(db: &Database, root: &Path) {
    assert_same_rows(db, &index(root));
    assert_ways_back(db);
}

/// Each package has the same rows in both, without what only says when and from which files they were made.
#[track_caller]
pub(super) fn assert_same_rows(db: &Database, fresh: &Database) {
    let crates = fresh.list_crate_context_rows().expect("crates");
    assert_eq!(
        db.list_crate_context_rows().expect("crates").len(),
        crates.len()
    );
    for found in crates {
        let rows = |db: &Database| rows_of_crate(db, found.namespace).expect("rows");
        for (now, new) in rows(db).into_iter().zip(rows(fresh)) {
            assert_eq!(now, new, "`{}` of `{}`", now.table, found.name);
        }
    }
}

/// `outside_user` has each link the other way round, with the item that a gap reached, and nothing else.
#[track_caller]
fn assert_ways_back(db: &Database) {
    let pairs = |script: &str| -> BTreeSet<_> {
        let rows = db.raw_query(script).expect("pairs").rows;
        let id = |value: &DataValue| to_uuid(value).expect("an ID");
        rows.iter().map(|row| (id(&row[0]), id(&row[1]))).collect()
    };
    let links = "?[target_id, source_id] := *outside_link { source_id, target_id @ 'NOW' }
        ?[target_id, source_id] := *outside_gap { source_id, reached_id: target_id @ 'NOW' }, target_id != null";
    let users = "?[target_id, source_id] := *outside_user { target_id, source_id @ 'NOW' }";
    let links = pairs(links);
    assert!(!links.is_empty());
    assert_eq!(pairs(users), links);
}

fn id_of(db: &Database, place: &str) -> Uuid {
    let places = places(db);
    let mut found = places.iter().filter(|(_, found)| *found == place);
    *found.next().unwrap_or_else(|| panic!("no {place}")).0
}

/// Those that are known.
pub(super) fn found_users(db: &Database, item: Uuid) -> BTreeMap<Package, PackageUsers> {
    match users_of(db, item).expect("users") {
        Answer::All(found) => found,
        Answer::AtLeast(at_least) => at_least.found,
    }
}

/// Why there can be more, without the possible users.
fn missing_users(db: &Database, place: &str) -> Vec<UserGap> {
    let Answer::AtLeast(at_least) = users_of(db, id_of(db, place)).expect("users") else {
        return Vec::new();
    };
    let gaps = at_least.gaps().iter();
    let gaps = gaps.filter(|gap| !matches!(gap, UserGap::Names { .. }));
    gaps.cloned().collect()
}

/// Each user of an item: its package, how it uses the item, and its address or the module of the `use` line.
fn users(db: &Database, place: &str) -> BTreeSet<String> {
    let mut lines = BTreeSet::new();
    for (package, users) in found_users(db, id_of(db, place)) {
        lines.extend(lines_of(db, &package, users));
    }
    lines
}

fn lines_of(db: &Database, package: &Package, users: PackageUsers) -> BTreeSet<String> {
    let mut lines = BTreeSet::new();
    for (id, kinds) in users.items {
        let address = addresses_of(db, &[id].into())
            .expect("an address")
            .remove(0);
        let path = address.module_path.join("::");
        let line = format!(
            "{package} {kinds:?} {} {path}::{}",
            address.kind, address.name
        );
        lines.insert(line);
    }
    #[cfg(feature = "body_uses")]
    for address in addresses_of(db, &users.code.into_keys().collect()).expect("addresses") {
        let path = address.module_path.join("::");
        lines.insert(format!(
            "{package} code {} {path}::{}",
            address.kind, address.name
        ));
    }
    for (how, modules) in [("use", users.imports), ("glob", users.globs)] {
        let modules = modules.iter().map(|module| module.module_path.join("::"));
        lines.extend(modules.map(|module| format!("{package} {how} {module}")));
    }
    lines
}

/// Those that may use an item, with the reason why it is not sure.
fn possible_users(db: &Database, place: &str) -> BTreeSet<String> {
    let Answer::AtLeast(at_least) = users_of(db, id_of(db, place)).expect("users") else {
        return BTreeSet::new();
    };
    let possible = at_least.gaps().iter().filter_map(|gap| match gap {
        UserGap::Names { cause, users } => Some((cause.clone(), users.clone())),
        _ => None,
    });
    let lines = possible.flat_map(|(cause, users)| {
        let lines = users
            .into_iter()
            .flat_map(|(package, users)| lines_of(db, &package, users));
        lines
            .map(|line| format!("{line}: {cause}"))
            .collect::<Vec<_>>()
    });
    lines.collect()
}

fn lines(lines: &[&str]) -> BTreeSet<String> {
    lines.iter().map(|line| line.to_string()).collect()
}

#[test]
fn an_item_knows_its_users_in_all_members() {
    let folder = workspace();
    let root = folder.path();
    let db = index(root);
    assert_ways_back(&db);
    let lamp = [
        "app 0.1.0 use crate",
        "app 0.1.0 glob crate",
        "app 0.1.0 {Field} struct crate::Desk",
        "app 0.1.0 {Impl} impl crate::Shine for Lamp",
        "core-lib 0.1.0 use crate",
        "core-lib 0.1.0 glob crate::prelude",
        "middle 0.1.0 glob crate::all",
        "middle 0.1.0 {Signature} type_alias crate::Alias",
    ];
    assert_eq!(users(&db, "struct crate::light::Lamp"), lines(&lamp));
    let shine = [
        "app 0.1.0 use crate",
        "app 0.1.0 glob crate",
        "app 0.1.0 {Impl} impl crate::Shine for Desk",
        "app 0.1.0 {Impl} impl crate::Shine for Lamp",
        "core-lib 0.1.0 glob crate::prelude",
        "middle 0.1.0 glob crate::all",
    ];
    assert_eq!(users(&db, "trait crate::light::Shine"), lines(&shine));
    // `use core_lib::light::Color::Red` uses the enum.
    let color = users(&db, "enum crate::light::Color");
    assert!(color.contains("middle 0.1.0 use crate"), "{color:?}");
    assert!(color.contains("app 0.1.0 use crate"), "{color:?}");
    assert_eq!(
        users(&db, "struct crate::light::Wick"),
        lines(&[
            "app 0.1.0 glob crate",
            "core-lib 0.1.0 glob crate::prelude",
            "middle 0.1.0 glob crate::all",
        ])
    );
    assert_eq!(
        users(&db, "struct crate::Desk"),
        lines(&["app 0.1.0 {Impl} impl crate::Shine for Desk"])
    );

    // Only the user is stored again.
    let changed = APP
        .replace("    pub lamp: Lamp,\n", "")
        .replace("use renamed::Hue;", "");
    write(
        root,
        "app/src/lib.rs",
        &format!("{changed}pub fn new(_: &[Lamp]) {{}}\n"),
    );
    store(&db, &root.join("app"));
    assert_ways_back(&db);
    let mut now = lines(&lamp);
    assert!(now.contains("app 0.1.0 {Field} struct crate::Desk"));
    // `through` still has the type
    now.insert("app 0.1.0 {Signature} function crate::new".to_string());
    assert_eq!(users(&db, "struct crate::light::Lamp"), now);
}

#[test]
fn a_use_of_a_variant_counts_for_its_enum() {
    let folder = workspace();
    let root = folder.path();
    let modes = r#"
pub mod modes { pub enum Mode { Off, On } }
pub mod by_name { use super::modes::Mode::Off; }
pub mod by_glob { use super::modes::Mode::*; }
"#;
    write(root, "app/src/lib.rs", &format!("{APP}{modes}"));
    let db = index(root);
    let expected = [
        "app 0.1.0 glob crate::by_glob",
        "app 0.1.0 use crate::by_name",
    ];
    assert_eq!(users(&db, "enum crate::modes::Mode"), lines(&expected));
}

/// Names that may lead to an item, but for something that ploke does not know.
fn open_names() -> TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    write(
        root,
        "Cargo.toml",
        "[workspace]\nresolver = \"2\"\nmembers = [\"alone\", \"app\", \"base\", \"middle\"]\n",
    );
    let member = |name: &str, more: &str, text: &str| {
        let manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{more}"
        );
        write(root, &format!("{name}/Cargo.toml"), &manifest);
        write(root, &format!("{name}/src/lib.rs"), text);
    };
    let base = "
pub mod signs {
    pub struct Neon;
    pub struct Bulb;
    pub struct Tube;
    pub enum Mode { Off }
    pub use Bulb as Globe;
}
#[cfg(feature = \"extra\")]
pub use signs::*;
";
    member("base", "[features]\nextra = []\n", base);
    member("alone", "[features]\nextra = []\n", "");
    let middle = "
pub mod made { absent! { pub use base::signs::*; } }
pub mod all { pub use serde::*; }
";
    let needs = "[dependencies]\nbase = { path = \"../base\" }\nserde = \"1\"\n";
    member("middle", needs, middle);
    let app = "
use base::Mode::Off;
use base::Neon;
pub struct Sign { pub neon: base::Neon, pub known: base::signs::Tube, pub tube: base::Tube }
pub fn screw(_: middle::made::Bulb) {}
pub fn turn(_: &middle::made::Globe) {}
pub fn bend(_: Vec<middle::all::Tube>) {}
pub fn other(_: alone::Neon, _: serde::Neon, _: base::Neo) {}
";
    let needs = "[dependencies]\nalone = { path = \"../alone\" }\nbase = { path = \"../base\" }\n\
                 middle = { path = \"../middle\" }\nserde = \"1\"\n";
    member("app", needs, app);
    hide_features(root);
    folder
}

#[test]
fn users_that_are_not_sure_are_told_with_the_reason() {
    let folder = open_names();
    let db = index(folder.path());
    let possible = |place: &str| possible_users(&db, place);
    let feature = "not found; a feature of the package that is off may bring it";
    let of_feature = |line: &str| format!("{line}: {feature}");
    // `alone` cannot have it, and neither can `serde`, which comes from a registry.
    assert_eq!(
        possible("struct crate::signs::Neon"),
        BTreeSet::from([
            of_feature("app 0.1.0 {Field} struct crate::Sign"),
            of_feature("app 0.1.0 use crate"),
        ])
    );
    assert_eq!(
        possible("struct crate::signs::Bulb"),
        ["screw", "turn"]
            .map(|name| {
                format!(
                    "app 0.1.0 {{Signature}} function crate::{name}: \
                     not found; a macro call that is not expanded, or an item that is not read, may make it"
                )
            })
            .into()
    );
    // `Sign` has it for sure in another field.
    assert_eq!(
        possible("struct crate::signs::Tube"),
        lines(&["app 0.1.0 {Signature} function crate::bend: \
                 it may come from a `pub use` of all of serde, which is not loaded"])
    );
    assert_eq!(
        possible("enum crate::signs::Mode"),
        BTreeSet::from([of_feature("app 0.1.0 use crate")])
    );
    assert_eq!(possible("struct crate::Sign"), BTreeSet::new());
}

/// Another package that is not loaded could pass an item on, if it can depend on the package of the item.
#[test]
fn a_package_that_is_not_loaded_counts_if_it_can_have_the_item() {
    let folder = open_names();
    let db = Database::init_with_schema().expect("database");
    for member in ["alone", "base", "app"] {
        store(&db, &folder.path().join(member));
    }
    assert_eq!(
        possible_users(&db, "struct crate::signs::Bulb"),
        ["screw", "turn"]
            .map(|name| {
                format!("app 0.1.0 {{Signature}} function crate::{name}: the package middle is not loaded")
            })
            .into()
    );
}

#[test]
fn an_item_knows_what_it_uses_of_other_members() {
    let folder = workspace();
    let db = index(folder.path());
    let uses = |place: &str| {
        let uses = uses_of(&db, id_of(&db, place)).expect("uses");
        let items = uses.items.iter().flat_map(|(package, items)| {
            let name = |item: &ItemAddress| {
                format!(
                    "{package} {} {}::{}",
                    item.kind,
                    item.module_path.join("::"),
                    item.name
                )
            };
            items.iter().map(name).collect::<Vec<_>>()
        });
        let gaps = uses.gaps.iter().map(|(cause, paths)| {
            format!(
                "{}: {cause}",
                paths.iter().cloned().collect::<Vec<_>>().join(", ")
            )
        });
        items.chain(gaps).collect::<BTreeSet<_>>()
    };
    let desk = [
        "core-lib 0.1.0 struct crate::hidden::Cord",
        "core-lib 0.1.0 struct crate::hidden::Shade",
        "core-lib 0.1.0 struct crate::light::Lamp",
        "core-lib 0.1.0 enum crate::light::Color",
        "core-lib 0.1.0 trait crate::light::Shine",
        "core-lib 0.1.0 union crate::light::deep::Bits",
        "middle 0.1.0 type_alias crate::Alias",
        "serde::Value: the package serde is not loaded",
    ];
    assert_eq!(uses("struct crate::Desk"), lines(&desk));
    assert_eq!(
        uses("type_alias crate::Alias"),
        lines(&["core-lib 0.1.0 struct crate::light::Lamp"])
    );
    assert_eq!(uses("struct crate::light::Lamp"), lines(&[]));
}

#[test]
fn a_package_says_what_depends_on_what() {
    let folder = workspace();
    let db = index(folder.path());
    let crates = db.list_crate_context_rows().expect("crates");
    let links = |name: &str| {
        let found = crates
            .iter()
            .find(|found| found.name == name)
            .expect("a member");
        let links = package_links(&db, found.namespace)
            .expect("an answer")
            .expect("loaded");
        let depends = links
            .depends_on
            .iter()
            .map(|on| format!("on {} as {} {}", on.package, on.name, on.is_loaded));
        let users = links
            .used_by
            .iter()
            .map(|(package, is_dev)| format!("by {package} {is_dev}"));
        depends.chain(users).collect::<BTreeSet<_>>()
    };
    assert_eq!(
        links("core-lib"),
        lines(&["by app 0.1.0 false", "by middle 0.1.0 false"])
    );
    assert_eq!(
        links("middle"),
        lines(&[
            "by app 0.1.0 false",
            "on core-lib as core_lib true",
            "on serde as serde false"
        ])
    );
    assert_eq!(package_links(&db, Uuid::nil()).expect("an answer"), None);
}

#[test]
fn names_of_other_members_lead_to_their_items() {
    let folder = workspace();
    assert_same(outcomes(&index(folder.path())), expected());
}

/// `Desk` has a field of type `Lamp`, and the text of `Lamp` is in the other package.
#[test]
fn a_type_in_a_signature_leads_to_its_definition() {
    let folder = workspace();
    let db = index(folder.path());
    let script = "?[file, name] := *struct { id: desk, name: owner @ 'NOW' }, owner == 'Desk',
            *field { owner_id: desk, name: field, type_id @ 'NOW' }, field == 'lamp',
            *outside_link { source_id: type_id, target_id @ 'NOW' },
            *struct { id: target_id, name, module_id @ 'NOW' }, *module { id: module_id, path @ 'NOW' },
            *module_at { namespace, module_id @ 'NOW' }, *crate_context { id: namespace, root_path: file @ 'NOW' }";
    let rows = db.raw_query(script).expect("the definition").rows;
    let found: Vec<_> = rows
        .iter()
        .map(|row| (text(&row[0]), text(&row[1])))
        .collect();
    let core = folder.path().join("core").display().to_string();
    assert_eq!(found, [(core, "Lamp".to_string())]);
}

#[test]
fn links_follow_when_a_member_is_stored_again() {
    let folder = workspace();
    let root = folder.path();
    hide_features(root);
    let db = index(root);

    // Nothing changed: no row is written.
    for member in ["app", "core", "middle"] {
        let again = store(&db, &root.join(member));
        assert_eq!(again, BTreeMap::from([(member.to_string(), 0)]));
    }

    // The user changes.
    write(
        root,
        "app/src/lib.rs",
        &format!("{APP}pub fn new(_: Lamp) {{}}\n"),
    );
    store(&db, &root.join("app"));
    assert_same(outcomes(&db), expected());
    assert_like_new(&db, root);

    // A name goes, another one comes, and one moves. `app` is not stored again, and sees two of them through `middle`.
    let changed = CORE
        .replace("pub struct Cord;", "")
        .replace("pub use crate::hidden::Cord;", "pub struct Cord;")
        .replace("pub fn glow() {}", "pub struct Absent;")
        .replace("pub enum Color { Red }", "pub struct Color;");
    write(root, "core/src/lib.rs", &changed);
    store(&db, &root.join("core"));
    let mut now = expected();
    let mut turn = |path: &str, kind: &str, old: &str, new: &str| {
        let row = |to: &str| (path.to_string(), kind.to_string(), to.to_string());
        assert!(now.remove(&row(old)), "{path}");
        now.insert(row(new));
    };
    for kind in ["Import", "Ordinary"] {
        let (old, new) = ("struct crate::hidden::Cord", "struct crate::prelude::Cord");
        turn("renamed::all::Cord", kind, old, new);
        let (old, new) = ("enum crate::light::Color", "struct crate::light::Color");
        turn("renamed::Hue", kind, old, new);
    }
    let (old, new) = ("enum crate::light::Color", "struct crate::light::Color");
    turn("core_lib::prelude::Color", "Ordinary", old, new);
    let (old, new) = (
        "NotExported core_lib::light::Absent",
        "struct crate::light::Absent",
    );
    turn("core_lib::light::Absent", "Import", old, new);
    assert_same(outcomes(&db), now);
    assert_like_new(&db, root);

    // `core` gets a feature that can be on, and `app` sees that through the one in the middle.
    let manifest = fs::read_to_string(root.join("core/Cargo.toml")).expect("the manifest");
    write(
        root,
        "core/Cargo.toml",
        &format!("{manifest}\n[features]\nextra = []\n"),
    );
    store(&db, &root.join("core"));
    let extra = "MaybeFromFeature core_lib::Extra".to_string();
    let extra = (
        "renamed::all::Extra".to_string(),
        "Import".to_string(),
        extra,
    );
    assert!(outcomes(&db).contains(&extra));
    assert_like_new(&db, root);

    // One in the middle changes.
    write(
        root,
        "middle/src/lib.rs",
        &MIDDLE.replace(" as Hue", " as Tint"),
    );
    store(&db, &root.join("middle"));
    let hue = (
        "renamed::Hue".into(),
        "Import".into(),
        "NotExported renamed::Hue".into(),
    );
    assert!(outcomes(&db).contains(&hue));
    assert_like_new(&db, root);
}

#[test]
fn the_order_of_storing_does_not_matter() {
    let folder = workspace();
    let root = folder.path();
    for order in [["core", "middle", "app"], ["app", "middle", "core"]] {
        let db = Database::init_with_schema().expect("database");
        for member in order {
            store(&db, &root.join(member));
        }
        assert_same(outcomes(&db), expected());
        assert_ways_back(&db);
    }
}

#[tokio::test]
async fn no_link_leads_to_a_removed_member() {
    let folder = workspace();
    // No glob import stands beside this name.
    let plain = format!("{APP}mod plain {{ pub struct Plain(renamed::Alias); }}\n");
    write(folder.path(), "app/src/lib.rs", &plain);
    let db = index(folder.path());
    let crates = db.list_crate_context_rows().expect("crates");
    let core = crates.iter().find(|found| found.name == "core-lib");
    let core = core.expect("the member").namespace;
    let before = self::outcomes(&db);
    let artifact = db.export_namespace(core).expect("exported");
    db.remove_namespace(core).await.expect("removed");
    assert_ways_back(&db);

    let outcomes = outcomes(&db);
    let row = |path: &str, kind: &str, to: &str| (path.to_string(), kind.to_string(), to.into());
    let lamp = |kind: &str| row("core_lib::light::Lamp", kind, "NotStored core-lib");
    assert!(outcomes.contains(&lamp("Import")) && outcomes.contains(&lamp("Ordinary")));
    let alias = row("renamed::Alias", "Ordinary", "type_alias crate::Alias");
    assert!(outcomes.contains(&alias), "the other member is still there");
    // `use core_lib::prelude::*` in the root is asked before the packages, and what it brings is not known now. So there the
    // same name is a doubt, and no other link is left.
    let open = row("renamed::Alias", "Ordinary", "NotStored core-lib");
    assert!(outcomes.contains(&open), "{outcomes:#?}");
    let is_gap = |end: &str| end.starts_with("NotStored ") || end.starts_with("MaybeFromGlob ");
    let mut others = outcomes.iter().filter(|one| **one != alias);
    assert!(others.all(|(_, _, end)| is_gap(end)), "{outcomes:#?}");

    db.import_namespace(&artifact).await.expect("imported");
    assert_eq!(self::outcomes(&db), before, "the links are back");
    assert_ways_back(&db);
}

#[tokio::test]
async fn a_package_that_no_workspace_lists_is_not_exported() {
    let folder = workspace();
    let root = std::fs::canonicalize(folder.path()).expect("the root");
    let db = Database::init_with_schema().expect("database");
    store(&db, &root.join("middle"));
    let crates = db.list_crate_context_rows().expect("crates");
    let refused = db.export_namespace(crates[0].namespace);
    let refused = refused.expect_err("no workspace").to_string();
    let folder = root.join("middle").display().to_string();
    assert!(refused.contains("no stored workspace lists"), "{refused}");
    assert!(refused.contains(&folder), "{refused}");
}

/// A workspace of one package. Its row stands beside the one of the open workspace until that is closed.
fn store_other_workspace(db: &Database) -> TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    write(root, "Cargo.toml", "[workspace]\nmembers = [\"lone\"]\n");
    let manifest = "[package]\nname = \"lone\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    write(root, "lone/Cargo.toml", manifest);
    write(root, "lone/src/lib.rs", "pub fn alone() {}\n");
    let parsed = parse_workspace(root, None).expect("the workspace parses");
    db.store_workspace(parsed).expect("stored");
    folder
}

const TWO_ROWS: &str = "expected at most one workspace_metadata row, found 2";

#[tokio::test]
async fn a_member_is_not_removed_or_imported_beside_a_second_workspace() {
    let folder = workspace();
    let db = index(folder.path());
    let crates = db.list_crate_context_rows().expect("crates");
    let of = |name: &str| {
        let found = crates.iter().find(|found| found.name == name);
        found.expect("the member").namespace
    };
    let artifact = db.export_namespace(of("core-lib")).expect("exported");
    db.remove_namespace(of("core-lib")).await.expect("removed");
    let _other = store_other_workspace(&db);

    let refused = db.import_namespace(&artifact).await;
    let refused = format!("{:?}", refused.expect_err("two workspaces"));
    assert!(refused.contains(TWO_ROWS), "{refused}");
    let refused = db.remove_namespace(of("middle")).await;
    let refused = refused.expect_err("two workspaces").to_string();
    assert!(refused.contains(TWO_ROWS), "{refused}");
}

#[tokio::test]
async fn an_import_that_names_no_member_is_refused() {
    let folder = workspace();
    let db = index(folder.path());
    let crates = db.list_crate_context_rows().expect("crates");
    let core = crates.iter().find(|found| found.name == "core-lib");
    let core = core.expect("the member").namespace;
    let mut artifact = db.export_namespace(core).expect("exported");
    db.remove_namespace(core).await.expect("removed");
    let exports = artifact.relation_exports.iter_mut();
    let mut exports = exports.filter(|table| table.relation == "workspace_metadata");
    let table = exports.next().expect("the workspace");
    let mut columns = table.key_fields.iter().chain(&table.val_fields);
    let members = columns
        .position(|name| name == "members")
        .expect("a column");
    table.rows[0][members] = DataValue::List(Vec::new());

    let refused = db.import_namespace(&artifact).await;
    let refused = format!("{:?}", refused.expect_err("no member"));
    assert!(refused.contains("had no member"), "{refused}");
}

/// What `/index` of another workspace does: both rows are there until the first workspace is closed.
#[tokio::test]
async fn a_workspace_is_closed_when_another_is_indexed() {
    let folder = workspace();
    let db = index(folder.path());
    let other = store_other_workspace(&db);
    let root = std::fs::canonicalize(other.path()).expect("the root");

    let closed = db.keep_only_workspace(&root, &[root.join("lone")]).await;
    let closed = closed.expect("the first workspace is closed");
    assert_eq!(BTreeSet::from_iter(closed).len(), 3);
    let left = db.list_crate_context_rows().expect("crates");
    assert_eq!(left.len(), 1);
    let rows = db.raw_query("?[root_path] := *workspace_metadata { root_path @ 'NOW' }");
    let rows = rows.expect("workspaces").rows;
    assert_eq!(rows, [[DataValue::from(root.display().to_string())]]);
}

/// `/load crates` takes a package from another database. Links lead to it and from it as if it had been parsed here.
#[tokio::test]
async fn an_imported_member_is_linked() {
    let folder = workspace();
    let root = folder.path();
    let full = index(root);
    let crates = full.list_crate_context_rows().expect("crates");
    let artifact = |name: &str| {
        let found = crates.iter().find(|found| found.name == name);
        let namespace = found.expect("the member").namespace;
        full.export_namespace(namespace).expect("exported")
    };

    let db = Database::init_with_schema().expect("database");
    store(&db, &root.join("app"));
    db.import_namespace(&artifact("middle"))
        .await
        .expect("imported");
    let missing = (
        "renamed::Hue".into(),
        "Import".into(),
        "NotStored core-lib".into(),
    );
    assert!(outcomes(&db).contains(&missing), "`core` is not here yet");
    db.import_namespace(&artifact("core-lib"))
        .await
        .expect("imported");
    assert_same(outcomes(&db), expected());
    assert_ways_back(&db);

    // The rows of `app` say where its names led in the other database.
    let db = Database::init_with_schema().expect("database");
    db.import_namespace(&artifact("app"))
        .await
        .expect("imported");
    let linked = "?[id] := *outside_link { source_id: id @ 'NOW' }";
    assert_eq!(db.raw_query(linked).expect("links").rows.len(), 0);
    let users = "?[id] := *outside_user { source_id: id @ 'NOW' }";
    assert_eq!(db.raw_query(users).expect("users").rows.len(), 0);

    // Here those rows are right as they come.
    let db = Database::init_with_schema().expect("database");
    store(&db, &root.join("core"));
    store(&db, &root.join("middle"));
    db.import_namespace(&artifact("app"))
        .await
        .expect("imported");
    assert_same(outcomes(&db), expected());
    assert_ways_back(&db);
}

#[test]
fn the_manifest_says_what_depends_on_what() {
    let folder = workspace();
    let db = index(folder.path());
    let script = "?[from, name, package, source, folder, stored] :=
            *crate_context { id, name: from @ 'NOW' },
            *dependency { owner_id: id, name, package, package_id, source, folder @ 'NOW' },
            here[package_id, stored]
        here[id, stored] := *dependency { package_id: id @ 'NOW' }, *crate_context { id: found @ 'NOW' }, found == id, stored = 'yes'
        here[id, stored] := *dependency { package_id: id @ 'NOW' }, not is_here[id], stored = 'no'
        is_here[id] := *crate_context { id @ 'NOW' }";
    let rows = db.raw_query(script).expect("dependencies").rows;
    let root = folder.path().display().to_string();
    let found: BTreeSet<_> = rows
        .iter()
        .filter(|row| text(&row[2]) != "serde")
        .map(|row| {
            row.iter()
                .map(text)
                .collect::<Vec<_>>()
                .join(" ")
                .replace(&root, "")
        })
        .collect();
    let expected = [
        "app core_lib core-lib Path /core yes",
        "app renamed middle Path /middle yes",
        "middle core_lib core-lib Path /core yes",
    ];
    assert_eq!(found, expected.map(str::to_string).into());
    let serde = rows.iter().filter(|row| text(&row[2]) == "serde");
    assert!(serde.clone().all(|row| text(&row[5]) == "no"));
    assert_eq!(serde.count(), 2);
}

/// ploke reads a package with its default features. A name that another one brings must not look as if it did not exist.
#[test]
fn a_name_behind_a_feature_that_is_off_has_its_own_cause() {
    let folder = workspace();
    let root = folder.path();
    let user = format!("{APP}use core_lib::Extra;\n");
    write(root, "app/src/lib.rs", &user);
    let extra = |cause: &str| {
        let gap = format!("{cause} core_lib::Extra");
        ("core_lib::Extra".to_string(), "Import".to_string(), gap)
    };
    assert!(outcomes(&index(root)).contains(&extra("NotExported")));

    let edit = |file: &str, old: &str, new: &str| {
        let text = fs::read_to_string(root.join(file)).expect("a manifest");
        assert!(text.contains(old), "{text}");
        write(root, file, &text.replace(old, new));
    };
    edit(
        "core/Cargo.toml",
        "[dependencies]\n",
        "[features]\nextra = []\n[dependencies]\n",
    );
    // Off in the build, so the item is not there
    assert!(outcomes(&index(root)).contains(&extra("NotExported")));

    let linked = (
        "core_lib::Extra".into(),
        "Import".into(),
        "struct crate::Extra".into(),
    );
    let (path, asks) = (
        "path = \"../core\"",
        "path = \"../core\", features = [\"extra\"]",
    );
    edit("middle/Cargo.toml", path, asks);
    assert!(outcomes(&index(root)).contains(&linked));
    edit("middle/Cargo.toml", asks, path);

    hide_features(root);
    assert!(outcomes(&index(root)).contains(&extra("MaybeFromFeature")));

    edit(
        "core/Cargo.toml",
        "extra = []",
        "default = [\"extra\"]\nextra = []",
    );
    assert!(outcomes(&index(root)).contains(&linked));
}

/// Of two glob imports or a glob import and the prelude, one can still have the name. So it is not known to be of `std`,
/// and not known to be missing.
#[test]
fn a_name_is_of_std_only_if_nothing_else_can_have_it() {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    write(
        root,
        "Cargo.toml",
        "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"base\", \"option\"]\n",
    );
    let member = |name: &str, more: &str, text: &str| {
        let manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{more}"
        );
        write(root, &format!("{name}/Cargo.toml"), &manifest);
        write(root, &format!("{name}/src/lib.rs"), text);
    };
    let base = "
        pub mod plain { pub struct Known; }
        pub mod noisy { absent!(); }
        pub mod both { pub use std::collections::*; absent!(); }
        pub mod maps { pub use std::collections::*; }";
    member("base", "", base);
    member("option", "[features]\nmore = []\n", "pub struct Known;");
    let app = "
        pub mod a { use base::plain::*; pub type One = Vec<u8>; }
        pub mod b { use base::noisy::*; pub type Two = String; }
        pub mod c { use option::*; pub type Three = Option<u8>; }
        pub mod d { use base::plain::*; use base::noisy::*; pub type Four = Missing; }
        pub mod e { use base::both::*; pub type Five = HashMap; }
        pub mod f { use base::maps::*; pub type Six = HashMap; }
        pub mod g { use option::*; use base::noisy::*; pub type Seven = Box<u8>; }";
    let uses = "[dependencies]\nbase = { path = \"../base\" }\noption = { path = \"../option\" }\n";
    member("app", uses, app);

    let causes_in = |found: &BTreeSet<(String, String, String)>, name: &str| {
        let of_name = found
            .iter()
            .filter(|(path, kind, _)| kind == "Ordinary" && path.rsplit("::").next() == Some(name));
        of_name
            .map(|(_, _, end)| end.clone())
            .collect::<BTreeSet<_>>()
    };
    // The feature of `option` is off, so the name cannot be there
    let of_std = BTreeSet::from(["StandardLibrary".to_string()]);
    assert_eq!(causes_in(&outcomes(&index(root)), "Option"), of_std);

    hide_features(root);
    let found = outcomes(&index(root));
    let causes = |name: &str| causes_in(&found, name);
    let expected = [
        ("Vec", "StandardLibrary"),
        ("String", "MaybeFromMacro base::noisy::String"),
        ("Option", "MaybeFromFeature option::Option"),
        ("Missing", "MaybeFromMacro base::noisy::Missing"),
        ("Box", "MaybeFromMacro base::noisy::Box"),
    ];
    for (name, cause) in expected {
        assert_eq!(causes(name), BTreeSet::from([cause.to_string()]), "{name}");
    }
    let of_maps = ["MaybeFromMacro base::both::HashMap", "StandardLibrary"];
    assert_eq!(causes("HashMap"), of_maps.map(str::to_string).into());
}

/// A name that a module has for itself hides what `pub use other::*` brings, also for others.
#[test]
fn a_private_name_hides_that_of_a_glob_import_for_others_too() {
    let folder = tempfile::tempdir().expect("folder");
    let root = folder.path();
    write(
        root,
        "Cargo.toml",
        "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"middle\", \"base\"]\n",
    );
    let member = |name: &str, more: &str, text: &str| {
        let manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\n{more}"
        );
        write(root, &format!("{name}/Cargo.toml"), &manifest);
        write(root, &format!("{name}/src/lib.rs"), text);
    };
    member(
        "base",
        "",
        "pub struct Lamp; pub struct Bulb; pub struct Wire; pub fn wire() {}",
    );
    let middle = "
        pub mod front { pub use base::*; struct Lamp; use base::Bulb as Wire; }
        pub mod other { pub use base::*; fn Lamp() {} }
        pub mod inner { pub use crate::front::*; }
        pub mod twice { pub use crate::front::*; pub use base::*; }";
    member("middle", "base = { path = \"../base\" }\n", middle);
    let app = "
        pub mod own { pub struct Lamp; }
        pub mod a { use crate::own::*; use middle::front::*; pub type One = Lamp; pub type Two = Bulb; }
        pub mod b { use middle::front::*; pub type One = Lamp; pub type Two = Wire; }
        pub mod c { use middle::other::*; pub type One = Lamp; }
        pub mod d { use crate::own::*; use middle::inner::*; pub type One = Lamp; }
        pub mod e { use middle::twice::*; pub type One = Lamp; pub type Two = Bulb; }";
    member("app", "middle = { path = \"../middle\" }\n", app);
    let found = outcomes(&index(root));
    let found: Vec<_> = found
        .iter()
        .filter(|(_, kind, _)| kind == "Ordinary")
        .map(|(path, _, end)| format!("{path} {end}"))
        .collect();
    // What `Lamp` is in `a` and `d` is in `app` itself, as in rustc. The others do not compile there.
    let expected = [
        "middle::front::Bulb struct crate::Bulb",
        "middle::front::Lamp NotExported middle::front::Lamp",
        "middle::front::Wire NotExported middle::front::Wire",
        "middle::other::Lamp struct crate::Lamp",
        "middle::twice::Bulb struct crate::Bulb",
        "middle::twice::Lamp struct crate::Lamp",
    ];
    assert_eq!(found, expected);
}

/// What each gap of an item is, but for the possible users: `(gap, package or cause, count)`.
fn gaps_as_lines(gaps: &[UserGap]) -> BTreeSet<String> {
    let of_packages = |what: &str, packages: &BTreeMap<Package, usize>| {
        let lines = packages.iter();
        let lines = lines.map(|(package, count)| format!("{what}: {count} in {}", package.name));
        lines.collect::<Vec<_>>()
    };
    let lines = gaps.iter().flat_map(|gap| match gap {
        UserGap::Bodies => vec!["bodies".to_string()],
        #[cfg(feature = "body_uses")]
        UserGap::Code(gap) => vec![format!("in code: {gap}")],
        UserGap::Names { .. } => Vec::new(),
        UserGap::OtherNames { cause, count } => vec![format!("other names: {count} {cause:?}")],
        UserGap::Macros(packages) => of_packages("macros", packages),
        UserGap::Unread(packages) => of_packages("unread", packages),
        UserGap::NotLoaded(packages) => vec![format!("not loaded: {packages:?}")],
    });
    lines.collect()
}

/// `users_of` never says that it has all if something could hide a user.
#[test]
fn what_can_hide_a_user_is_told() {
    let folder = open_names();
    let root = folder.path();
    let db = index(root);
    let missing = |db: &Database, place: &str| gaps_as_lines(&missing_users(db, place));
    // Only `alone` is without anything open
    #[cfg(feature = "body_uses")]
    assert!(matches!(
        users_of(&db, id_of(&db, "struct crate::Sign")),
        Ok(Answer::All(_))
    ));
    let neon = missing(&db, "struct crate::signs::Neon");
    let expected = [
        #[cfg(not(feature = "body_uses"))]
        "bodies",
        "macros: 1 in middle",
        // `base::Neo`, `base::Tube` and `base::Mode::Off`
        "other names: 3 MaybeFromFeature",
        // `middle::made::Bulb` and `middle::made::Globe`
        "other names: 2 MaybeFromMacro",
        "other names: 1 MaybeFromGlob(\"serde\")",
    ];
    assert_eq!(neon, lines(&expected));

    // A name in its own package that a macro, or nothing that ploke knows, gives
    let base = "
pub struct Target;
pub struct Other;
pub mod made { absent! { pub use crate::Target; pub use crate::Other as Same; } }
pub mod by_macro { use crate::made::*; pub fn first(_: Target) {} pub fn second(_: Same) {} }
pub fn third(_: made::Target) {}
#[gone::wrap] pub fn fourth() {}
trait Quick = Send;
";
    write(root, "base/src/lib.rs", base);
    store(&db, &root.join("base"));
    let names = possible_users(&db, "struct crate::Target");
    let user =
        |place: &str, cause: LinkGap| format!("base 0.1.0 {{Signature}} function {place}: {cause}");
    let by_glob = LinkGap::MaybeFromGlob(String::new());
    let expected = [
        user("crate::by_macro::first", by_glob),
        user("crate::third", LinkGap::MaybeFromMacro),
    ];
    assert_eq!(names, expected.into());
    let found = missing(&db, "struct crate::Target");
    assert!(found.contains("macros: 2 in base"), "{found:?}");
    assert!(found.contains("unread: 1 in base"), "{found:?}");
    // `second` can have it too
    let same = "other names: 1 MaybeFromGlob(\"\")";
    assert!(found.contains(same), "{found:?}");
}

/// `u16` below `use other::*` is a type of the other package if that has one, as in rustc. If it is not known whether it
/// has one, neither of the two is told.
#[test]
fn a_type_from_a_glob_import_comes_before_a_built_in_one() {
    let folder = workspace();
    let root = folder.path();
    let more = "\
#[allow(non_camel_case_types)] pub struct u16;
pub mod u32 {}
pub fn u8() {}
pub mod of_std { pub use std::*; pub use std::primitive::*; }
pub mod kinds { #[allow(non_camel_case_types)] pub type bool = crate::light::Lamp; }
";
    let core = format!("{CORE}{more}");
    write(root, "core/src/lib.rs", &core);
    // What each built-in name in a signature of `app` means. A name that only the language can have is not here.
    let meanings = |db: &Database| -> BTreeSet<String> {
        let all = outcomes(db).into_iter();
        let all = all.filter_map(|(path, _, end)| {
            let name = path.strip_prefix("std::primitive::")?;
            Some(format!("{name}: {end}"))
        });
        all.collect()
    };
    let ask = |app: &str| {
        write(root, "app/src/lib.rs", app);
        meanings(&index(root))
    };

    let app = "use core_lib::*; use core_lib::kinds::*;
        pub fn go(_: &u16, _: u32, _: Vec<u8>, _: [u64; 1], _: bool) {}";
    let wanted = [
        "bool: type_alias crate::kinds::bool",
        "u16: struct crate::u16",
        "u32: StandardLibrary",
        "u64: StandardLibrary",
        "u8: StandardLibrary",
    ];
    assert_eq!(ask(app), lines(&wanted));
    // Also in the places that are no function, and in an impl of the type.
    let app = "use core_lib::*; pub struct Pot { a: u16 } impl From<Pot> for u16 { fn from(_: Pot) -> u16 { todo!() } }";
    assert_eq!(ask(app), lines(&["u16: struct crate::u16"]));

    let app = "use core_lib::of_std::*; pub fn go(_: u16, _: &str) {}";
    let wanted = ["str: StandardLibrary", "u16: StandardLibrary"];
    assert_eq!(ask(app), lines(&wanted));

    // Nothing of this is asked if the name is declared here, or if the import is in another module.
    for app in [
        "use core_lib::*; use std::u16; pub fn go(_: u16) {}",
        "use core_lib::*; mod u16 {} pub fn go(_: u16) {}",
        "use core_lib::*; mod inner { pub fn go(_: u16) {} }",
        "use std::fmt::*; pub fn go(_: u16) {}",
    ] {
        assert_eq!(ask(app), lines(&[]), "{app}");
    }

    // `serde` is not stored. If it had a `u16` too, rustc would refuse the first of these programs, and take that of `serde` in
    // the second. The paths of both are the same.
    let app = "use serde::*; use core_lib::*; pub fn go(_: u16, _: u32, _: u64) {}";
    let wanted = [
        "u16: NotStored serde",
        "u32: NotStored serde",
        "u64: NotStored serde",
    ];
    assert_eq!(ask(app), lines(&wanted));
    let app = "use core_lib::*; const _: () = { use serde::*; pub fn go(_: u16) {} };";
    assert_eq!(ask(app), lines(&["u16: NotStored serde"]));
    write(
        root,
        "middle/src/lib.rs",
        &format!("{MIDDLE}pub use serde::*;"),
    );
    let app = "use renamed::*; pub fn go(_: u64) {}";
    assert_eq!(ask(app), lines(&["u64: MaybeFromGlob serde"]));

    // The other package gets such a type later, and loses it again.
    let app = "use core_lib::*; pub fn go(_: u64) {}";
    write(root, "app/src/lib.rs", app);
    let db = index(root);
    assert_eq!(meanings(&db), lines(&["u64: StandardLibrary"]));
    write(root, "core/src/lib.rs", &format!("{core}pub struct u64;"));
    store(&db, &root.join("core"));
    assert_eq!(meanings(&db), lines(&["u64: struct crate::u64"]));
    assert_like_new(&db, root);
    write(root, "core/src/lib.rs", &core);
    store(&db, &root.join("core"));
    assert_eq!(meanings(&db), lines(&["u64: StandardLibrary"]));
    assert_like_new(&db, root);
}
