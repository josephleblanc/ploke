//! The impls of a type: also those that are written for an alias of it, as rustc has it. `users_of` also knows those in other packages.

use std::collections::BTreeSet;

use ploke_db::macro_calls::gaps_in;
use ploke_db::neighbors::{ItemAddress, neighbors};
use ploke_db::package_links::{UseKind, uses_of};
use ploke_db::{Database, to_uuid};
use tempfile::TempDir;
use uuid::Uuid;

use super::links_between_packages::{index, write};

const BASE: &str = r#"
pub struct Target;
pub type Al = Target;
pub type Twice = Al;
pub type Far = &'static Target;
pub type Whole<T> = T;
pub trait Shine { fn shine(&self); }
pub trait Glow { fn glow(&self); }
impl Target { pub fn plain(&self) {} }
impl Al { pub fn by_alias(&self, _: Target) {} absent!(); }
pub mod deep { impl super::Twice { pub fn by_twice(&self) {} } }
impl Shine for Al { fn shine(&self) {} }
impl Shine for Far { fn shine(&self) {} }
pub struct Gen<T>(T);
pub type Bytes = Gen<u8>;
impl Bytes { pub fn by_bytes(&self) {} }
"#;

const APP: &str = r#"
pub type Mine = base::Al;
pub struct Local;
pub type Near = Local;
impl base::Shine for Near { fn shine(&self) {} }
impl base::Shine for base::Twice { fn shine(&self) {} }
impl base::Glow for Mine { fn glow(&self) {} }
"#;

fn workspace() -> TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    let members = "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"base\"]\n";
    write(root, "Cargo.toml", members);
    let uses = "[dependencies]\nbase = { path = \"../base\" }\n";
    for (name, more, text) in [("app", uses, APP), ("base", "", BASE)] {
        let manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{more}"
        );
        write(root, &format!("{name}/Cargo.toml"), &manifest);
        write(root, &format!("{name}/src/lib.rs"), text);
    }
    folder
}

fn id_of(db: &Database, table: &str, name: &str) -> Uuid {
    let script = format!("?[id] := *{table}{{ id, name @ 'NOW' }}, name == '{name}'");
    let rows = db.raw_query(&script).expect("items").rows;
    assert_eq!(rows.len(), 1, "{table} {name}");
    to_uuid(&rows[0][0]).expect("an ID")
}

fn methods(items: &[ItemAddress]) -> Vec<&str> {
    let mut names: Vec<_> = items.iter().map(|item| item.name.as_str()).collect();
    names.sort_unstable();
    names
}

#[test]
fn an_impl_for_an_alias_is_one_of_the_type() {
    let folder = workspace();
    let db = index(folder.path());
    let target = id_of(&db, "struct", "Target");

    let around = |id| neighbors(&db, id).expect("neighbors");
    let all = ["by_alias", "by_twice", "plain", "shine"];
    assert_eq!(methods(&around(target).children), all);
    let gen_type = id_of(&db, "struct", "Gen");
    assert_eq!(methods(&around(gen_type).children), ["by_bytes"]);
    // The alias still has what is written for it
    let alias = id_of(&db, "type_alias", "Bytes");
    assert_eq!(methods(&around(alias).children), ["by_bytes"]);

    for name in ["by_alias", "by_twice", "plain"] {
        let found = around(id_of(&db, "method", name));
        assert_eq!(methods(&found.parents), ["Target"], "{name}");
        let others: Vec<_> = all.into_iter().filter(|other| *other != name).collect();
        assert_eq!(methods(&found.siblings), others, "{name}");
    }

    assert_eq!(gaps_in(&db, target).expect("gaps").gaps.len(), 1);
    // What the header of an impl names is a use by the type
    let local = id_of(&db, "struct", "Local");
    let used = uses_of(&db, local).expect("uses");
    let used: Vec<_> = used
        .items
        .values()
        .flatten()
        .map(|item| &*item.name)
        .collect();
    assert_eq!(used, ["Shine"]);

    // Its own methods are not users of a type, wherever they are
    let users = super::links_between_packages::found_users(&db, target);
    let users = users.into_values().flat_map(|users| users.items);
    let (mut impls, mut others) = (0, BTreeSet::new());
    for (id, kinds) in users {
        match kinds == BTreeSet::from([UseKind::Impl]) {
            true => impls += 1,
            false => _ = others.insert(id),
        }
    }
    let aliases = [("type_alias", "Al"), ("type_alias", "Far")];
    let aliases = aliases.map(|(table, name)| id_of(&db, table, name));
    assert_eq!((impls, others), (6, aliases.into()));
}
