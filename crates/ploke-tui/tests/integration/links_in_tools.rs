//! What an agent is told of links between packages: what an item uses of others, who uses it, and what a package
//! depends on. Asked through `code_item_edges`, also after a member was scanned again.

use std::collections::BTreeMap;
use std::sync::Arc;

use ploke_core::rag_types::TypeContextKind;
use ploke_core::{ArcStr, CrateId, RetrievalScope};
use ploke_rag::{RetrievalStrategy, TokenBudget};
use ploke_tui::app_state::scan_for_change_for_test;
use ploke_tui::tools::get_code_edges::{CodeItemEdges, NeighborGroup, NodeEdgeInfo};
use ploke_tui::tools::link_info::{LinkInfo, UsersInPackage};
use ploke_tui::tools::{Ctx, Tool};
use uuid::Uuid;

use super::search_after_indexing::Indexed;

const LAMPS: &str = "
pub mod light {
    pub struct Lamp { pub watts: u32 }
    pub trait Shine { fn shine(&self); }
    pub fn glow() {}
    pub struct Unused;
    #[cfg(feature = \"never\")]
    pub struct Neon;
}
pub use light::Lamp;
impl light::Shine for Lamp { fn shine(&self) {} }
";

const HOUSE: &str = "
use lamps_pkg::light::{glow, Shine};
use serde::Serialize;
pub struct Room { pub lamp: lamps_pkg::Lamp, pub all: Vec<lamps_pkg::Lamp>, pub neon: lamps_pkg::light::Neon }
impl Shine for Room { fn shine(&self) { glow() } }
pub fn buy(lamp: &lamps_pkg::Lamp) -> serde::Value { loop {} }
";

const STREET: &str = "
use old_house::Room;
pub mod night { pub use lamps_pkg::light::*; }
pub fn walk(rooms: &[Room]) {}
";

/// A member that depends on a package that is not on this machine. That one could ask for any feature, so which are on is
/// not known.
const ASIDE: (&str, &str, &str) = (
    "aside",
    "[dependencies]\nploke-is-not-on-disk = \"1\"\n",
    "",
);
const LOCK: (&str, &str) = ("Cargo.lock", "version = 4\n");

async fn street() -> Indexed {
    let house = "[dependencies]\nserde = \"1\"\nlamps_pkg = { path = \"../lamps_pkg\" }\n";
    let street = "[dependencies]\nold_house = { package = \"house\", path = \"../house\" }\n\
                  [dev-dependencies]\nlamps_pkg = { path = \"../lamps_pkg\" }\n";
    let members = [
        ("lamps_pkg", "[features]\nnever = []\n", LAMPS),
        ("house", house, HOUSE),
        ("street", street, STREET),
        ASIDE,
    ];
    Indexed::members_with(&members, &[LOCK]).await
}

async fn links(indexed: &Indexed, kind: &str, file: &str, module: &str, name: &str) -> LinkInfo {
    let arguments = serde_json::json!({
        "item_name": name, "file_path": file, "node_kind": kind, "module_path": module,
    })
    .to_string();
    let params = CodeItemEdges::deserialize_params(&arguments).expect("valid arguments");
    let ctx = Ctx {
        state: Arc::clone(&indexed.state),
        event_bus: Arc::clone(&indexed.event_bus),
        request_id: Uuid::new_v4(),
        parent_id: Uuid::new_v4(),
        call_id: ArcStr::from("links"),
    };
    let result = CodeItemEdges::execute(params, ctx).await;
    let content = result
        .unwrap_or_else(|e| panic!("{arguments}: {e}"))
        .content;
    let found: NodeEdgeInfo = serde_json::from_str(&content).expect("a result");
    let text = serde_json::to_string(&found.links).expect("text");
    println!("{kind} {module}::{name}: {} characters\n{text}", text.len());
    found.links
}

fn names(groups: &[NeighborGroup]) -> Vec<String> {
    let names = groups.iter().flat_map(|group| {
        let names = group.item_names.iter();
        names.map(|name| {
            format!(
                "{} {} {}::{name}",
                group.file_path, group.node_kind, group.module_path
            )
        })
    });
    names.collect()
}

fn users_in<'a>(links: &'a LinkInfo, package: &str) -> &'a UsersInPackage {
    let users = links.used_by.as_ref().expect("users");
    let mut packages = users.packages.iter();
    let found = packages.find(|found| found.package == package);
    found.unwrap_or_else(|| panic!("no {package} in {users:?}"))
}

#[tokio::test]
async fn an_item_leads_to_what_it_uses_of_other_packages() {
    let indexed = street().await;
    let found = links(&indexed, "struct", "house/src/lib.rs", "crate", "Room").await;
    let [lamps] = &found.uses[..] else {
        panic!("{:?}", found.uses)
    };
    assert_eq!(lamps.package, "lamps_pkg 0.1.0");
    let expected = [
        "lamps_pkg/src/lib.rs struct crate::light::Lamp",
        "lamps_pkg/src/lib.rs trait crate::light::Shine",
    ];
    assert_eq!(names(&lamps.items), expected);
    let [neon] = &found.without_link[..] else {
        panic!("{:?}", found.without_link)
    };
    assert_eq!(neon.paths, ["lamps_pkg::light::Neon"]);
    assert_eq!(
        neon.cause,
        "not found; a feature of the package that is off may bring it"
    );

    let found = links(&indexed, "function", "house/src/lib.rs", "crate", "buy").await;
    assert_eq!(names(&found.uses[0].items), expected[..1]);
    assert_eq!(
        found.without_link[0].cause,
        "the package serde is not loaded"
    );

    let found = links(
        &indexed,
        "module",
        "street/src/lib.rs",
        "crate::night",
        "night",
    )
    .await;
    assert_eq!(
        names(&found.uses[0].items),
        ["lamps_pkg/src/lib.rs module crate::light::light"]
    );
}

#[tokio::test]
async fn an_item_says_who_uses_it_in_all_packages() {
    let indexed = street().await;
    let file = "lamps_pkg/src/lib.rs";
    let lamp = links(&indexed, "struct", file, "crate::light", "Lamp").await;
    let users = lamp.used_by.as_ref().expect("users");
    assert_eq!((users.users, users.imports), (3, 1));
    assert!(users.note.starts_with("At least these: "), "{}", users.note);
    assert_eq!(users.possible, []);
    let house = users_in(&lamp, "house 0.1.0");
    assert_eq!((house.impls, house.fields, house.signatures), (0, 1, 1));
    let expected = [
        "house/src/lib.rs function crate::buy",
        "house/src/lib.rs struct crate::Room",
    ];
    assert_eq!(names(&house.first), expected);
    let own = users_in(&lamp, "lamps_pkg 0.1.0");
    assert_eq!(
        (own.impls, &own.imported_in[..]),
        (1, &["lamps_pkg/src/lib.rs crate".to_string()][..])
    );
    assert_eq!(users_in(&lamp, "street 0.1.0").glob_imports, 1);

    let shine = links(&indexed, "trait", file, "crate::light", "Shine").await;
    let house = users_in(&shine, "house 0.1.0");
    assert_eq!(
        names(&house.first),
        ["house/src/lib.rs impl crate::Shine for Room"]
    );
    assert_eq!(house.imported_in, ["house/src/lib.rs crate"]);

    // The call in `Room::shine`
    let glow = links(&indexed, "function", file, "crate::light", "glow").await;
    let users = glow.used_by.expect("users");
    assert_eq!((users.users, users.imports), (1, 1));
    assert_eq!(users.packages[0].code, 1);
    assert_eq!(
        names(&users.packages[0].first),
        ["house/src/lib.rs method crate::Room::shine"]
    );

    let nobody = links(&indexed, "struct", "house/src/lib.rs", "crate", "Room").await;
    let room = users_in(&nobody, "street 0.1.0");
    assert_eq!((room.signatures, room.imported_in.len()), (1, 1));
}

/// `lamps_pkg::Bulb` is behind a feature that may be off, so nobody knows that it is this one.
#[tokio::test]
async fn an_item_says_who_may_use_it() {
    let lamps =
        "pub mod light { pub struct Bulb; }\n#[cfg(feature = \"never\")]\npub use light::Bulb;\n";
    let house = "use lamps_pkg::Bulb;\npub struct Room { pub lamp: Bulb }\npub fn buy(_: &lamps_pkg::Bulb) {}\n";
    let needs = "[dependencies]\nlamps_pkg = { path = \"../lamps_pkg\" }\n";
    let members = [
        ("lamps_pkg", "[features]\nnever = []\n", lamps),
        ("house", needs, house),
        ASIDE,
    ];
    let indexed = Indexed::members_with(&members, &[LOCK]).await;
    let file = "lamps_pkg/src/lib.rs";
    let bulb = links(&indexed, "struct", file, "crate::light", "Bulb").await;
    let users = bulb.used_by.expect("users");
    assert_eq!((users.users, users.imports), (0, 0));
    let [possible] = &users.possible[..] else {
        panic!("{:?}", users.possible)
    };
    assert_eq!(
        possible.cause,
        "not found; a feature of the package that is off may bring it"
    );
    let expected = [
        "house/src/lib.rs function crate::buy",
        "house/src/lib.rs struct crate::Room",
    ];
    assert_eq!(names(&possible.first), expected);
    assert_eq!((possible.users, possible.imports), (2, 1));
    assert_eq!(possible.imported_in, ["house/src/lib.rs crate"]);

    // Without `aside` it is known that nobody turns the feature on
    let indexed = Indexed::members(&members[..2]).await;
    let bulb = links(&indexed, "struct", file, "crate::light", "Bulb").await;
    let users = bulb.used_by.expect("users");
    assert_eq!((users.users, users.imports), (0, 0));
    assert_eq!(users.possible, []);
    let room = links(&indexed, "struct", "house/src/lib.rs", "crate", "Room").await;
    let [gone] = &room.without_link[..] else {
        panic!("{:?}", room.without_link)
    };
    assert_eq!(
        (&gone.paths[..], &*gone.cause),
        (
            &["lamps_pkg::Bulb".to_string()][..],
            "the package has no public item at this path"
        )
    );
}

#[tokio::test]
async fn a_scan_of_one_member_changes_the_answers_for_the_others() {
    let indexed = street().await;
    let folder = indexed
        .source_file
        .ancestors()
        .nth(3)
        .expect("root")
        .to_path_buf();
    let scan = async |file: &str, text: String| {
        std::fs::write(folder.join(file), text).expect("write");
        let (tx, rx) = tokio::sync::oneshot::channel();
        scan_for_change_for_test(&indexed.state, &indexed.event_bus, tx)
            .await
            .expect("scan");
        assert_eq!(rx.await.expect("paths"), Some(vec![folder.join(file)]));
    };
    let file = "lamps_pkg/src/lib.rs";
    let unused = async || {
        let found = links(&indexed, "struct", file, "crate::light", "Unused").await;
        let users = found.used_by.expect("users");
        (users.users, users.imports)
    };
    assert_eq!(unused().await, (0, 0));
    // The user changes
    let house = format!("{HOUSE}pub type Dark = lamps_pkg::light::Unused;\n");
    scan("house/src/lib.rs", house).await;
    assert_eq!(unused().await, (1, 0));
    // The item goes, and comes back. `house` is not read again.
    scan(file, LAMPS.replace("pub struct Unused;", "")).await;
    let dark = links(&indexed, "type_alias", "house/src/lib.rs", "crate", "Dark").await;
    assert_eq!((dark.uses.len(), dark.without_link.len()), (0, 1));
    scan(file, LAMPS.to_string()).await;
    let dark = links(&indexed, "type_alias", "house/src/lib.rs", "crate", "Dark").await;
    assert_eq!(
        names(&dark.uses[0].items),
        ["lamps_pkg/src/lib.rs struct crate::light::Unused"]
    );
    assert_eq!(unused().await, (1, 0));
}

/// All counts are there, and only the first names.
#[tokio::test]
async fn an_item_with_many_users_has_a_short_answer() {
    let users: String = (0..200)
        .map(|index| format!("pub fn f{index}(_: lamps_pkg::Lamp) {{}}\n"))
        .collect();
    let needs = "[dependencies]\nlamps_pkg = { path = \"../lamps_pkg\" }\n";
    let indexed = Indexed::members(&[("lamps_pkg", "", LAMPS), ("house", needs, &users)]).await;
    let lamp = links(
        &indexed,
        "struct",
        "lamps_pkg/src/lib.rs",
        "crate::light",
        "Lamp",
    )
    .await;
    assert_eq!(lamp.used_by.as_ref().expect("users").users, 201);
    let house = users_in(&lamp, "house 0.1.0");
    assert_eq!(
        (house.signatures, names(&house.first).len(), house.not_shown),
        (200, 5, 195)
    );
}

#[tokio::test]
async fn a_root_module_says_what_its_package_depends_on() {
    let indexed = street().await;
    let package = async |file: &str| {
        let found = links(&indexed, "module", file, "crate", "crate").await;
        found.package.expect("the package")
    };
    let house = package("house/src/lib.rs").await;
    assert_eq!(house.package, "house 0.1.0");
    assert_eq!(house.depends_on, ["lamps_pkg 0.1.0"]);
    assert_eq!(house.not_loaded, ["serde 1"]);
    assert_eq!(house.used_by, ["street 0.1.0"]);
    let lamps = package("lamps_pkg/src/lib.rs").await;
    assert_eq!(lamps.used_by, ["house 0.1.0", "street 0.1.0 (tests only)"]);
    let street = package("street/src/lib.rs").await;
    assert_eq!(
        street.depends_on,
        ["house 0.1.0 as old_house", "lamps_pkg 0.1.0 (tests only)"]
    );
    // Other modules do not have it
    let night = links(
        &indexed,
        "module",
        "street/src/lib.rs",
        "crate::night",
        "night",
    )
    .await;
    assert_eq!(night.package, None);
}

/// A search that finds `buy` also shows the type of another package that it takes, but not who else uses that type. One that
/// finds the type shows all who use it.
#[tokio::test]
async fn a_search_shows_the_types_of_other_packages_that_a_hit_names() {
    let indexed = street().await;
    let rag = indexed.state.rag.as_ref().expect("search");
    let found = async |word, scope| {
        let strategy = RetrievalStrategy::Sparse { strict: Some(true) };
        let context = rag
            .get_context(word, 1, &TokenBudget::default(), &strategy, scope)
            .await;
        let parts = context.expect("a context").parts;
        let shown = parts.iter().map(|part| {
            let relation = part.type_context.as_ref().map(|how| how.relation);
            (part.canon_path.as_ref().to_string(), relation)
        });
        shown.collect::<BTreeMap<_, _>>()
    };
    let hit = ("crate::buy".to_string(), None);
    let lamp = "crate::light::Lamp".to_string();
    let lamp = (lamp, Some(TypeContextKind::UsesTypeNested));
    assert_eq!(
        found("buy", RetrievalScope::LoadedWorkspace).await,
        BTreeMap::from([hit.clone(), lamp])
    );
    let crates = indexed.state.db.list_crate_context_rows().expect("crates");
    let only = |name: &str| {
        let found = crates.iter().find(|found| found.name == name);
        RetrievalScope::SpecificCrate(CrateId::new(found.expect("a member").namespace))
    };
    assert_eq!(found("buy", only("house")).await, BTreeMap::from([hit]));

    let use_it = Some(TypeContextKind::TypeDefinitionImpact);
    let mut expected = BTreeMap::from([
        ("crate::light::Lamp".to_string(), None),
        ("crate::Lamp::shine".to_string(), use_it),
    ]);
    assert_eq!(found("watts", only("lamps_pkg")).await, expected);
    expected.extend(["crate::Room", "crate::buy"].map(|user| (user.to_string(), use_it)));
    let everywhere = found("watts", RetrievalScope::LoadedWorkspace).await;
    assert_eq!(everywhere, expected);
}
