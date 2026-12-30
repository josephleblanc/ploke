//! Members of a workspace that use each other's macros, derives, `$crate` paths and names at once, in four editions.
//!
//! Each part has its own tests. Here each edit is seen by the others through several of them: a member makes a struct with
//! a macro of a second, which has a derive and a field whose type is in a third, and a fourth names that struct.

use std::collections::BTreeSet;
use std::path::Path;

use ploke_db::Database;
use tempfile::TempDir;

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
#[macro_export]
macro_rules! offer { () => { pub use $crate::parts::deep::Wire; }; }
"#;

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
    for member in ["tools", "lamps", "room"] {
        store(&db, &root.join(member));
    }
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
    edit(
        root,
        "tools",
        "pub use $crate::parts::deep::Wire;",
        "pub use $crate::parts::deep::Rope as Wire;",
    );
    for member in ["tools", "lamps"] {
        store(&db, &root.join(member));
    }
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
    for member in ["room", "lamps", "tools", "parts"] {
        store(&db, &root.join(member));
    }
    check(&db, root, [&of_lamps(), &of_room()]);
}
