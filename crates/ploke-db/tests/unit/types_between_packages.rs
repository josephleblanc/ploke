//! The type of a value can come from another member of the workspace, and what the code does with it then too. If that member
//! changes, nothing that came from its types is taken for known.

use std::path::Path;

use itertools::Itertools;
use ploke_core::Answer;
use ploke_db::code_uses::{Cause, CodeGap, CodeUse, Target, UserGap, uses_of};
use ploke_db::package_links::{self, UserGap as AnyGap};
use ploke_db::{Database, to_uuid};
use ploke_transform::transform::remove_crate;
use syn_parser::parser::bodies::UseKind;
use tempfile::TempDir;
use uuid::Uuid;

use super::links_between_packages::{index, store, store_beside, write};

const CORE: &str = "\
pub struct Lamp { pub cord: Cord }
impl Lamp { pub fn glow(&self) {} }
pub struct Cord;
impl Cord { pub fn pull(&self) {} pub fn glow(&self) {} }
pub fn make() -> Lamp { build() }
fn build() -> Lamp { Lamp { cord: Cord } }
pub struct Wrap<T>(pub T);
impl<T> Wrap<T> { pub fn get(self) -> T { self.0 } }
pub trait Shine { fn shine(&self) {} }
impl Shine for Cord {}
pub enum Mode { Off, With(Lamp) }
pub mod end { pub fn exit() {} }
";

const APP: &str = "\
use core_lib::{make, Lamp, Mode, Shine, Wrap};
pub struct Desk;
impl Desk { pub fn tidy(&self) {} }
pub fn by_result() { make().glow(); }
pub fn by_field(lamp: &Lamp) { lamp.cord.pull(); }
pub fn by_trait() { make().cord.shine(); }
pub fn by_pattern(mode: Mode) { if let Mode::With(lamp) = mode { lamp.glow() } }
pub fn by_param(wrap: Wrap<Desk>) { wrap.get().tidy(); }
pub fn by_std(wrap: Wrap<String>) { wrap.get().len(); }
pub fn in_app(text: String) { text.len(); }
pub fn by_name() { core_lib::end::exit(); inside(); }
fn inside() {}
";

fn workspace() -> TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    let shared = "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"core\"]\n";
    write(root, "Cargo.toml", shared);
    // Without a known release, no answer is whole.
    write(root, "rust-toolchain", "1.101.0\n");
    let app = "core-lib = { path = \"../core\" }\n";
    for (folder, name, dependencies, text) in
        [("core", "core-lib", "", CORE), ("app", "app", app, APP)]
    {
        let manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\n{dependencies}"
        );
        write(root, &format!("{folder}/Cargo.toml"), &manifest);
        write(root, &format!("{folder}/src/lib.rs"), text);
    }
    folder
}

fn change_core(root: &Path, from: &str, to: &str) {
    assert!(CORE.contains(from), "`{from}` is not in the text");
    write(root, "core/src/lib.rs", &CORE.replace(from, to));
}

fn rows(db: &Database, script: &str) -> Vec<Vec<cozo::DataValue>> {
    db.raw_query(script).expect("rows").rows
}

fn function(db: &Database, name: &str) -> Uuid {
    let found = rows(
        db,
        &format!("?[id] := *function{{ id, name: '{name}' @ 'NOW' }}"),
    );
    let [row] = &found[..] else {
        panic!("{} functions `{name}`", found.len())
    };
    to_uuid(&row[0]).expect("an ID")
}

/// The method `name` in an impl for the type `of`, or in the trait `of`.
fn method(db: &Database, of: &str, name: &str) -> Uuid {
    let script = format!(
        "owner[id] := *trait{{ id, name: '{of}' @ 'NOW' }}
         owner[id] := *type_use{{ owner_id: id, root_type_id: type, role: 'ImplSelf' @ 'NOW' }},
            *type_relation{{ source_id: type, target_id @ 'NOW' }}, *struct{{ id: target_id, name: '{of}' @ 'NOW' }}
         ?[id] := owner[owner_id], *method{{ id, owner_id, name: '{name}' @ 'NOW' }}"
    );
    let found = rows(db, &script);
    let [row] = &found[..] else {
        panic!("{} methods `{of}::{name}`", found.len())
    };
    to_uuid(&row[0]).expect("an ID")
}

/// What the last method call in a function leads to, and what is missing.
fn called(db: &Database, name: &str) -> (Vec<Target>, Vec<Cause>) {
    let (uses, gaps) = of(db, name);
    let uses = uses.into_iter();
    let uses = uses.filter(|one| one.kind == UseKind::MethodCall);
    let uses = uses.map(|one| (one.places[0].end, Ok(one.target)));
    let gaps = gaps.into_iter();
    let gaps = gaps.filter(|gap| gap.kind == Some(UseKind::MethodCall));
    let gaps = gaps.map(|gap| (gap.places[0].end, Err(gap.cause)));
    let all: Vec<_> = uses.chain(gaps).collect();
    let last = all.iter().map(|(end, _)| *end).max();
    let last = all.into_iter().filter(|(end, _)| Some(*end) == last);
    last.map(|(_, one)| one).partition_result()
}

fn of(db: &Database, name: &str) -> (Vec<CodeUse>, Vec<CodeGap>) {
    match uses_of(db, function(db, name)).expect("an answer") {
        Answer::All(uses) => (uses, Vec::new()),
        Answer::AtLeast(more) => {
            let gaps = more.gaps().to_vec();
            (more.found, gaps)
        }
    }
}

const BY_TYPES: [&str; 6] = [
    "by_result",
    "by_field",
    "by_trait",
    "by_pattern",
    "by_param",
    "by_std",
];

fn assert_all_known(db: &Database) {
    let known = [
        ("by_result", Target::Item(method(db, "Lamp", "glow"))),
        ("by_field", Target::Item(method(db, "Cord", "pull"))),
        ("by_trait", Target::Item(method(db, "Shine", "shine"))),
        ("by_pattern", Target::Item(method(db, "Lamp", "glow"))),
        ("by_param", Target::Item(method(db, "Desk", "tidy"))),
    ];
    for (name, target) in known {
        assert_eq!(called(db, name), (vec![target], vec![]), "{name}");
    }
    // As much as is known of `std` where no other member is needed.
    let in_app = called(db, "in_app");
    let len = Target::Std(
        ["std", "string", "String", "len"]
            .map(str::to_string)
            .to_vec(),
    );
    assert!(in_app.0.contains(&len) && in_app.1.is_empty(), "{in_app:?}");
    assert_eq!(called(db, "by_std"), in_app);
}

fn assert_none_known(db: &Database) {
    let old = Cause::OldTypes("core-lib".to_string());
    for name in BY_TYPES {
        let (found, gaps) = called(db, name);
        assert_eq!(found, [], "{name}");
        assert!(gaps.contains(&old), "{name}: {gaps:?}");
    }
}

/// Who calls the item, and whether that is all.
fn users_of(db: &Database, item: Uuid) -> (Vec<Uuid>, Vec<UserGap>) {
    let (users, gaps) = match package_links::users_of(db, item).expect("an answer") {
        Answer::All(users) => (users, Vec::new()),
        Answer::AtLeast(more) => {
            let gaps = more.gaps().to_vec();
            (more.found, gaps)
        }
    };
    let users = users.into_values();
    let users = users.flat_map(|users| users.code.into_values()).flatten();
    let gaps = gaps.into_iter().filter_map(|gap| match gap {
        AnyGap::Code(gap) => Some(gap),
        _ => None,
    });
    (users.map(|user| user.id).collect(), gaps.collect())
}

#[test]
fn a_method_is_found_by_a_type_of_another_member() {
    let folder = workspace();
    let db = index(folder.path());
    assert_all_known(&db);
    let mut users = users_of(&db, method(&db, "Lamp", "glow"));
    users.0.sort_unstable();
    let mut callers = ["by_result", "by_pattern"].map(|name| function(&db, name));
    callers.sort_unstable();
    assert_eq!(users, (callers.to_vec(), vec![]));
}

/// `make().glow()` is the method of `Cord` from here on.
#[test]
fn another_return_type_makes_all_open_that_came_from_types() {
    let folder = workspace();
    let db = index(folder.path());
    change_core(
        folder.path(),
        "pub fn make() -> Lamp { build() }",
        "pub fn make() -> Cord { Cord }",
    );
    // `app` cannot be read again now.
    let [core, app] = ["core", "app"].map(|name| folder.path().join(name));
    store_beside(&db, &core, std::slice::from_ref(&app));
    assert_none_known(&db);
    // A name leads there without a type.
    let (uses, gaps) = of(&db, "by_name");
    let uses: Vec<_> = uses.into_iter().map(|one| one.target).collect();
    let mut named = ["exit", "inside"].map(|name| Target::Item(function(&db, name)));
    named.sort_unstable();
    assert_eq!((uses, gaps), (named.to_vec(), vec![]));

    let (users, gaps) = users_of(&db, method(&db, "Cord", "glow"));
    assert_eq!(users, Vec::<Uuid>::new());
    // `in_app` too: its row does not say that the type is of `app`.
    let items = BY_TYPES.len() + 1;
    let cause = Cause::OldTypes("core-lib".to_string());
    assert!(
        gaps.contains(&UserGap::Anything { cause, items }),
        "{gaps:?}"
    );

    // Read again, all is known.
    store(&db, &app);
    let found = called(&db, "by_result");
    let glow = Target::Item(method(&db, "Cord", "glow"));
    assert_eq!(found, (vec![glow], vec![]));
}

#[test]
fn a_change_that_no_type_depends_on_leaves_all_known() {
    let folder = workspace();
    let db = index(folder.path());
    for (from, to) in [
        ("{ build() }", "{ let lamp = build(); lamp }"),
        ("pub struct Cord;", "/// Of silk.\npub struct Cord;"),
    ] {
        change_core(folder.path(), from, to);
        store(&db, &folder.path().join("core"));
        assert_all_known(&db);
    }
}

/// Nobody knows what the call makes. Rust allows an impl only in the package of the type or trait.
#[test]
fn a_macro_call_makes_only_types_of_its_own_package_open() {
    let folder = workspace();
    write(
        folder.path(),
        "core/src/lib.rs",
        &format!("{CORE}unknown::make!();\n"),
    );
    let db = index(folder.path());
    let tidy = Target::Item(method(&db, "Desk", "tidy"));
    assert_eq!(called(&db, "by_param"), (vec![tidy], vec![]));
    // A type cannot have two methods of one name (E0592), and what it has itself comes before all traits.
    for (name, ty, method_name) in [
        ("by_result", "Lamp", "glow"),
        ("by_field", "Cord", "pull"),
        ("by_pattern", "Lamp", "glow"),
    ] {
        let own = Target::Item(method(&db, ty, method_name));
        assert_eq!(called(&db, name), (vec![own], vec![]), "{name}");
    }
    // Open: `Cord` can get a `shine` of its own, which would come before that of the trait.
    let (_, gaps) = called(&db, "by_trait");
    assert!(matches!(gaps[..], [Cause::Inside(..)]), "{gaps:?}");
}

/// A derive that nobody has read can give more methods to its own type, and a type of `std` is none of a member: `std`
/// depends on no other package.
#[test]
fn a_derive_on_a_type_of_a_member_leaves_paths_into_std() {
    let folder = workspace();
    let derived =
        "#[derive(unknown::Make)] pub struct Lit; pub trait New { fn new(of: u8) -> Self; }";
    write(
        folder.path(),
        "core/src/lib.rs",
        &format!("{CORE}{derived}\n"),
    );
    let go = "pub fn by_path() { std::sync::Barrier::new(1); }";
    write(folder.path(), "app/src/lib.rs", &format!("{APP}{go}\n"));
    let (uses, gaps) = of(&index(folder.path()), "by_path");
    let targets: Vec<_> = uses.into_iter().map(|one| one.target).collect();
    let new = ["std", "sync", "Barrier", "new"].map(str::to_string);
    assert_eq!(targets, [Target::Std(new.to_vec())]);
    // What a `Barrier` drops is known only with the record of `std`.
    let gaps: Vec<_> = gaps.into_iter().map(|gap| gap.kind).collect();
    assert_eq!(gaps, [Some(UseKind::Drop)]);
}

/// A value of another member is dropped, and what that runs is not silent.
#[test]
fn the_drop_of_a_type_of_a_member_is_there() {
    let folder = workspace();
    let bell = "pub struct Bell; impl Drop for Bell { fn drop(&mut self) {} } pub struct Calm;";
    write(folder.path(), "core/src/lib.rs", &format!("{CORE}{bell}\n"));
    let go = "pub fn rings(_: Option<core_lib::Bell>) {}\npub fn is_calm(_: core_lib::Calm) {}";
    write(folder.path(), "app/src/lib.rs", &format!("{APP}{go}\n"));
    let db = index(folder.path());
    let (uses, gaps) = of(&db, "rings");
    let uses: Vec<_> = uses.into_iter().map(|one| (one.kind, one.target)).collect();
    let drop = method(&db, "Bell", "drop");
    assert_eq!(uses, [(UseKind::Drop, Target::Item(drop))]);
    assert_eq!(gaps, []);
    assert_eq!(of(&db, "is_calm"), (Vec::new(), Vec::new()));
}

/// Cargo builds a library without its tests for all others, also for their tests.
#[test]
fn what_a_member_has_only_for_its_tests_is_not_there_for_others() {
    for tests in [
        "#[cfg(test)] mod tests { unknown::make!(); }",
        "#[cfg(test)] unknown::make!();",
        "#[cfg(test)] mod tests { fn a() { unknown::make!(); } }",
        "#[cfg(test)] impl Cord { pub fn shine(&self) {} }",
        "#[cfg(test)] mod tests { impl std::ops::Deref for crate::Lamp { type Target = crate::Cord; fn deref(&self) -> &crate::Cord { &self.cord } } }",
    ] {
        let folder = workspace();
        write(
            folder.path(),
            "core/src/lib.rs",
            &format!("{CORE}{tests}\n"),
        );
        assert_all_known(&index(folder.path()));
    }
}

/// `lamp.glow()` can be this one then, if it takes the value by reference and the other does not.
#[test]
fn an_impl_inside_of_code_makes_types_old_too() {
    let folder = workspace();
    let db = index(folder.path());
    change_core(
        folder.path(),
        "{ build() }",
        "{ impl Lamp { pub fn dim(&self) {} } build() }",
    );
    let [core, app] = ["core", "app"].map(|name| folder.path().join(name));
    store_beside(&db, &core, &[app]);
    assert_none_known(&db);
}

#[test]
fn types_of_a_package_that_is_gone_are_old() {
    let folder = workspace();
    let db = index(folder.path());
    let core = rows(
        &db,
        "?[id] := *crate_context{ id, name: 'core-lib' @ 'NOW' }",
    );
    remove_crate(&db, to_uuid(&core[0][0]).expect("an ID")).expect("removed");
    let (found, gaps) = called(&db, "by_result");
    let old = Cause::OldTypes("core-lib".to_string());
    assert_eq!((found, gaps), (vec![], vec![old]));
}

/// Nothing tells what `core` has while its files cannot be read.
#[test]
fn a_member_beside_a_broken_one_has_open_types() {
    let folder = workspace();
    let db = index(folder.path());
    let [core, app] = ["core", "app"].map(|name| folder.path().join(name));
    store_beside(&db, &app, std::slice::from_ref(&core));
    for name in BY_TYPES {
        let (found, gaps) = called(&db, name);
        assert_eq!(found, [], "{name}");
        let is_open = |cause: &Cause| matches!(cause, Cause::Inside(..));
        assert!(
            !gaps.is_empty() && gaps.iter().all(is_open),
            "{name}: {gaps:?}"
        );
    }
    // It has not changed, but what needs it is read again.
    store(&db, &core);
    assert_all_known(&db);
}

#[test]
fn storing_the_same_again_writes_nothing() {
    let folder = workspace();
    let db = index(folder.path());
    let parsed = syn_parser::parse_workspace(folder.path(), None).expect("the workspace parses");
    let changes = db.store_workspace(parsed).expect("stored");
    let written: usize = changes.iter().map(|change| change.rows).sum();
    let times = rows(&db, "?[count(at)] := *typed_with{ namespace, at }");
    assert_eq!((written, times[0][0].get_int()), (0, Some(1)));
}
