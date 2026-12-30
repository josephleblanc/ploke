//! Members of a workspace that use each other's macros, derives, `$crate` paths and names at once, in four editions.
//!
//! Each part has its own tests. Here each edit is seen by the others through several of them: a member makes a struct with
//! a macro of a second, which has a derive and a field whose type is in a third, and a fourth names that struct.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ploke_db::macro_calls::{gaps, users_to_read_again};
use ploke_db::{Database, TypeContextSeed, to_uuid};
use tempfile::TempDir;
use uuid::Uuid;

use super::links_between_packages::{
    assert_like_new, assert_same, index, outcomes_of, store, text, write,
};

const PARTS: &str = r#"
pub struct Bulb;
pub trait Shine { fn shine(&self); }
pub mod deep { pub struct Wire; pub struct Rope; }
"#;

/// Edition 2015: `$crate::parts` leads out through an `extern crate`.
const TOOLS: &str = r#"
pub extern crate parts;
pub struct Switch;
#[macro_export]
macro_rules! lamp {
    ($name:ident) => {
        #[derive(Clone, Debug)]
        pub struct $name { pub bulb: $crate::parts::Bulb, pub switch: $crate::Switch }
        impl $crate::parts::Shine for $name { fn shine(&self) {} }
    };
}
mod offer;
"#;

/// In a file of its own, so that an edit of it leaves the file of `lamp!` as it was.
const OFFER: &str =
    "#[macro_export]\nmacro_rules! offer { () => { pub use $crate::parts::deep::Wire; }; }\n";

const LAMPS: &str = r#"
tools::lamp!(Lamp);
tools::offer!();
pub struct Desk { pub lamp: Lamp, pub wire: Wire }
"#;

const ROOM: &str = r#"
use lamps::{Lamp, Wire};
use tools::parts::Bulb;
#[derive(Clone)]
pub struct Room<T> { pub lamp: Lamp, pub wire: Vec<Wire>, pub bulb: Bulb, pub more: T }
tools::lamp!(Night);
"#;

const MEMBERS: [(&str, &str, &str, &str); 4] = [
    ("lamps", "2021", "tools = { path = \"../tools\" }\n", LAMPS),
    ("parts", "2018", "", PARTS),
    (
        "room",
        "2024",
        "lamps = { path = \"../lamps\" }\ntools = { path = \"../tools\" }\n",
        ROOM,
    ),
    ("tools", "2015", "parts = { path = \"../parts\" }\n", TOOLS),
];

fn workspace() -> TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    let shared =
        "[workspace]\nresolver = \"2\"\nmembers = [\"lamps\", \"parts\", \"room\", \"tools\"]\n";
    write(root, "Cargo.toml", shared);
    for (name, edition, dependencies, source) in MEMBERS {
        let manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n[dependencies]\n{dependencies}"
        );
        write(root, &format!("{name}/Cargo.toml"), &manifest);
        write(root, &format!("{name}/src/lib.rs"), source);
    }
    write(root, "tools/src/offer.rs", OFFER);
    folder
}

type Outcomes = BTreeSet<(String, String, String)>;

fn rows(expected: &[(&str, &str, &str)]) -> Outcomes {
    let expected = expected.iter();
    expected
        .map(|(path, kind, to)| (path.to_string(), kind.to_string(), to.to_string()))
        .collect()
}

const BULB: &str = "struct crate::Bulb";
const WIRE: &str = "struct crate::deep::Wire";

/// Where the names of `lamps` lead.
fn of_lamps() -> Outcomes {
    rows(&[
        ("tools::parts::Bulb", "Ordinary", BULB),
        ("tools::Switch", "Ordinary", "struct crate::Switch"),
        ("tools::parts::Shine", "Trait", "trait crate::Shine"),
        ("tools::parts::deep::Wire", "Import", WIRE),
        ("tools::parts::deep::Wire", "Ordinary", WIRE),
    ])
}

fn of_room() -> Outcomes {
    rows(&[
        ("lamps::Lamp", "Import", "struct crate::Lamp"),
        ("lamps::Lamp", "Ordinary", "struct crate::Lamp"),
        ("lamps::Wire", "Import", WIRE),
        ("lamps::Wire", "Ordinary", WIRE),
        ("tools::parts::Bulb", "Import", BULB),
        ("tools::parts::Bulb", "Ordinary", BULB),
        ("tools::Switch", "Ordinary", "struct crate::Switch"),
        ("tools::parts::Shine", "Trait", "trait crate::Shine"),
    ])
}

/// The trait and the type of each impl, and whether a derive made it.
fn impls(db: &Database, member: &str) -> Vec<String> {
    let script = format!(
        "of_member[id] := *crate_context {{ name, id: crate @ 'NOW' }}, name == '{member}',
            *crate_ids {{ namespace: crate, relation, ids }}, relation == 'impl', id in ids
        path[type, path] := *named_type {{ type_id: type, path @ 'NOW' }}
        path[type, path] := *trait_ref_type {{ type_id: type, path @ 'NOW' }}
        ?[of, for, id] := of_member[id], *impl {{ id, self_type, trait_type @ 'NOW' }},
            path[self_type, for], path[trait_type, of]"
    );
    let found = db.raw_query(&script).expect("impls").rows;
    let found = found.iter();
    let mut found: Vec<_> = found
        .map(|row| format!("{} for {}", text(&row[0]), text(&row[1])))
        .collect();
    found.sort();
    found
}

fn edit(root: &Path, member: &str, old: &str, new: &str) {
    let file = format!("{member}/src/lib.rs");
    let source = std::fs::read_to_string(root.join(&file)).expect("the source");
    assert!(source.contains(old), "{source}");
    write(root, &file, &source.replace(old, new));
}

#[test]
fn names_that_macros_and_derives_make_lead_to_other_members() {
    let folder = workspace();
    let db = index(folder.path());
    assert_same(outcomes_of(&db, "lamps"), of_lamps());
    assert_same(outcomes_of(&db, "room"), of_room());
    let made = [
        "::core::clone::Clone for Lamp",
        "::core::fmt::Debug for Lamp",
        "::tools::parts::Shine for Lamp",
    ];
    assert_eq!(impls(&db, "lamps"), made);
}

/// Turns every link of `from` to `old` into one to `new`.
fn turn(outcomes: &mut Outcomes, from: &str, old: &str, new: &str) {
    let all = std::mem::take(outcomes);
    outcomes.extend(all.into_iter().map(|(path, kind, to)| {
        let is_it = path == from && to == old;
        (path, kind, if is_it { new.to_string() } else { to })
    }));
}

/// Stores `tools`, and then each member that a rescan would read again for it.
fn edited_macro(db: &Database, root: &Path) -> Vec<String> {
    let tools = root.join("tools");
    store(db, &tools);
    let users = users_to_read_again(db, &[tools]).expect("users");
    let users = users.iter().map(|user| {
        store(db, user);
        let name = user.file_name().expect("a folder");
        name.to_string_lossy().into_owned()
    });
    let mut users: Vec<_> = users.collect();
    users.sort();
    users
}

/// One database follows all edits. After each it has the rows of a new one, though only the members that Cargo would build
/// again for their own text or macros are stored again. The links of the others have to follow by themselves.
#[test]
fn edits_in_a_row_leave_the_rows_of_a_new_database() {
    let folder = workspace();
    let root = folder.path();
    let db = index(root);
    let (mut lamps, mut room) = (of_lamps(), of_room());
    #[track_caller]
    fn check(db: &Database, root: &Path, [lamps, room]: [&Outcomes; 2]) {
        assert_same(outcomes_of(db, "lamps"), lamps.clone());
        assert_same(outcomes_of(db, "room"), room.clone());
        assert_like_new(db, root);
    }

    // The struct of a field that a macro writes moves. Nothing else is stored.
    edit(
        root,
        "parts",
        "pub struct Bulb;",
        "pub use glass::Bulb; mod glass { pub struct Bulb; }",
    );
    store(&db, &root.join("parts"));
    let moved = "struct crate::glass::Bulb";
    turn(&mut lamps, "tools::parts::Bulb", BULB, moved);
    turn(&mut room, "tools::parts::Bulb", BULB, moved);
    check(&db, root, [&lamps, &room]);

    // The macro gets a field and another derive. Both members that call it are stored.
    edit(
        root,
        "tools",
        "#[derive(Clone, Debug)]",
        "#[derive(Clone, PartialEq)]",
    );
    edit(
        root,
        "tools",
        "pub switch: $crate::Switch",
        "pub wire: $crate::parts::deep::Wire",
    );
    assert_eq!(edited_macro(&db, root), ["lamps", "room"]);
    let switch = (
        "tools::Switch".into(),
        "Ordinary".into(),
        "struct crate::Switch".into(),
    );
    assert!(lamps.remove(&switch) && room.remove(&switch));
    room.insert((
        "tools::parts::deep::Wire".into(),
        "Ordinary".into(),
        WIRE.into(),
    ));
    check(&db, root, [&lamps, &room]);
    let made = [
        "::core::clone::Clone for Lamp",
        "::core::cmp::PartialEq for Lamp",
        "::tools::parts::Shine for Lamp",
    ];
    assert_eq!(impls(&db, "lamps"), made);

    // The macro passes on another struct by the same name. `room` sees that through `lamps`, and is not stored.
    let offer = OFFER.replace("deep::Wire", "deep::Rope as Wire");
    write(root, "tools/src/offer.rs", &offer);
    assert_eq!(edited_macro(&db, root), ["lamps"]);
    let rope = "struct crate::deep::Rope";
    assert!(lamps.remove(&(
        "tools::parts::deep::Wire".into(),
        "Import".into(),
        WIRE.into()
    )));
    for kind in ["Import", "Ordinary"] {
        lamps.insert(("tools::parts::deep::Rope".into(), kind.into(), rope.into()));
    }
    turn(&mut room, "lamps::Wire", WIRE, rope);
    check(&db, root, [&lamps, &room]);

    // An impl by hand beside the derived one: rustc refuses that (E0119), and an agent has to see both to repair it.
    let by_hand = "\nimpl Clone for Lamp { fn clone(&self) -> Self { loop {} } }\n";
    let source = std::fs::read_to_string(root.join("lamps/src/lib.rs")).expect("the source");
    write(root, "lamps/src/lib.rs", &(source + by_hand));
    store(&db, &root.join("lamps"));
    check(&db, root, [&lamps, &room]);
    let clones = impls(&db, "lamps")
        .into_iter()
        .filter(|text| text.contains("Clone"));
    assert_eq!(
        clones.collect::<Vec<_>>(),
        ["::core::clone::Clone for Lamp", "Clone for Lamp"]
    );

    // The struct has another name in its member, and the old one for others.
    edit(
        root,
        "lamps",
        "tools::lamp!(Lamp);",
        "tools::lamp!(Torch); pub use Torch as Lamp;",
    );
    store(&db, &root.join("lamps"));
    turn(
        &mut room,
        "lamps::Lamp",
        "struct crate::Lamp",
        "struct crate::Torch",
    );
    check(&db, root, [&lamps, &room]);

    // What the name led to goes away.
    edit(root, "parts", "pub struct Rope;", "");
    store(&db, &root.join("parts"));
    // As `tools` names it, where the path ended.
    let gap = "NotExported parts::deep::Rope";
    turn(&mut lamps, "tools::parts::deep::Rope", rope, gap);
    turn(&mut room, "lamps::Wire", rope, gap);
    check(&db, root, [&lamps, &room]);

    // Everything is undone, in the order in which `index` would not do it.
    for (name, _, _, source) in MEMBERS {
        write(root, &format!("{name}/src/lib.rs"), source);
    }
    write(root, "tools/src/offer.rs", OFFER);
    for member in ["room", "lamps", "tools", "parts"] {
        store(&db, &root.join(member));
    }
    check(&db, root, [&of_lamps(), &of_room()]);
}

/// `[lib] name` gives a library another name than its package has. Its macros are found by that name, and so are its items.
#[test]
fn a_library_with_a_name_of_its_own_is_linked() {
    let folder = workspace();
    let root = folder.path();
    let file = "tools/Cargo.toml";
    let manifest = std::fs::read_to_string(root.join(file)).expect("the manifest");
    write(root, file, &(manifest + "[lib]\nname = \"kit\"\n"));
    write(
        root,
        "lamps/src/lib.rs",
        "use kit::Switch;\nkit::lamp!(Lamp);\npub struct Desk { pub switch: Switch }\n",
    );
    write(root, "room/src/lib.rs", "");
    let switch = "struct crate::Switch";
    let expected = rows(&[
        ("kit::Switch", "Import", switch),
        ("kit::Switch", "Ordinary", switch),
        ("kit::parts::Bulb", "Ordinary", BULB),
        ("kit::parts::Shine", "Trait", "trait crate::Shine"),
    ]);
    assert_same(outcomes_of(&index(root), "lamps"), expected);
}

/// `room` calls `lamp!`, which stays as it was in a file that changes. Its items are right, so nothing reads it again.
#[test]
fn an_edit_beside_a_macro_leaves_the_rows_of_a_new_database() {
    let folder = workspace();
    let root = folder.path();
    let db = index(root);
    edit(
        root,
        "tools",
        "pub struct Switch;",
        "pub struct Switch; pub struct Plug;",
    );
    store(&db, &root.join("tools"));
    let users = users_to_read_again(&db, &[root.join("tools")]).expect("users");
    assert_eq!(users, [] as [std::path::PathBuf; 0]);
    assert_like_new(&db, root);
}

/// A package with an error of syntax has no macros, so what calls them is read again when it is repaired. Other gaps of
/// the same members do not count.
#[test]
fn a_repaired_package_is_looked_at_by_those_that_missed_its_macros() {
    let folder = workspace();
    let root = folder.path();
    edit(root, "room", "tools::lamp!(Night);", "absent!(Night);");
    write(root, "tools/src/lib.rs", "pub struct {");
    let db = Database::init_with_schema().expect("a database");
    for member in ["parts", "lamps", "room"] {
        store(&db, &root.join(member));
    }
    let gaps = gaps(&db).expect("gaps");
    let causes = gaps
        .iter()
        .map(|gap| (gap.path.as_str(), gap.cause.kind_str()));
    let causes: BTreeSet<_> = causes.collect();
    let expected = [
        ("absent", "NotFound"),
        ("tools::lamp", "Unreadable"),
        ("tools::offer", "Unreadable"),
    ];
    assert_eq!(causes, BTreeSet::from(expected));
    write(root, "tools/src/lib.rs", TOOLS);
    store(&db, &root.join("tools"));
    let users = users_to_read_again(&db, &[root.join("tools")]).expect("users");
    assert_eq!(users, [root.join("lamps")]);
    let users = users_to_read_again(&db, &[root.join("parts")]).expect("users");
    assert_eq!(users, [] as [std::path::PathBuf; 0]);
}

/// As in `serde`: one name is a trait, and a derive that comes from another member under the name of its attribute.
#[test]
fn a_trait_and_the_derive_of_its_name_are_both_linked() {
    let folder = workspace();
    let root = folder.path();
    let manifest = |name: &str, rest: &str| {
        let text = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{rest}"
        );
        write(root, &format!("{name}/Cargo.toml"), &text);
    };
    manifest("make", "[lib]\nproc-macro = true\n");
    let make = "#[proc_macro_derive(Shiny, attributes(shiny))]\n\
        pub fn derive_shiny(_: proc_macro::TokenStream) -> proc_macro::TokenStream { loop {} }\n";
    write(root, "make/src/lib.rs", make);
    manifest("shop", "[dependencies]\nmake = { path = \"../make\" }\n");
    write(
        root,
        "shop/src/lib.rs",
        "pub use make::Shiny;\npub trait Shiny {}\n",
    );
    manifest("lamps", "[dependencies]\nshop = { path = \"../shop\" }\n");
    let lamps = "use shop::Shiny;\n#[derive(Shiny, Clone)]\npub struct Lamp<T: Shiny>(T);\n";
    write(root, "lamps/src/lib.rs", lamps);
    write(root, "room/src/lib.rs", "");

    let db = index(root);
    let expected = rows(&[
        ("shop::Shiny", "Import", "trait crate::Shiny"),
        ("shop::Shiny", "Import", "macro derive_shiny"),
        ("shop::Shiny", "Trait", "trait crate::Shiny"),
    ]);
    assert_same(outcomes_of(&db, "lamps"), expected);
    // Only the other derive makes an impl.
    assert_eq!(impls(&db, "lamps"), ["::core::clone::Clone for Lamp"]);
    let gaps = db.raw_query(
        "?[cause, package, name] := *macro_gap { cause, package, detail: name @ 'NOW' }",
    );
    let gaps = gaps.expect("gaps").rows;
    let gaps: Vec<_> = gaps
        .iter()
        .map(|row| row.iter().map(text).collect::<Vec<_>>())
        .collect();
    assert_eq!(gaps, [["Procedural", "make 0.1.0", "Shiny"]]);
}

fn item(db: &Database, table: &str, name: &str) -> Uuid {
    let script = format!("?[id] := *{table} {{ id, name @ 'NOW' }}, name == '{name}'");
    let rows = db.raw_query(&script).expect("items").rows;
    assert_eq!(rows.len(), 1, "{script}");
    to_uuid(&rows[0][0]).expect("an ID")
}

/// The items whose types lead to `target`, as search shows them: `Lamp.bulb`, or `impl` and the type it is for.
fn users(db: &Database, target: &str) -> BTreeSet<String> {
    let table = if target == "Shine" { "trait" } else { "struct" };
    let target = item(db, table, target);
    let named = "?[id, of, name] := *field { id, owner_id, name @ 'NOW' }, *struct { id: owner_id, name: of @ 'NOW' }
        ?[id, of, name] := *impl { id, self_type @ 'NOW' }, *named_type { type_id: self_type, path @ 'NOW' },
            of = 'impl', name = last(path)
        ?[id, of, name] := *method { id, name @ 'NOW' }, of = 'fn'";
    let named = db.raw_query(named).expect("names").rows;
    let named = named.iter().map(|row| {
        let name = format!("{}.{}", text(&row[1]), text(&row[2]));
        (to_uuid(&row[0]).expect("an ID"), name)
    });
    let named: BTreeMap<_, _> = named.collect();

    let paths = db.type_owners_for_target(target).expect("users");
    let users: BTreeSet<_> = paths.iter().map(|path| path.owner_id).collect();
    for user in &users {
        let targets = db
            .type_targets_reachable_from_owner(*user)
            .expect("targets");
        assert!(
            targets.iter().any(|path| path.target_id == target),
            "both directions"
        );
    }
    let seed = TypeContextSeed::Target(target);
    let related = db
        .expand_type_context(seed, Default::default())
        .expect("related");
    let related: BTreeSet<_> = related.iter().map(|found| found.node_id).collect();
    assert!(users.is_subset(&related), "search shows every user");
    users.iter().map(|user| named[user].clone()).collect()
}

/// A search from an item finds those of other members that use it, also if a macro wrote the use.
#[test]
fn items_are_related_across_members() {
    let folder = workspace();
    let root = folder.path();
    let db = index(root);
    let names = |all: &[&str]| {
        all.iter()
            .map(|name| name.to_string())
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(
        users(&db, "Bulb"),
        names(&["Lamp.bulb", "Night.bulb", "Room.bulb"])
    );
    assert_eq!(users(&db, "Shine"), names(&["impl.Lamp", "impl.Night"]));
    assert_eq!(users(&db, "Wire"), names(&["Desk.wire", "Room.wire"]));
    // `self` of the methods, and `Self` that `clone` gives.
    let derived = [
        "Desk.lamp",
        "Room.lamp",
        "fn.clone",
        "fn.fmt",
        "fn.shine",
        "impl.Lamp",
    ];
    assert_eq!(users(&db, "Lamp"), names(&derived));

    // A search in one member keeps what is in it.
    let crates = db.list_crate_context_rows().expect("crates");
    let room = crates.iter().find(|found| found.name == "room");
    let room = room.expect("the member").namespace;
    let paths = db.type_owners_for_target(item(&db, "struct", "Bulb"));
    let of_bulb = paths
        .expect("users")
        .iter()
        .map(|path| path.owner_id)
        .collect();
    let in_room = db.ids_in_crate(&of_bulb, room).expect("some of them");
    assert_eq!((of_bulb.len(), in_room.len()), (3, 2));

    // A member moves an item, and another one no longer uses it.
    edit(
        root,
        "parts",
        "pub struct Bulb;",
        "pub use glass::Bulb; mod glass { pub struct Bulb; }",
    );
    store(&db, &root.join("parts"));
    edit(root, "room", "pub bulb: Bulb, ", "");
    store(&db, &root.join("room"));
    assert_eq!(users(&db, "Bulb"), names(&["Lamp.bulb", "Night.bulb"]));
    assert_like_new(&db, root);
}

/// The type of `Cable::wire` is what a macro of `tools` makes, and that names a struct of `parts`.
#[test]
fn a_type_that_a_macro_of_another_member_makes_is_linked() {
    let folder = workspace();
    let root = folder.path();
    let wire = "#[macro_export]\nmacro_rules! wire { () => { $crate::parts::deep::Wire }; }\n";
    write(root, "tools/src/offer.rs", &format!("{OFFER}{wire}"));
    let user = "pub struct Cable { pub wire: tools::wire!(), pub more: Vec<tools::wire![]> }\n\
        impl From<tools::wire!()> for Cable { fn from(_: tools::wire!()) -> Self { loop {} } }\n";
    write(root, "room/src/lib.rs", user);
    let db = index(root);
    let made = |to: &str| rows(&[("tools::parts::deep::Wire", "Ordinary", to)]);
    assert_same(outcomes_of(&db, "room"), made(WIRE));

    // Its text stays, and what it names moves.
    let old = "pub mod deep { pub struct Wire; pub struct Rope; }";
    let new = "pub mod deep { pub use super::Wire; pub struct Rope; }\npub struct Wire;";
    edit(root, "parts", old, new);
    store(&db, &root.join("parts"));
    assert_same(outcomes_of(&db, "room"), made("struct crate::Wire"));
    assert_like_new(&db, root);

    // The macro names another one.
    let changed = wire.replace("deep::Wire", "deep::Rope");
    write(root, "tools/src/offer.rs", &format!("{OFFER}{changed}"));
    assert_eq!(edited_macro(&db, root), ["room"]);
    let rope = "struct crate::deep::Rope";
    let made = rows(&[("tools::parts::deep::Rope", "Ordinary", rope)]);
    assert_same(outcomes_of(&db, "room"), made);
    assert_like_new(&db, root);
}
