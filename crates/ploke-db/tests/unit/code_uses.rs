//! Whose code names an item, and what the code of an item names, also in other members of a workspace.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ploke_core::Answer;
use ploke_db::code_uses::{
    self, Cause, CodeGap, CodeUse, Target, User, UserGap, addresses_of, users_of_path, uses_of_all,
};
use ploke_db::package_links::{self, UserGap as AnyGap};
use ploke_db::{Database, DbError, to_uuid};
use ploke_transform::schema::body_uses::{Limit, Meant};
use syn_parser::parser::bodies::UseKind;
use syn_parser::{KnownPackages, ParseWorkspaceConfig, parse_workspace_with_packages};
use tempfile::TempDir;
use uuid::Uuid;

use super::links_between_packages::{assert_like_new, index, store, write};

const CORE: &str = "\
pub mod light {
    pub struct Lamp { pub on: bool }
    impl Lamp {
        pub fn new() -> Self { Lamp { on: true } }
        pub fn glow(&self) {}
    }
    impl Default for Lamp { fn default() -> Self { Self::new() } }
    pub struct Cord(pub u8);
    pub enum Mode { Off, Dim(u8) }
    impl Mode { pub const TOP: u8 = 1; }
    pub type Lantern = Lamp;
    pub trait Shine { fn shine(&self) {} }
    pub const MAX: u8 = 1;
    pub fn glow() {}
}
pub mod prelude { pub use crate::light::*; }
pub fn here() { light::glow(); }
";

const MIDDLE: &str = "\
pub use core_lib;
pub use core_lib::light::glow as shine_on;
";

const APP: &str = "\
use core_lib::light::{self, glow, Lamp, Mode, Shine};
use core_lib::light::glow as other;
use renamed::shine_on;
pub fn by_import() { glow(); glow(); }
pub fn by_rename() { other(); }
pub fn by_path() { core_lib::light::glow(); light::glow(); }
pub fn by_middle() { shine_on(); renamed::core_lib::light::glow(); }
pub fn as_value() { run(glow); }
pub fn run(call: fn()) { call() }
pub fn in_code() { use core_lib::light::glow as inner; inner(); }
pub fn local() { let glow = || (); glow(); }
pub fn method(lamp: Lamp) { lamp.glow(); }
pub fn of_types(mode: Mode) -> u8 {
    Lamp::new(); light::Lantern::new(); light::Cord(1); Lamp { on: true };
    Shine::shine(&1);
    match mode { Mode::Off => light::MAX, Mode::Dim(at) => Mode::TOP }
}
pub fn unknown() { Lamp::default(); serde::call(); std::mem::drop(1); unknown!(); }
mod globs {
    use core_lib::prelude::*;
    pub fn by_glob() { glow(); let mode = Mode::Dim(MAX); drop(mode); }
}
";

fn write_member(root: &Path, folder: &str, text: &str) {
    write(root, &format!("{folder}/src/lib.rs"), text);
}

fn workspace() -> TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    let shared = "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"core\", \"middle\"]\n";
    write(root, "Cargo.toml", shared);
    // Without a known release, no answer is whole.
    write(root, "rust-toolchain", "1.101.0\n");
    let core = "core-lib = { path = \"../core\" }\n";
    let app = "core-lib = { path = \"../core\" }\nserde = \"1\"\n\
               renamed = { package = \"middle\", path = \"../middle\" }\n";
    for (folder, name, dependencies, text) in [
        ("core", "core-lib", "", CORE),
        ("middle", "middle", core, MIDDLE),
        ("app", "app", app, APP),
    ] {
        let manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\n{dependencies}"
        );
        write(root, &format!("{folder}/Cargo.toml"), &manifest);
        write_member(root, folder, text);
    }
    folder
}

fn id(db: &Database, table: &str, name: &str) -> Uuid {
    let script = format!("?[id] := *{table}{{ id, name: '{name}' @ 'NOW' }}");
    let rows = db.raw_query(&script).expect("items").rows;
    let [row] = &rows[..] else {
        panic!("{} items `{name}` in `{table}`", rows.len())
    };
    to_uuid(&row[0]).expect("an ID")
}

/// The part of the answer that is about code.
fn users_of(db: &Database, item: Uuid) -> Result<Answer<Vec<User>, UserGap>, DbError> {
    let (users, gaps) = match package_links::users_of(db, item)? {
        Answer::All(users) => (users, Vec::new()),
        Answer::AtLeast(more) => {
            let gaps = more.gaps().to_vec();
            (more.found, gaps)
        }
    };
    let users = users
        .into_values()
        .flat_map(|users| users.code.into_values());
    let gaps = gaps.into_iter().filter_map(|gap| match gap {
        AnyGap::Code(gap) => Some(gap),
        _ => None,
    });
    Ok(Answer::new(users.flatten().collect(), gaps.collect()))
}

/// What is found, and what is missing. It must not say that there is nothing else if there is a gap.
/// What is written in the code. Most tests here are about names. For the rest there are `code_has_rows_that_follow_its_changes`
/// (body_uses.rs), `what_start_reaches.rs`, and `body_unwritten.rs` in `syn_parser`.
fn uses_of(db: &Database, id: Uuid) -> Result<Answer<Vec<CodeUse>, CodeGap>, DbError> {
    let is_written = |kind: UseKind| !matches!(kind, UseKind::Deref | UseKind::Drop);
    let (mut found, mut gaps) = parts(Ok(code_uses::uses_of(db, id)?));
    found.retain(|one| is_written(one.kind));
    gaps.retain(|gap| gap.kind.is_none_or(is_written));
    Ok(Answer::new(found, gaps))
}

fn parts<T, G>(answer: Result<Answer<Vec<T>, G>, DbError>) -> (Vec<T>, Vec<G>)
where
    G: Clone,
{
    match answer.expect("an answer") {
        Answer::All(found) => (found, Vec::new()),
        Answer::AtLeast(more) => {
            let gaps = more.gaps().to_vec();
            (more.found, gaps)
        }
    }
}

fn name_of(db: &Database, id: Uuid) -> String {
    let found = addresses_of(db, &BTreeSet::from([id])).expect("an address");
    found[&id].name.clone()
}

fn sorted(lines: impl Iterator<Item = String>) -> Vec<String> {
    let mut lines: Vec<_> = lines.collect();
    lines.sort();
    lines
}

fn how(how: Meant) -> &'static str {
    match how {
        Meant::One => "",
        Meant::OneOf => " one of",
        Meant::AnyImpl => " any impl",
        Meant::Quiet => " quiet",
    }
}

/// `new Call 2`, or `std::mem::drop Call 1`
fn used(db: &Database, uses: &[CodeUse]) -> Vec<String> {
    sorted(uses.iter().map(|one| {
        let name = match &one.target {
            Target::Item(id) => name_of(db, *id),
            Target::Std(path) => path.join("::"),
        };
        let (kind, how) = (one.kind.as_str(), how(one.how));
        format!("{name} {kind}{how} {}", one.places.len())
    }))
}

/// `by_import Call 2`
fn users(db: &Database, users: &[User]) -> Vec<String> {
    sorted(users.iter().map(|one| {
        let (name, kind) = (name_of(db, one.id), one.kind.as_str());
        format!("{name} {kind}{} {}", how(one.how), one.places.len())
    }))
}

/// `NeedsTypes lamp.glow`
fn missing(gaps: &[CodeGap]) -> Vec<String> {
    sorted(
        gaps.iter()
            .map(|gap| format!("{} {}", cause(&gap.cause), gap.path)),
    )
}

fn cause(cause: &Cause) -> String {
    match cause {
        Cause::Inside(cause, None) => cause.as_str().to_string(),
        Cause::Inside(cause, Some(more)) => format!("{} ({more})", cause.as_str()),
        Cause::Outside(gap) => format!("{gap:?}"),
        Cause::OfTrait => "OfTrait".to_string(),
        Cause::ThroughAlias => "ThroughAlias".to_string(),
        Cause::OldTypes(package) => format!("OldTypes {package}"),
    }
}

/// Who else can use it.
fn hidden(db: &Database, gaps: &[UserGap]) -> Vec<String> {
    sorted(gaps.iter().map(|gap| match gap {
        UserGap::SameName { id, gap } => {
            format!(
                "{} may: {} {}",
                name_of(db, *id),
                cause(&gap.cause),
                gap.path
            )
        }
        UserGap::OwnMethods { items } => format!("own methods in {items}"),
        UserGap::Anything { cause: why, items } => format!("{} in {items}", cause(why)),
        UserGap::ThroughTrait(user) => format!("by the trait: {}", name_of(db, user.id)),
        UserGap::TraitOutside => "a trait outside".to_string(),
    }))
}

const USERS_OF_GLOW: [&str; 8] = [
    "as_value Value 1",
    "by_glob Call 1",
    "by_import Call 2",
    "by_middle Call 2",
    "by_path Call 2",
    "by_rename Call 1",
    "here Call 1",
    "in_code Call 1",
];

#[test]
fn users_are_found_in_all_members() {
    let folder = workspace();
    let db = index(folder.path());
    let (known, gaps) = parts(users_of(&db, id(&db, "function", "glow")));
    assert_eq!(users(&db, &known), USERS_OF_GLOW);
    // `unknown!()`. `serde::call` is no gap: a package of a registry cannot depend on a member.
    let anywhere = ["MacroCall in 1"];
    assert_eq!(hidden(&db, &gaps), anywhere);
    let by_import = id(&db, "function", "by_import");
    let user = known.iter().find(|one| one.id == by_import);
    let text = "pub fn by_import() { glow(); glow(); }";
    let names = user.expect("a user").places.iter();
    let names = names.map(|place| &text[place.clone()]);
    assert_eq!(names.collect::<Vec<_>>(), ["glow", "glow"]);
    let address = &addresses_of(&db, &BTreeSet::from([by_import])).expect("addresses")[&by_import];
    assert!(address.file_path.ends_with("app/src/lib.rs"));

    // A user in the package of the item, whose code also names something of another package
    let (known, _) = parts(users_of(&db, id(&db, "function", "run")));
    assert_eq!(users(&db, &known), ["as_value Call 1"]);

    // The type of `lamp` is of the other package.
    let (known, gaps) = parts(users_of(&db, id(&db, "method", "glow")));
    assert_eq!(users(&db, &known), ["method MethodCall 1"]);
    assert_eq!(hidden(&db, &gaps), anywhere);
}

#[test]
fn uses_of_code_are_found_in_all_members() {
    let folder = workspace();
    let db = index(folder.path());
    let of = |name: &str| parts(uses_of(&db, id(&db, "function", name)));
    let (types, gaps) = of("of_types");

    let wanted = [
        "Cord Call 1",
        "Dim Pattern 1",
        "Lamp Literal 1",
        "MAX Value 1",
        "Off Pattern 1",
        "TOP Value 1",
        "new Call 2",
        "shine Call 1",
    ];
    assert_eq!(used(&db, &types), wanted);
    assert_eq!(gaps, []);
    let dim = id(&db, "variant", "Dim");
    let dim = &addresses_of(&db, &BTreeSet::from([dim])).expect("addresses")[&dim];
    assert_eq!(dim.module_path, ["crate", "light", "Mode"]);
    assert_eq!(dim.kind, "variant");

    let (globs, gaps) = of("by_glob");
    let wanted = [
        "Dim Call 1",
        "MAX Value 1",
        "glow Call 1",
        // Another package could have had one, and has none.
        "std::prelude::v1::drop Call 1",
    ];
    assert_eq!(used(&db, &globs), wanted);

    assert_eq!(gaps, []);
    let (known, gaps) = of("unknown");
    let wanted = ["default Call 1", "std::mem::drop Call 1"];
    assert_eq!(used(&db, &known), wanted);
    let wanted = ["MacroCall unknown", "NotLoaded(\"serde\") serde::call"];
    assert_eq!(missing(&gaps), wanted);
    assert_eq!(missing(&of("run").1), ["OfValue call"]);
    assert_eq!(missing(&of("local").1), ["OfValue glow"]);
    let of_path = |path: &[&str]| parts(users_of_path(&db, path));
    let (known, gaps) = of_path(&["std", "mem", "drop"]);
    assert_eq!(users(&db, &known), ["unknown Call 1"]);
    let wanted = [
        "MacroCall in 1",
        "NeedsTypes (type of another package) in 3",
        "NotLoaded(\"serde\") in 1",
    ];
    assert_eq!(hidden(&db, &gaps), wanted);
    let known = users(&db, &of_path(&["std"]).0);
    assert_eq!(known, ["by_glob Call 1", "unknown Call 1"]);
    assert_eq!(of_path(&["std", "me"]).0, []);

    let of_struct = uses_of(&db, id(&db, "struct", "Lamp")).expect_err("a struct has no code");
    assert!(
        of_struct.to_string().contains("`Lamp` is a struct"),
        "{of_struct}"
    );
}

/// G1 of `design-calls-through-values.md`, each row of the table in its section 4.
const VALUES: &str = "\
pub trait Shape { fn area(&self) -> u8 { 0 } }
pub struct Lamp;
impl Lamp { pub fn on() {} }
impl Shape for Lamp { fn area(&self) -> u8 { 1 } }
pub struct Cup;
impl Shape for Cup {}
pub struct Hook { pub run: fn() }
pub struct Guard(pub u8);
pub const LIMIT: u8 = 1;
pub const HELD: fn() = stop;
pub static HOOK: fn() = go;
pub fn go() {}
pub fn stop() {}
impl From<Lamp> for Cup { fn from(_: Lamp) -> Cup { Cup } }
pub fn print<T>(_: T) {}
pub fn each<T, O>(_: [T; 1], _: fn(&T) -> O) {}
pub fn made<T>(_: T, _: fn(T) -> Cup) {}
pub fn each_dyn(_: fn(&(dyn Shape + 'static)) -> u8) {}
impl Hook {
pub fn all<T: Shape>(&self, run: fn(), lamps: [Lamp; 1]) -> fn() {
print(go); Hook { run: go }; let f = go; f as fn(); &stop; [go, stop];
let of_types = (Self::new, Lamp::on, Lamp::area, Cup::area, T::area, print::<Lamp>);
each(lamps, Shape::area); each([Cup], Shape::area); each_dyn(Shape::area); made(Lamp, Cup::from);
let made = (Guard, Some::<u8>, LIMIT, HOOK, Cup);
go(); Guard(1); HELD(); run(); (self.run)();
return stop
}
pub fn new() {}
}
";

/// Each name in the code of `owner` that is a value or a call, in the order of the text, with the item that it leads to. What
/// may be missing comes behind `?`.
fn values_in(db: &Database, text: &str, owner: Uuid, start: &str) -> Vec<String> {
    let start = text.find(start).expect("the item is there");
    let (uses, gaps) = parts(uses_of(db, owner));
    let uses = uses.iter().map(|one| {
        let target = match &one.target {
            Target::Item(id) => {
                let found = addresses_of(db, &BTreeSet::from([*id])).expect("an address");
                let at = &found[id];
                format!("{}::{}", at.module_path.join("::"), at.name)
            }
            Target::Std(path) => path.join("::"),
        };
        (one.kind, format!("{} {target}", how(one.how)), &one.places)
    });
    let gaps = gaps.iter().map(|gap| {
        let kind = gap.kind.expect("it is about a name");
        (kind, format!(" ? {}", cause(&gap.cause)), &gap.places)
    });
    let mut all = Vec::new();
    for (kind, to, places) in uses.chain(gaps) {
        if matches!(kind, UseKind::Value | UseKind::Call) {
            all.extend(places.iter().map(|place| {
                let written = &text[start + place.start..start + place.end];
                (place.start, format!("{written} {}{to}", kind.as_str()))
            }));
        }
    }
    all.sort();
    all.into_iter().map(|(_, line)| line).collect()
}

/// A path that stands as an expression is a use as a value, unless it is what a call calls or means a local name.
#[test]
fn a_name_that_is_no_call_is_a_value() {
    let one = Edited::new(VALUES);
    let of = |owner, start| values_in(&one.db, VALUES, owner, start);
    let all = of(id(&one.db, "method", "all"), "pub fn all");
    let wanted = [
        "print Call crate::print",
        "go Value crate::go",
        "go Value crate::go",
        "go Value crate::go",
        "stop Value crate::stop",
        "go Value crate::go",
        "stop Value crate::stop",
        "Self::new Value crate::Hook::new",
        "Lamp::on Value crate::Lamp::on",
        "Lamp::area Value crate::Lamp::area",
        "Cup::area Value crate::Shape::area",
        "T::area Value any impl crate::Shape::area",
        "print::<Lamp> Value crate::print",
        "each Call crate::each",
        "Shape::area Value crate::Lamp::area",
        "each Call crate::each",
        "Cup Value crate::Cup",
        // `Cup` takes the default.
        "Shape::area Value crate::Shape::area",
        "each_dyn Call crate::each_dyn",
        "Shape::area Value any impl crate::Shape::area",
        "made Call crate::made",
        "Lamp Value crate::Lamp",
        // The signature of `from` is in the record of `std`, which these tests do not have.
        "Cup::from Value any impl std::convert::From::from",
        "Guard Value crate::Guard",
        "Some::<u8> Value std::prelude::v1::Some",
        "LIMIT Value crate::LIMIT",
        "HOOK Value crate::HOOK",
        "Cup Value crate::Cup",
        "go Call crate::go",
        "Guard Call crate::Guard",
        "HELD Call ? OfValue",
        "HELD Call crate::HELD",
        "run Call ? OfValue",
        "run Call ? OfValue",
        "stop Value crate::stop",
    ];
    assert_eq!(all, wanted);
    let hook = of(id(&one.db, "static", "HOOK"), "pub static HOOK");
    assert_eq!(hook, ["go Value crate::go"]);
}

#[test]
fn links_follow_changes_of_either_member() {
    let folder = workspace();
    let root = folder.path();
    let db = index(root);
    let glow = id(&db, "function", "glow");
    let new = id(&db, "method", "new");
    let of = |item| users(&db, &parts(users_of(&db, item)).0);
    assert_eq!(of(new), ["default Call 1", "of_types Call 2"]);

    // Another item takes the name, and the one before is gone
    write_member(
        root,
        "core",
        &CORE.replace("pub fn glow() {}", "pub fn beam() {}"),
    );
    store(&db, &root.join("core"));
    let (known, gaps) = parts(uses_of(&db, id(&db, "function", "by_path")));
    assert_eq!(known, []);
    assert_eq!(missing(&gaps), ["NotPublic core_lib::light::glow"]);

    write_member(root, "core", CORE);
    store(&db, &root.join("core"));
    assert_eq!(of(glow), USERS_OF_GLOW);

    // Others cannot see it any more
    write_member(root, "core", &CORE.replace("pub fn new", "fn new"));
    store(&db, &root.join("core"));
    assert_eq!(of(new), ["default Call 1"]);

    write_member(root, "core", CORE);
    store(&db, &root.join("core"));
    write_member(root, "app", &APP.replace("other();", ""));
    store(&db, &root.join("app"));
    let left = of(glow);
    assert!(!left.contains(&"by_rename Call 1".to_string()));
    assert_eq!(left.len(), USERS_OF_GLOW.len() - 1);
}

/// A member that uses `core`. Its edits are followed by the database, which is compared with a new one.
struct Edited {
    folder: TempDir,
    db: Database,
}

impl Edited {
    fn new(text: &str) -> Self {
        let folder = workspace();
        write_member(folder.path(), "app", text);
        let db = index(folder.path());
        Self { folder, db }
    }

    fn write(&self, text: &str) {
        let root = self.folder.path();
        write_member(root, "app", text);
        store(&self.db, &root.join("app"));
        assert_like_new(&self.db, root);
    }

    /// What the function `go` names, with the module and kind.
    fn of_go(&self) -> Vec<String> {
        let (uses, gaps) = parts(uses_of(&self.db, id(&self.db, "function", "go")));
        assert_eq!(gaps, []);
        sorted(uses.iter().map(|one| {
            let Target::Item(id) = one.target else {
                panic!("not of this package: {one:?}")
            };
            let address = &addresses_of(&self.db, &BTreeSet::from([id])).expect("addresses")[&id];
            let (module, kind) = (address.module_path.join("::"), one.kind.as_str());
            format!("{module}::{} {kind} {:?}", address.name, one.places)
        }))
    }
}

/// The text of `go` stays, so its tree and the IDs in it could stay too. What its names lead to cannot.
#[test]
fn an_edited_import_leads_unchanged_code_to_another_function() {
    let source = "\
mod disk { pub fn save(_: u8) {} }
mod network { pub fn save(_: u8) {} }
use disk::save;
pub fn go(file: u8) { save(file) }
";
    let one = Edited::new(source);
    let hash = || {
        let script = "?[tracking_hash] := *function{ name: 'go', tracking_hash @ 'NOW' }";
        one.db.raw_query(script).expect("the function").rows
    };
    let before = hash();
    assert_eq!(before.len(), 1);
    assert_eq!(one.of_go(), ["crate::disk::save Call [22..26]"]);
    one.write(&source.replace("use disk::", "use network::"));
    assert_eq!(hash(), before);
    assert_eq!(one.of_go(), ["crate::network::save Call [22..26]"]);
}

#[test]
fn no_row_leads_to_a_function_that_the_code_no_longer_calls() {
    let source = "\
pub fn send(_: u8) {}
pub fn receive(_: u8) {}
pub fn go(blah: u8) { send(blah); send(blah) }
";
    let one = Edited::new(source);
    let send = id(&one.db, "function", "send");
    assert_eq!(one.of_go(), ["crate::send Call [22..26, 34..38]"]);
    one.write(&source.replacen("send(blah)", "receive(blah)", 1));
    assert_eq!(
        one.of_go(),
        ["crate::receive Call [22..29]", "crate::send Call [37..41]"]
    );
    one.write(&source.replace("send(blah)", "receive(blah)"));
    assert_eq!(one.of_go(), ["crate::receive Call [22..29, 37..44]"]);
    assert_eq!(parts(users_of(&one.db, send)).0, []);
}

/// Everything below is a gap in what is known of a package, and an answer that is called complete would be wrong.
#[test]
fn an_answer_says_what_is_missing() {
    let source = "\
unsafe extern \"C\" { pub fn abs(x: i32) -> i32; }
#[derive(Clone)] pub struct Lamp;
pub trait Glow { fn glow(&self); fn dim() {} }
impl Glow for Lamp { fn glow(&self) {} }
impl std::ops::Neg for Lamp { type Output = u8; fn neg(self) -> u8 { 1 } }
pub fn by_trait<T: Glow>(lamp: T) { T::glow(&lamp) }
pub fn complete() { by_trait(Lamp) }
pub fn foreign() { unsafe { abs(1) }; }
#[wrap::it] impl Lamp { pub fn by_wrap(&self); }
";
    let one = Edited::new(source);
    // Without the release of Rust there are the most gaps.
    let pin = one.folder.path().join("rust-toolchain");
    std::fs::remove_file(&pin).expect("removed");
    let store_all = || {
        let folders = ["core", "middle", "app"].map(|name| one.folder.path().join(name));
        for folder in &folders {
            store(&one.db, folder);
        }
        assert_like_new(&one.db, one.folder.path());
    };
    store_all();
    let of = |table: &str, name: &str| parts(uses_of(&one.db, id(&one.db, table, name)));
    let (known, gaps) = of("function", "complete");
    assert_eq!(used(&one.db, &known), ["Lamp Value 1", "by_trait Call 1"]);
    assert_eq!(gaps, []);
    assert_eq!(missing(&of("function", "abs").1), ["Foreign "]);
    assert_eq!(
        missing(&of("method", "clone").1),
        ["Derived (the last build was not with rustc 1.101.0) "]
    );
    assert_eq!(missing(&of("method", "by_wrap").1), ["Attribute "]);
    // The code of `T::glow` is that of an impl
    let (known, gaps) = of("function", "by_trait");
    assert_eq!(used(&one.db, &known), ["glow Call any impl 1"]);
    let doubt = "Doubt (the release of Rust is not known) T::glow";
    assert_eq!(missing(&gaps), [doubt]);
    let hidden_of = |method: &str| {
        let script = format!(
            "?[id] := *impl{{ id: owner, trait_type: of @ 'NOW' }}, of != null,
                *method{{ id, owner_id: owner, name: '{method}' @ 'NOW' }}"
        );
        let rows = one.db.raw_query(&script).expect("methods").rows;
        let [row] = &rows[..] else {
            panic!("{} methods `{method}`", rows.len())
        };
        let (known, gaps) = parts(users_of(&one.db, to_uuid(&row[0]).expect("an ID")));
        assert_eq!(known, []);
        hidden(&one.db, &gaps)
    };
    assert_eq!(
        hidden_of("glow"),
        [
            "Attribute in 1",
            "Derived (the last build was not with rustc 1.101.0) in 1",
            "by the trait: by_trait",
            "by_trait may: Doubt (the release of Rust is not known) T::glow"
        ]
    );
    assert_eq!(
        hidden_of("neg"),
        [
            "Attribute in 1",
            "Derived (the last build was not with rustc 1.101.0) in 1",
            "a trait outside"
        ]
    );

    std::fs::write(&pin, "1.101.0\n").expect("a pin");
    store_all();
    for (table, name) in [("function", "by_trait"), ("method", "clone")] {
        let answer = uses_of(&one.db, id(&one.db, table, name));
        assert_eq!(parts(answer).1, [], "{name}");
    }
}

/// The code of `Clone` is the same for each type. What the methods of a package's derive run, only that package knows.
#[test]
fn the_gap_of_a_derived_method_says_who_made_it() {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    write(
        root,
        "Cargo.toml",
        "[workspace]\nresolver = \"2\"\nmembers = [\"app\"]\n",
    );
    let app = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
         [dependencies]\nserde = \"1\"\nthiserror = \"2\"\n";
    write(root, "app/Cargo.toml", app);
    let text = "#[derive(Clone, serde::Serialize)] pub struct Lamp { pub name: u8 }\n\
         #[derive(Debug, thiserror::Error)] #[error(\"gone\")] pub struct Gone;\n\
         pub fn go() { #[derive(Clone)] struct Near; }\n";
    write_member(root, "app", text);

    // The rules for a derive only count for the source that they were compared with, which is that of crates.io.
    let mut lock = "version = 4\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\n\
         dependencies = [\"serde\", \"thiserror\"]\n"
        .to_string();
    let mut download = |name: &str, version: &str, needs: &str, more: &str, text: &str| {
        lock += &format!(
            "[[package]]\nname = \"{name}\"\nversion = \"{version}\"\n\
             source = \"registry+https://github.com/rust-lang/crates.io-index\"\ndependencies = [{needs}]\n"
        );
        let folder = format!("home/registry/src/index.crates.io-1/{name}-{version}");
        let manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"{version}\"\nedition = \"2021\"\n{more}"
        );
        write(root, &format!("{folder}/Cargo.toml"), &manifest);
        write(root, &format!("{folder}/.cargo-ok"), "{\"v\":1}");
        write_member(root, &folder, text);
    };
    let derive = |name: &str, helpers: &str| {
        format!(
            "#[proc_macro_derive({name}, attributes({helpers}))] pub fn derive_{name}\
             (_: proc_macro::TokenStream) -> proc_macro::TokenStream {{ panic!() }}\n"
        )
    };
    let macros = "[lib]\nproc-macro = true\n";
    download(
        "serde",
        "1.0.228",
        "\"serde_derive\"",
        "[dependencies]\nserde_derive = \"1\"\n",
        "pub use serde_derive::Serialize;\npub trait Serialize {}\n",
    );
    let serialize = derive("Serialize", "serde");
    download("serde_derive", "1.0.228", "", macros, &serialize);
    download(
        "thiserror",
        "2.0.18",
        "\"thiserror-impl\"",
        "[dependencies]\nthiserror-impl = \"2\"\n",
        "pub use thiserror_impl::*;\n",
    );
    let error = derive("Error", "backtrace, error, from, source");
    download("thiserror-impl", "2.0.18", "", macros, &error);
    write(root, "Cargo.lock", &lock);

    let known = KnownPackages::in_home(root.join("home"));
    let parsed = parse_workspace_with_packages(root, &ParseWorkspaceConfig::default(), &known)
        .expect("the workspace parses");
    let db = Database::init_with_schema().expect("database");
    db.store_workspace(parsed).expect("stored");
    let script = "?[of, name, id] := *method{ id, name, owner_id: owner @ 'NOW' },
        *impl{ id: owner, self_type: ty @ 'NOW' }, *type_relation{ source_id: ty, target_id @ 'NOW' },
        *struct{ id: target_id, name: of @ 'NOW' }";
    let rows = db.raw_query(script).expect("methods").rows;
    let found = rows.iter().map(|row| {
        let (known, gaps) = parts(uses_of(&db, to_uuid(&row[2]).expect("an ID")));
        assert_eq!(known, []);
        let [of, name] = [0, 1].map(|at| row[at].get_str().expect("a name"));
        format!("{of}::{name} {}", missing(&gaps).join(", "))
    });
    let wanted = [
        "Gone::fmt Derived (the last build was not with rustc 1.101.0) ",
        "Gone::fmt PackageDerive ",
        "Lamp::clone Derived (the last build was not with rustc 1.101.0) ",
        "Lamp::serialize PackageDerive ",
        "Near::clone Derived (the last build was not with rustc 1.101.0) ",
    ];
    assert_eq!(sorted(found), wanted);
    // It runs none of them.
    let gaps = parts(uses_of(&db, id(&db, "function", "go"))).1;
    assert_eq!(missing(&gaps), [""; 0]);
}

/// What a derive writes is only known for one release of rustc, so it is there after a build with that.
#[test]
fn a_build_gives_derived_methods_their_code() {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    let members = "[workspace]\nresolver = \"2\"\nmembers = [\"app\"]\n";
    write(root, "Cargo.toml", members);
    let manifest = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    write(root, "app/Cargo.toml", manifest);
    let text = "#[derive(Debug, Clone, PartialEq)] pub enum Way { In(u8), Out }\n";
    write_member(root, "app", text);
    let db = index(root);
    let row = |db: &Database, name: &str| {
        let (found, gaps) = parts(uses_of(db, id(db, "method", name)));
        (used(db, &found), missing(&gaps))
    };
    // `users_of` leaves out what an item's own methods use, so this reads the rows it starts from
    let users_of_out = |db: &Database| {
        let script = "?[name] := *variant{ id: target_id, name: 'Out' @ 'NOW' },
            *body_user{ target_id, owner_id: id @ 'NOW' }, *method{ id, name @ 'NOW' }";
        let rows = db.raw_query(script).expect("users").rows;
        let name = |row: &Vec<cozo::DataValue>| row[0].get_str().expect("a name").to_string();
        sorted(rows.iter().map(name))
    };
    let not_built = "Derived (the last build was not with rustc 1.101.0) ".to_string();
    for name in ["clone", "eq", "fmt"] {
        assert_eq!(row(&db, name), (vec![], vec![not_built.clone()]));
    }
    assert_eq!(users_of_out(&db), [""; 0]);

    let built = r#"{"outputs":{"1":{"stdout":"rustc 1.101.0 (4fe83d837 2026-12-22)\n"}}}"#;
    write(root, "target/.rustc_info.json", built);
    store(&db, &root.join("app"));
    let dyn_gap = "Derived (it hands the fields over as `&dyn Debug`) ".to_string();
    assert_eq!(row(&db, "fmt"), (vec![], vec![dyn_gap]));
    let of_clone = [
        "In Call 1",
        "In Pattern 1",
        "Out Pattern 1",
        "Out Value 1",
        "std::clone::Clone::clone Call any impl 1",
    ];
    let of_eq = [
        "In Pattern 2",
        "core::intrinsics::discriminant_value Call 2",
        "std::cmp::PartialEq::eq Operator 1",
    ];
    let texts = |all: &[&str]| all.iter().map(|it| it.to_string()).collect::<Vec<_>>();
    assert_eq!(row(&db, "clone"), (texts(&of_clone), vec![]));
    // What `discriminant_value` gives is known only with the record of `core`.
    let of_other = "NeedsTypes (type of another package) ";
    assert_eq!(row(&db, "eq"), (texts(&of_eq), texts(&[of_other])));
    assert_eq!(users_of_out(&db), ["clone"]);
    let fresh = index(root);
    for name in ["clone", "eq", "fmt"] {
        assert_eq!(row(&fresh, name), row(&db, name));
    }
}

/// `use other::*` can bring in a module or a type with the name of a built-in type, and rustc takes that before the type.
/// Otherwise a call of `str::from_utf8` could be made to run anything.
#[test]
fn a_name_from_a_glob_import_comes_before_a_built_in_type() {
    let folder = workspace();
    let root = folder.path();
    let shared = "\
pub mod str { pub fn from_utf8(_: &[u8]) {} pub fn parse() {} }
#[allow(non_camel_case_types)] pub struct u16;
impl u16 { pub const MAX: u8 = 1; }
pub trait Wide { fn wide() {} }
impl Wide for u16 {}
pub mod of_std { pub use std::*; pub use std::prelude::v1::*; }
";
    let calls = "str::from_utf8(&[]); f32::is_nan(1.0); usize::MAX; let a: usize = 1; u16::MAX; u16::wide();";
    let lines = [
        "MAX Value 1",
        "from_utf8 Call 1",
        "std::primitive::f32::is_nan Call 1",
        "std::primitive::usize::MAX Value 1",
        "wide Call 1",
    ];
    let ask = |app: &str| {
        write_member(root, "core", &format!("{CORE}{shared}"));
        write_member(root, "app", app);
        let db = index(root);
        let (known, gaps) = parts(uses_of(&db, id(&db, "function", "go")));
        (used(&db, &known), missing(&gaps))
    };
    for app in [
        format!("use core_lib::*; pub fn go() {{ {calls} }}"),
        format!("pub fn go() {{ use core_lib::*; {calls} }}"),
        format!("use core_lib::light::Shine; use core_lib::*; pub fn go() {{ {calls} }}"),
    ] {
        let (known, gaps) = ask(&app);
        assert_eq!(gaps, Vec::<String>::new(), "{app}");
        assert_eq!(known, lines, "{app}");
    }

    // Open: a trait that is not stored could have the name for the type, but only where the type is meant.
    let app =
        "use serde::Serialize; use core_lib::*; pub fn go() { usize::MAX; str::from_utf8(&[]); }";
    let (known, gaps) = ask(app);
    assert_eq!(gaps, ["NotLoaded(\"serde\") serde::Serialize::MAX"]);
    let wanted = [
        "from_utf8 Call 1",
        "std::primitive::usize::MAX Value one of 1",
    ];
    assert_eq!(known, wanted);

    // What the package takes from the standard library with `*` is there only if that has it.
    let calls = "str::from_utf8(&[]); f32::is_nan(1.0); u8::MAX; let a: u8 = 1;";
    let app = format!("use core_lib::of_std::*; pub fn go() {{ {calls} }}");
    let (known, gaps) = ask(&app);
    assert_eq!(gaps, Vec::<String>::new());
    let wanted = [
        "std::primitive::f32::is_nan Call 1",
        "std::primitive::u8 Type 1",
        "std::str::from_utf8 Call 1",
        "std::u8::MAX Value 1",
    ];
    assert_eq!(known, wanted);

    // Open: a package that is not stored can have the name, also where the one that is stored has none.
    let app = "use serde::*; use core_lib::*; pub fn go() { str::from_utf8(&[]); usize::MAX; }";
    let (known, gaps) = ask(app);
    let wanted = [
        "from_utf8 Call one of 1",
        "std::primitive::usize::MAX Value one of 1",
    ];
    assert_eq!(known, wanted);
    let wanted = [
        "NotLoaded(\"serde\") serde::*::MAX",
        "NotLoaded(\"serde\") serde::str::from_utf8",
        "NotLoaded(\"serde\") serde::usize::MAX",
    ];
    assert_eq!(gaps, wanted);
    write_member(root, "middle", &format!("{MIDDLE}pub use serde::*;"));
    let manifest = std::fs::read_to_string(root.join("middle/Cargo.toml")).expect("a manifest");
    write(root, "middle/Cargo.toml", &(manifest + "serde = \"1\"\n"));
    let app = "use renamed::*; pub fn go() { str::from_utf8(&[]); }";
    let (known, gaps) = ask(app);
    assert_eq!(known, ["std::primitive::str::from_utf8 Call one of 1"]);
    let wanted = [
        "MaybeFromGlob(\"serde\") renamed::str::from_utf8",
        "NotLoaded(\"serde\") serde::*::from_utf8",
    ];
    assert_eq!(gaps, wanted);
}

/// `use other::*` can also bring in a trait that has the name for a type.
#[test]
fn a_trait_from_a_glob_import_has_the_name() {
    let folder = workspace();
    let root = folder.path();
    let shared = "\
pub trait Wide { fn wide() {} fn is_nan(_: f32) {} }
impl Wide for u32 {} impl Wide for f32 {}
pub mod hidden { pub trait Deep { fn deep() {} } impl Deep for u32 {} }
pub use hidden::Deep as _;
pub mod above { pub use crate::*; }
pub mod of_std { pub use std::prelude::v1::*; pub use std::fmt::Debug; }
pub mod open { pub use std::os::unix::process::*; }
";
    let ask = |app: &str| {
        write_member(root, "core", &format!("{CORE}{shared}"));
        write_member(root, "app", &format!("pub struct Own;\n{app}"));
        let db = index(root);
        let (known, gaps) = parts(uses_of(&db, id(&db, "function", "go")));
        (used(&db, &known), missing(&gaps))
    };
    let calls = "u32::wide(); u32::deep(); f32::is_nan(1.0);";
    for app in [
        format!("use core_lib::*; pub fn go() {{ {calls} }}"),
        format!("pub fn go() {{ use core_lib::*; {calls} }}"),
        format!("use core_lib::above::*; pub fn go() {{ {calls} }}"),
    ] {
        let (known, gaps) = ask(&app);
        // Open: ploke has no full list of what built-in types have, and what they have comes before all traits. It is so for
        // `is_nan`.
        let wanted = [
            "Doubt (std has more: f32) f32::is_nan",
            "Doubt (std has more: u32) u32::deep",
            "Doubt (std has more: u32) u32::wide",
        ];
        assert_eq!(gaps, wanted, "{app}");
        let wanted = ["deep Call 1", "is_nan Call 1", "wide Call 1"];
        assert_eq!(known, wanted, "{app}");
    }

    let app = "use core_lib::of_std::*; pub fn go() { u32::wide(); }";
    let (known, gaps) = ask(app);
    assert_eq!(gaps, Vec::<String>::new());
    assert_eq!(known, ["std::primitive::u32::wide Call 1"]);

    // Open: ploke does not know which traits this module of the standard library has.
    let app = "use core_lib::open::*; pub fn go() { u32::wide(); }";
    let (known, gaps) = ask(app);
    assert_eq!(known, ["std::primitive::u32::wide Call one of 1"]);
    let wanted = ["MaybeFromGlob(\"std\") std::os::unix::process::*::wide"];
    assert_eq!(gaps, wanted);
}

/// `ploke-db` must see a path into the standard library also if another package has a name of its own for it.
#[test]
fn a_door_behind_another_package_keeps_its_path() {
    let folder = workspace();
    let root = folder.path();
    let doors = "pub mod doors { pub use std::process::Command; pub use std::thread::*; pub use std::io::*; }\n";
    write_member(root, "core", &format!("{CORE}{doors}"));
    write_member(
        root,
        "app",
        "pub fn go() { core_lib::doors::Command::new(\"true\"); core_lib::doors::spawn(run); }\nfn run() {}",
    );
    let db = index(root);
    let (known, gaps) = parts(uses_of(&db, id(&db, "function", "go")));
    let wanted = [
        "run Value 1",
        "std::io::spawn Call one of 1",
        "std::process::Command::new Call 1",
        "std::thread::spawn Call one of 1",
    ];
    assert_eq!(used(&db, &known), wanted);
    assert_eq!(gaps, []);
    let (known, _) = parts(users_of_path(&db, &["std", "process"]));
    assert_eq!(users(&db, &known), ["go Call 1"]);
}

/// Old rows, or a fault in the linking, must not look like a name without a gap.
#[test]
fn a_path_that_was_not_looked_up_is_an_error() {
    let folder = workspace();
    let db = index(folder.path());
    let go = id(&db, "function", "by_import");
    let script = format!(
        "?[owner_id, at, links, in_std, gaps, unmeant] := owner_id = to_uuid('{go}'), at = 'RETRACT',
            *body_outside{{ owner_id, links, in_std, gaps, unmeant @ 'NOW' }}
        :put body_outside {{ owner_id, at => links, in_std, gaps, unmeant }}"
    );
    db.run_script(&script, Default::default(), cozo::ScriptMutability::Mutable)
        .expect("removed");
    let error = uses_of(&db, go).expect_err("nothing says where `glow` leads");
    assert!(error.to_string().contains("never looked up"), "{error}");
}

/// `create_new_backup_default` opens a file of any format, and `ploke-eval` keeps its starting databases with it. One from
/// before these tables must not answer that code names nothing.
#[test]
fn a_database_without_these_tables_is_an_error() {
    let folder = workspace();
    let db = index(folder.path());
    let (go, glow) = (
        id(&db, "function", "by_import"),
        id(&db, "function", "glow"),
    );
    for (table, is_way_back) in [("body_user", true), ("body", false)] {
        db.run_script(
            &format!("::remove {table}"),
            Default::default(),
            cozo::ScriptMutability::Mutable,
        )
        .expect("removed");
        let error = match is_way_back {
            true => users_of(&db, glow).expect_err("no table for users"),
            false => uses_of(&db, go).expect_err("no table for code"),
        };
        assert!(error.to_string().contains(table), "{error}");
    }
}

/// A type that code names only by one of its variants, constants or methods is used, but not by its own methods.
#[test]
fn a_type_has_the_users_of_its_parts() {
    let source = "\
pub enum Way { Left, Right }
impl Way { pub fn flip(self) -> Self { match self { Way::Left => Way::Right, Way::Right => Way::Left } } }
pub struct Torch;
impl Torch { pub const MAX: u8 = 1; pub fn glow(&self) {} }
pub trait Stat { fn stat() -> u8; }
impl Stat for u8 { fn stat() -> u8 { 1 } }
pub struct Unused;
impl Unused { pub fn again() { Unused::again() } }
pub fn by_variant() { Way::Left; }
pub fn by_const() -> u8 { Torch::MAX }
pub fn by_path() -> u8 { <u8 as Stat>::stat() }
";
    let one = Edited::new(source);
    let all_of = |table: &str, name: &str| {
        let answer = users_of(&one.db, id(&one.db, table, name)).expect("users");
        let Answer::All(found) = answer else {
            panic!("{name}: {answer:?}")
        };
        users(&one.db, &found)
    };
    assert_eq!(all_of("enum", "Way"), ["by_variant Value 1"]);
    assert_eq!(all_of("struct", "Torch"), ["by_const Value 1"]);
    assert_eq!(all_of("trait", "Stat"), ["by_path Call 1"]);
    assert_eq!(all_of("struct", "Unused"), [""; 0]);
    let unused = package_links::users_of(&one.db, id(&one.db, "struct", "Unused"));
    let Ok(Answer::All(unused)) = unused else {
        panic!("{unused:?}")
    };
    // Its own impl
    let users = unused
        .into_values()
        .flat_map(|users| users.items.into_values());
    let expected = BTreeSet::from([package_links::UseKind::Impl]);
    assert_eq!(users.collect::<Vec<_>>(), [expected]);

    let off = package_links::users_of(&one.db, id(&one.db, "variant", "Left"));
    let error = off.expect_err("the enum has the answer").to_string();
    assert!(error.contains("among those of its enum"), "{error}");

    // The type of `it` is not known, and `Way::Low` is not there
    one.write(&format!(
        "{source}pub fn open(it: gone::It) {{ it.glow(); Way::Low; }}\n"
    ));
    let gaps = |table: &str, name: &str| {
        hidden(
            &one.db,
            &parts(users_of(&one.db, id(&one.db, table, name))).1,
        )
    };
    assert_eq!(gaps("struct", "Torch"), ["own methods in 1"]);
    let low = gaps("enum", "Way");
    assert!(
        low.len() == 1 && low[0].starts_with("open may: "),
        "{low:?}"
    );
    assert!(low[0].ends_with("Way::Low"), "{low:?}");
    assert_eq!(gaps("struct", "Unused"), [""; 0]);
}

/// The gaps are found by an index. Reading all code has to give the same ones, for every item that all members can name.
#[test]
fn the_index_of_open_names_misses_nothing() {
    let folder = workspace();
    let root = folder.path();
    let more = "
pub fn many(a: Lamp, b: serde::It) { a.glow(); b.glow(); b.new(); b.shine(); b.default(); serde::glow(); serde::Mode::Off; Mode::Low; print!(); }
#[derive(Clone)] pub struct Copied;
";
    write_member(root, "app", &format!("{APP}{more}"));
    let db = index(root);
    for is_changed in [false, true] {
        if is_changed {
            write_member(
                root,
                "app",
                &format!("{APP}{}", more.replace("b.glow(); ", "")),
            );
            store(&db, &root.join("app"));
        }
        let all = uses_of_all(&db).expect("all code");
        let mut compared = 0;
        for table in [
            "function",
            "method",
            "struct",
            "enum",
            "trait",
            "type_alias",
            "const",
            "assoc_const",
        ] {
            let script = format!(
                "?[id, name] := *crate_context{{ name: package, id: crate @ 'NOW' }}, package == 'core-lib',
                    *crate_ids{{ namespace: crate, relation, ids }}, relation == '{table}', id in ids,
                    *{table}{{ id, name @ 'NOW' }}"
            );
            for row in db.raw_query(&script).expect("items").rows {
                let (item, name) = (
                    to_uuid(&row[0]).expect("an ID"),
                    row[1].get_str().expect("a name"),
                );
                let has_parts = ["struct", "enum", "trait", "type_alias"].contains(&table);
                let (mut same, mut anything) =
                    (BTreeSet::new(), BTreeMap::<String, BTreeSet<Uuid>>::new());
                for (owner, answer) in &all {
                    let Answer::AtLeast(more) = answer else {
                        continue;
                    };
                    for gap in more.gaps() {
                        // Nothing of a registry can lead to a member
                        if gap.path.starts_with("serde::") {
                            continue;
                        }
                        let is_call = gap.kind.is_some_and(|kind| kind.as_str() == "MethodCall");
                        let mut names = gap.path.rsplit("::");
                        let is_named =
                            names.next() == Some(name) || has_parts && names.any(|one| one == name);
                        let limit = match &gap.cause {
                            Cause::Inside(cause, _) => cause.limit(),
                            Cause::Outside(_) => Limit::Renamed,
                            Cause::OfTrait | Cause::ThroughAlias => Limit::SameName,
                            Cause::OldTypes(_) => Limit::Anything,
                        };
                        let can_be_named = matches!(limit, Limit::SameName | Limit::Renamed);
                        if can_be_named && is_named && (!is_call || table == "method") {
                            same.insert((*owner, format!("{gap:?}")));
                        } else if limit.has_any_name() {
                            anything
                                .entry(cause(&gap.cause))
                                .or_default()
                                .insert(*owner);
                        }
                    }
                }
                let (_, gaps) = parts(users_of(&db, item));
                let (mut by_name, mut others) = (BTreeSet::new(), BTreeMap::new());
                for gap in gaps {
                    match gap {
                        UserGap::SameName { id, gap } => {
                            _ = by_name.insert((id, format!("{gap:?}")))
                        }
                        UserGap::Anything { cause: why, items } => {
                            _ = others.insert(cause(&why), items)
                        }
                        _ => {}
                    }
                }
                let anything: BTreeMap<_, _> = anything
                    .into_iter()
                    .map(|(why, of)| (why, of.len()))
                    .collect();
                assert_eq!(by_name, same, "{table} {name}");
                assert_eq!(others, anything, "{table} {name}");
                compared += same.len();
            }
        }
        assert!(compared > 5, "only {compared}");
    }
}

/// Macros write `$crate` of another package like this.
#[test]
fn a_path_that_starts_with_colons_leads_to_the_item_of_a_member() {
    let folder = workspace();
    let text = "\
mod core_lib { pub mod light { pub fn glow() {} } }
pub fn by_colons() { ::core_lib::light::glow(); }
pub fn renamed() { ::renamed::shine_on(); }
pub fn of_std() { ::std::process::exit(1); }
pub fn nowhere() { ::nothing::glow(); }
";
    write_member(folder.path(), "app", text);
    let db = index(folder.path());
    let of = |name: &str| {
        let (found, gaps) = parts(uses_of(&db, id(&db, "function", name)));
        let items = found.iter().map(|one| match &one.target {
            Target::Item(id) => {
                let found = addresses_of(&db, &BTreeSet::from([*id])).expect("an address");
                format!("{:?}", found[id])
            }
            Target::Std(path) => path.join("::"),
        });
        (items.collect::<Vec<_>>(), gaps.len())
    };
    let (by_colons, gaps) = of("by_colons");
    assert!(
        by_colons.len() == 1 && by_colons[0].contains("/core/src/lib.rs"),
        "{by_colons:?}"
    );
    assert_eq!(gaps, 0);
    assert_eq!(of("renamed"), (by_colons, 0));
    assert_eq!(of("of_std"), (vec!["std::process::exit".to_string()], 0));
    assert_eq!(of("nowhere"), (vec![], 1));
}

/// The threads of a program have 2 MB of stack for this, which is enough for some 100 levels in a debug build.
#[test]
fn deeply_nested_code_is_read_stored_and_asked() {
    const DEPTH: usize = 600;
    let folder = workspace();
    let (open, close) = ("run(".repeat(DEPTH), ")".repeat(DEPTH));
    let blocks = format!("{}deepest();{}", "{ ".repeat(DEPTH), " }".repeat(DEPTH));
    let text = format!(
        "pub fn run(a: u8) -> u8 {{ a }}\npub fn deepest() {{}}\n\
         pub fn calls() -> u8 {{ {open}1{close} }}\npub fn blocks() {{ {blocks} }}\n"
    );
    write_member(folder.path(), "app", &text);
    let db = index(folder.path());
    let of = |name: &str| parts(uses_of(&db, id(&db, "function", name)));
    let (calls, gaps) = of("calls");
    assert_eq!(used(&db, &calls), [format!("run Call {DEPTH}")]);
    assert_eq!(gaps, []);
    let (blocks, gaps) = of("blocks");
    assert_eq!(used(&db, &blocks), ["deepest Call 1"]);
    assert_eq!(gaps, []);
}
