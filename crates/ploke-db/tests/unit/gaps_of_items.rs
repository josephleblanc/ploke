//! `gaps_in` starts from the calls that are not expanded and goes up. Here its answers are compared with a walk down from
//! each item.

use std::collections::{BTreeMap, BTreeSet};

use ploke_db::macro_calls::{Gap, Place, gaps, gaps_in};
use ploke_db::{Database, to_uuid};
use uuid::Uuid;

use super::links_between_packages::{index, write};

const HOUSE: &str = r#"
macro_rules! as_is { ($($item:item)*) => { $($item)* }; }
absent! { one }
pub mod room;
#[path = "elsewhere/cellar.rs"]
pub mod cellar;
pub mod hall {
    pub mod niche { absent! { two } #[derive(Nowhere)] pub struct Vase; }
    pub struct Mirror;
    impl Mirror { #[gone::wrap] pub fn shine(&self) {} absent! { three } }
}
pub trait Shine { absent! { four } #[gone::wrap] fn glow(&self); }
as_is! {
    pub mod shed { absent! { five } pub struct Rake; impl Rake { absent! { six } } }
    #[derive(Clone, Nowhere)]
    pub enum Tool { Saw(absent!()) }
}
impl cellar::Barrel { absent! { seven } pub fn roll(&self) -> absent!() {} }
impl Shine for cellar::Barrel { absent! { eight } fn glow(&self) {} }
pub const SIZE: absent!() = 1;
#[gone::wrap] pub fn open() {}
#[gone::wrap] pub mod attic { pub struct Trunk; impl Trunk { pub fn lift(&self) {} } }
#[gone::wrap] extern "C" { fn creak(); }
#[gone::wrap] pub trait Lock { fn turn(&self); }
#[gone::wrap] impl Lock for cellar::Barrel { fn turn(&self) {} }
#[gone::wrap] pub struct Window;
impl Window { pub fn close(&self) {} }
"#;

const ROOM: &str = "pub mod shelf;\nabsent! { nine }\npub fn sit() {}\n";
const SHELF: &str = "pub struct Book { pub pages: absent!() }\nabsent! { ten }\n";
const CELLAR: &str = "#[derive(Debug, Nowhere)]\npub struct Barrel;\npub type Wine = absent!();\nmod deep { absent! { eleven } }\n";

/// The items inside each one, with itself: what a module contains and the file of a `mod` line, the items of an impl or a
/// trait, and the impls of a type. Down from `asked`.
fn inside(db: &Database, asked: Uuid) -> BTreeSet<Uuid> {
    let script = format!(
        r#"
inside[id] := id = to_uuid("{asked}")
inside[id] := *type_user{{ target_id: type, role: 'ImplSelf', owner_id: id, depth @ 'NOW' }}, depth == 0,
    type = to_uuid("{asked}")
inside[id] := inside[outer], *syntax_edge{{ source_id: outer, target_id: id, relation_kind @ 'NOW' }},
    relation_kind in ["Contains", "ResolvesToDefinition", "CustomPath", "ImplAssociatedItem", "TraitAssociatedItem"]
?[id] := inside[id]
"#
    );
    let rows = db.raw_query(&script).expect("the items").rows;
    let ids = rows.iter().map(|row| to_uuid(&row[0]));
    ids.collect::<Result<_, _>>().expect("IDs")
}

/// The items that have this one in them, up to the root of the package.
fn around(db: &Database, asked: Uuid) -> BTreeSet<Uuid> {
    let script = format!(
        r#"
around[id] := *syntax_edge{{ source_id: id, target_id, relation_kind @ 'NOW' }}, target_id = to_uuid("{asked}"),
    relation_kind in $kinds
around[id] := around[inner], *syntax_edge{{ source_id: id, target_id: inner, relation_kind @ 'NOW' }},
    relation_kind in $kinds
?[id] := around[id]
"#
    );
    let kinds = r#"["Contains", "ResolvesToDefinition", "CustomPath", "ImplAssociatedItem", "TraitAssociatedItem"]"#;
    let rows = db.raw_query(&script.replace("$kinds", kinds));
    let rows = rows.expect("the items").rows;
    let ids = rows.iter().map(|row| to_uuid(&row[0]));
    ids.collect::<Result<_, _>>().expect("IDs")
}

/// What `gaps_in` has to answer. `owners`: what each call belongs to. The numbers are those of the derives, of the
/// attributes and of the calls in types inside a module.
fn expected(
    db: &Database,
    all: &[Gap],
    owners: &BTreeMap<Uuid, Uuid>,
    asked: (Uuid, bool),
) -> (BTreeSet<Uuid>, [usize; 3]) {
    let (item, is_module) = asked;
    let inside = inside(db, item);
    let is_listed = |gap: &Gap| gap.hides_items() || (!is_module && gap.place != Place::Derive);
    let found = all.iter().filter(|gap| {
        let is_on_impl =
            gap.place == Place::Attribute && gap.on.is_some_and(|on| inside.contains(&on));
        gap.on == Some(item)
            || ((is_on_impl || inside.contains(&owners[&gap.call])) && is_listed(gap))
    });
    let found = found.map(|gap| gap.call).collect();
    let count = |place: Place| {
        let counted = all.iter().filter(|gap| {
            is_module
                && !gap.hides_items()
                && gap.place == place
                && inside.contains(&owners[&gap.call])
        });
        counted.count()
    };
    (
        found,
        [Place::Derive, Place::Attribute, Place::Type].map(count),
    )
}

/// How many items were compared, how many of them have a gap, and how many have one around them.
fn compare(db: &Database) -> (usize, usize, usize) {
    let all = gaps(db).expect("gaps");
    let ids = |script: &str| {
        let rows = db.raw_query(script).expect(script).rows;
        let ids = rows.into_iter().map(|row| {
            let ids = row.iter().map(|id| to_uuid(id).expect("an ID"));
            ids.collect::<Vec<_>>()
        });
        ids.collect::<Vec<_>>()
    };
    let owners = ids("?[id, owner_id] := *macro_call{ id, owner_id @ 'NOW' }");
    let owners = owners.iter().map(|row| (row[0], row[1])).collect();
    let mut counts = (0, 0, 0);
    for table in [
        "module",
        "struct",
        "enum",
        "union",
        "trait",
        "impl",
        "function",
        "method",
        "const",
        "type_alias",
        "macro",
    ] {
        for row in ids(&format!("?[id] := *{table}{{ id @ 'NOW' }}")) {
            let found = gaps_in(db, row[0]).expect("gaps");
            let calls: BTreeSet<_> = found.gaps.iter().map(|gap| gap.call).collect();
            let wanted = expected(db, &all, &owners, (row[0], table == "module"));
            let counted = found
                .on_items
                .map_or([0; 3], |on| [on.derives, on.attributes, on.types]);
            assert_eq!(
                (&calls, counted),
                (&wanted.0, wanted.1),
                "{table} {}",
                row[0]
            );
            let above = around(db, row[0]);
            let above = all.iter().filter(|gap| {
                gap.place == Place::Attribute && gap.on.is_some_and(|on| above.contains(&on))
            });
            let above: BTreeSet<_> = above.map(|gap| gap.call).collect();
            let around: BTreeSet<_> = found.around.iter().map(|gap| gap.call).collect();
            assert_eq!(around, above, "around {table} {}", row[0]);
            counts.2 += usize::from(!around.is_empty());
            counts.0 += 1;
            counts.1 += usize::from(!calls.is_empty());
        }
    }
    counts
}

#[test]
fn the_gaps_in_an_item_are_those_below_it() {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    for (path, text) in [
        (
            "Cargo.toml",
            "[workspace]\nresolver = \"2\"\nmembers = [\"house\", \"yard\"]\n",
        ),
        (
            "house/Cargo.toml",
            "[package]\nname = \"house\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("house/src/lib.rs", HOUSE),
        ("house/src/room.rs", ROOM),
        ("house/src/room/shelf.rs", SHELF),
        ("house/src/elsewhere/cellar.rs", CELLAR),
        (
            "yard/Cargo.toml",
            "[package]\nname = \"yard\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\nhouse = { path = \"../house\" }\n",
        ),
        (
            "yard/src/lib.rs",
            "pub trait Paint { fn paint(&self); }\nimpl Paint for house::hall::Mirror { absent! { twelve } fn paint(&self) {} }\n",
        ),
    ] {
        write(root, path, text);
    }
    let db = index(root);
    // Eleven calls in `house` and one in `yard`, five in types, three derives, and eight attributes: on a function, on methods
    // of an impl and of a trait, on a module, on an `extern` block, on a trait, an impl and a struct
    assert_eq!(gaps(&db).expect("gaps").len(), 12 + 5 + 3 + 8);
    let (compared, with_gaps, inside_one) = compare(&db);
    assert!(compared > 25 && with_gaps > 15, "{compared} {with_gaps}");
    // `Trunk`, its impl and `lift`, and `turn` in the trait and in the impl. Not `close`: what is on a type changes no impl.
    assert_eq!(inside_one, 5);
}

/// What rustc itself does to an item has no call and so no gap. It is found from the item.
#[test]
fn an_item_knows_the_attributes_that_can_change_it() {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    let manifest = "[package]\nname = \"house\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    write(root, "Cargo.toml", manifest);
    let lib = "#[cfg_accessible(core::mem)] pub mod room;\n\
        #[inline] #[test] fn open() {}\n\
        pub struct Lamp;\npub type Al = Lamp;\n\
        #[cfg_accessible(core::ptr)] impl Al { #[inline] pub fn glow(&self) {} }\n\
        #[derive(gone::Thing)] #[case(1)] #[rustfmt::skip] pub struct Many;\n";
    write(root, "src/lib.rs", lib);
    let room = "pub mod deep { #[bench] pub fn sit() {} }\n#[inline] pub fn stand() {}\n";
    write(root, "src/room.rs", room);
    let db = Database::init_with_schema().expect("database");
    super::links_between_packages::store(&db, root);
    let found = |table: &str, name: &str| {
        let script = format!("?[id] := *{table}{{ id, name @ 'NOW' }}, name == '{name}'");
        let rows = db.raw_query(&script).expect("items").rows;
        let id = to_uuid(&rows[0][0]).expect("an ID");
        let open = gaps_in(&db, id).expect("gaps").attributes.into_iter();
        let open = open.map(|found| (found.name, found.state.as_str(), found.on == id));
        let mut open: Vec<_> = open.collect();
        open.sort_unstable();
        open
    };
    let one = |name: &str, state, is_own| vec![(name.to_string(), state, is_own)];
    let around = one("cfg_accessible", "Unclear", false);
    assert_eq!(found("function", "open"), one("test", "Unclear", true));
    assert_eq!(found("struct", "Lamp"), around);
    assert_eq!(found("method", "glow"), around);
    assert_eq!(found("function", "stand"), around);
    // It can belong to the derive, which nobody could read
    assert_eq!(found("struct", "Many"), one("case", "Unknown", true));
    let sit = [one("bench", "Unclear", true), around].concat();
    assert_eq!(found("function", "sit"), sit);
    assert_eq!(
        found("type_alias", "Al"),
        one("cfg_accessible", "Unclear", false)
    );
}
