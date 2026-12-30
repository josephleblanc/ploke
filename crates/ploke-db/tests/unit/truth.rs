//! Facts in which nomon's and Wren's versions differed when they were compared on 2026-12-29. Each expected value was
//! written by hand from the Rust reference, not taken from either version. An ignored test names the lane of `MERGE.md`
//! that brings the right answer. `tools/truth/facts.pl` in the same folder asks the same of all four versions.

use std::collections::BTreeSet;
use std::fs;

use cozo::DataValue;
use ploke_db::{Database, to_uuid};
use syn_parser::try_run_phases_and_merge;
use uuid::Uuid;

use super::source_to_rows::{Row, Tables};

const EDITIONS: [&str; 3] = ["2015", "2018", "2021"];

/// A small package, stored.
struct Stored(Tables);

fn text(value: &DataValue) -> &str {
    value.get_str().unwrap_or_default()
}

fn is_true(row: &Row, column: &str) -> bool {
    let value = row.get(column);
    let value = value.unwrap_or_else(|| panic!("no column {column}"));
    value.get_bool().expect("a bool")
}

fn path_of(row: &Row) -> String {
    let path = row.get("path").and_then(DataValue::get_slice);
    path.unwrap_or_default()
        .iter()
        .map(text)
        .collect::<Vec<_>>()
        .join("::")
}

impl Stored {
    /// A library of one file.
    fn library(edition: &str, source: &str) -> Self {
        Self::package(edition, "", &[("src/lib.rs", source)])
    }

    /// The files are relative to the package. `more` is added to its `Cargo.toml`.
    fn package(edition: &str, more: &str, files: &[(&str, &str)]) -> Self {
        let folder = tempfile::tempdir().expect("temporary folder");
        let root = fs::canonicalize(folder.path()).expect("folder").join("own");
        let manifest = format!(
            "[package]\nname = \"own\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n{more}"
        );
        fs::create_dir_all(&root).expect("folder");
        for (path, text) in files.iter().chain([&("Cargo.toml", manifest.as_str())]) {
            let path = root.join(path);
            fs::create_dir_all(path.parent().expect("parent")).expect("folder");
            fs::write(path, text).expect("write file");
        }
        let mut parsed = try_run_phases_and_merge(&root)
            .unwrap_or_else(|error| panic!("edition {edition}: {error}"));
        let graph = parsed.extract_merged_graph().expect("graph");
        let db = Database::init_with_schema().expect("empty database");
        db.store_crate(graph, &parsed.extract_module_trees())
            .expect("stored");
        Self(Tables::read(&db))
    }

    fn find(&self, table: &str, name: &str) -> Option<&Row> {
        let mut rows = self.0.of(table).iter();
        rows.find(|row| text(&row["name"]) == name)
    }

    fn named(&self, table: &str, name: &str) -> &Row {
        self.find(table, name)
            .unwrap_or_else(|| panic!("no {table} {name}"))
    }

    fn id(&self, table: &str, name: &str) -> Uuid {
        to_uuid(&self.named(table, name)["id"]).expect("an ID")
    }

    /// `struct Bulb`, for the ID of an item.
    fn label(&self, id: Uuid) -> String {
        let kinds = [
            "function",
            "struct",
            "enum",
            "union",
            "trait",
            "type_alias",
            "const",
            "static",
            "macro",
            "module",
            "import",
            "impl",
            "method",
            "field",
            "variant",
            "generic_type",
        ];
        for kind in kinds {
            let mut rows = self.0.of(kind).iter();
            if let Some(row) = rows.find(|row| to_uuid(&row["id"]).is_ok_and(|found| found == id)) {
                let name = row.get("name").map(text).unwrap_or_default();
                return format!("{kind} {name}").trim_end().to_string();
            }
        }
        panic!("no item {id}")
    }

    /// The items that a type leads to.
    fn links(&self, id: Uuid) -> Vec<String> {
        let rows = self.0.of("type_relation").iter();
        let rows = rows.filter(|row| to_uuid(&row["source_id"]).is_ok_and(|found| found == id));
        let links: BTreeSet<_> = rows
            .map(|row| self.label(to_uuid(&row["target_id"]).expect("an ID")))
            .collect();
        links.into_iter().collect()
    }

    /// The types with this path in and below a type.
    fn inside(&self, id: Uuid, path: &str) -> Vec<Uuid> {
        let (mut open, mut seen) = (vec![id], BTreeSet::new());
        while let Some(next) = open.pop() {
            if seen.insert(next) {
                let below = self.0.of("type_contains").iter();
                let below =
                    below.filter(|row| to_uuid(&row["parent_type_id"]).is_ok_and(|id| id == next));
                open.extend(below.map(|row| to_uuid(&row["child_type_id"]).expect("an ID")));
            }
        }
        let names = ["named_type", "trait_ref_type"].map(|table| self.0.of(table));
        let names = names
            .into_iter()
            .flatten()
            .filter(|row| path_of(row) == path);
        let names = names.map(|row| to_uuid(&row["type_id"]).expect("an ID"));
        names.filter(|id| seen.contains(id)).collect()
    }

    /// What `path` leads to in the type of a parameter with this name.
    fn param(&self, name: &str, path: &str) -> Vec<String> {
        let id = to_uuid(&self.named("param", name)["type_id"]).expect("an ID");
        let found = self.inside(id, path);
        assert_eq!(found.len(), 1, "`{path}` in the type of {name}");
        self.links(found[0])
    }

    /// The items that a `use` with this visible name takes.
    fn import(&self, name: &str) -> Vec<String> {
        let id = self.id("import", name);
        let edges = self.0.of("syntax_edge").iter();
        let edges = edges.filter(|row| text(&row["relation_kind"]) == "ImportedBy");
        let ends = edges.map(|row| {
            let ends = ["source_id", "target_id"];
            ends.map(|column| to_uuid(&row[column]).expect("an ID"))
        });
        let items = ends.filter_map(|[item, import]| (import == id).then(|| self.label(item)));
        items.collect::<BTreeSet<_>>().into_iter().collect()
    }

    /// The items with an attribute whose name or argument has this word.
    fn attribute(&self, word: &str) -> Vec<String> {
        let rows = self.0.of("attribute").iter();
        let rows = rows.filter(|row| format!("{:?}{:?}", row["name"], row["args"]).contains(word));
        rows.map(|row| self.label(to_uuid(&row["owner_id"]).expect("an ID")))
            .collect()
    }
}

// ---- types ----

#[test]
#[ignore = "lane types"]
fn each_associated_type_has_its_own_parameter() {
    let source = "pub trait Two { type First<U>: Into<U>; type Second<U>: Into<U>; }";
    for edition in EDITIONS {
        let stored = Stored::library(edition, source);
        let uses = stored.0.of("named_type").iter();
        let uses: Vec<_> = uses.filter(|row| path_of(row) == "U").collect();
        assert_eq!(uses.len(), 2, "one type for each `U`");
        let targets = stored.0.of("type_relation").iter();
        let ids: Vec<_> = uses.iter().map(|row| &row["type_id"]).collect();
        let targets = targets.filter(|row| ids.contains(&&row["source_id"]));
        let targets: BTreeSet<_> = targets.map(|row| row["target_id"].clone()).collect();
        assert_eq!(targets.len(), 2, "each leads to its own parameter");
    }
}

#[test]
#[ignore = "lane types"]
fn a_const_bound_is_read() {
    let source =
        "pub trait Tr {}\npub const fn tilde<T: ~const Tr>() {}\npub const fn plain<T: Tr>() {}\n";
    for edition in ["2018", "2021"] {
        let stored = Stored::library(edition, source);
        let bounds = stored.0.of("type_use").iter();
        let bounds = bounds.filter(|row| text(&row["role"]) == "GenericBound");
        assert_eq!(bounds.count(), 2);
    }
}

#[test]
#[ignore = "lane types"]
fn names_in_a_function_pointer_are_kept() {
    let source = "pub type Pair = fn(first_nm: u8, second_nm: u16);";
    let stored = Stored::library("2021", source);
    let tables = ["function_type", "type_contains", "type_argument"];
    let pointer = format!("{:?}", tables.map(|table| stored.0.of(table)));
    assert!(pointer.contains("first_nm") && pointer.contains("second_nm"));
}

// ---- items ----

#[test]
#[ignore = "lane items"]
fn words_before_fn() {
    let source = r#"
pub struct S;
pub fn plain() {}
pub unsafe fn danger() {}
pub const fn fixed() {}
pub unsafe extern "system" fn both() {}
impl S { pub async fn later(&self) {} pub extern "C" fn outside(&self) {} }
"#;
    let stored = Stored::library("2021", source);
    let words = |table: &str, name: &str| {
        let row = stored.named(table, name);
        ["is_const", "is_async", "is_unsafe", "is_extern"].map(|word| is_true(row, word))
    };
    assert_eq!(words("function", "plain"), [false, false, false, false]);
    assert_eq!(words("function", "danger"), [false, false, true, false]);
    assert_eq!(words("function", "fixed"), [true, false, false, false]);
    assert_eq!(words("function", "both"), [false, false, true, true]);
    assert_eq!(text(&stored.named("function", "both")["abi"]), "system");
    assert_eq!(words("method", "later"), [false, true, false, false]);
    assert_eq!(words("method", "outside"), [false, false, false, true]);
}

#[test]
#[ignore = "lane items"]
fn words_before_trait_and_impl() {
    let source = "pub struct S;\npub unsafe trait Risky {}\npub auto trait Marks {}\nunsafe impl Risky for S {}\nimpl S {}\n";
    let stored = Stored::library("2021", source);
    let words = |name: &str| {
        ["is_unsafe", "is_auto"].map(|word| is_true(stored.named("trait", name), word))
    };
    assert_eq!(words("Risky"), [true, false]);
    assert_eq!(words("Marks"), [false, true]);
    let impls = stored.0.of("impl").iter();
    let risky: Vec<_> = impls.filter(|row| is_true(row, "is_unsafe")).collect();
    assert_eq!(risky.len(), 1);
    assert_ne!(risky[0]["trait_type"], DataValue::Null);
}

#[test]
#[ignore = "lane items"]
fn a_method_without_a_body_is_stored() {
    let source = "pub struct S;\n#[wrap::it]\nimpl S { pub fn nobody(&self, x: u8) -> u16; pub fn withbody(&self) {} }\n";
    for edition in EDITIONS {
        let stored = Stored::library(edition, source);
        assert!(stored.find("method", "nobody").is_some(), "{edition}");
        assert!(stored.find("method", "withbody").is_some(), "{edition}");
    }
}

#[test]
#[ignore = "lane items"]
fn safe_functions_of_an_extern_block() {
    let source = "unsafe extern \"C\" { pub safe fn calm(); pub unsafe fn wild(); pub fn bare(); }";
    for edition in EDITIONS {
        let stored = Stored::library(edition, source);
        let danger = |name: &str| is_true(stored.named("function", name), "is_unsafe");
        assert_eq!(
            [danger("calm"), danger("wild"), danger("bare")],
            [false, true, true]
        );
    }
}

#[test]
fn docs_and_attributes_of_the_parts_of_an_item() {
    let source = r#"
/// use docs
#[allow(mark_use)]
pub use std::fmt;
pub struct S {
    /// field docs
    #[allow(mark_field)]
    pub fld: u8,
}
pub enum E {
    /// variant docs
    #[allow(mark_variant)]
    One,
}
#[wrap(mark_impl)]
impl S {
    #[allow(mark_method)]
    pub fn meth(&self) {}
}
"#;
    for edition in EDITIONS {
        let stored = Stored::library(edition, source);
        let docs = |table: &str, name: &str| {
            text(&stored.named(table, name)["docstring"])
                .trim()
                .to_string()
        };
        assert_eq!(docs("import", "fmt"), "use docs");
        assert_eq!(docs("field", "fld"), "field docs");
        assert_eq!(docs("variant", "One"), "variant docs");
        assert_eq!(stored.attribute("mark_use"), ["import fmt"]);
        assert_eq!(stored.attribute("mark_field"), ["field fld"]);
        assert_eq!(stored.attribute("mark_variant"), ["variant One"]);
        assert_eq!(stored.attribute("mark_impl"), ["impl"]);
        assert_eq!(stored.attribute("mark_method"), ["method meth"]);
    }
}

#[test]
fn parameters_of_methods() {
    let source =
        "pub struct S;\nimpl S { pub fn meth(self: Box<Self>, first: u8, second: S) {} }\n";
    for edition in EDITIONS {
        let stored = Stored::library(edition, source);
        let params: BTreeSet<_> = stored
            .0
            .of("param")
            .iter()
            .map(|row| {
                (
                    row["param_index"].get_int().expect("a place"),
                    text(&row["name"]),
                    is_true(row, "is_self"),
                )
            })
            .collect();
        let expected = [(0, "self", true), (1, "first", false), (2, "second", false)];
        assert_eq!(params, BTreeSet::from(expected), "{edition}");
        assert_eq!(stored.param("second", "S"), ["struct S"]);
    }
}

#[test]
fn visibility_of_an_extern_crate() {
    let source = "pub extern crate core as open;\nextern crate std as closed;\npub(crate) extern crate alloc as half;\n";
    for edition in EDITIONS {
        let stored = Stored::library(edition, source);
        let kinds =
            ["open", "closed", "half"].map(|name| text(&stored.named("import", name)["vis_kind"]));
        assert_eq!(kinds, ["public", "inherited", "crate"], "{edition}");
    }
}

// ---- links ----

#[test]
#[ignore = "lane links"]
fn an_exported_macro_is_at_the_root_only() {
    let source = r#"
pub mod inner { pub mod deep { #[macro_export] macro_rules! shown { () => {}; } } }
pub mod right { use crate::shown as from_root; }
pub mod wrong { use crate::inner::deep::shown as from_module; }
"#;
    for edition in EDITIONS {
        let stored = Stored::library(edition, source);
        assert_eq!(stored.import("from_root"), ["macro shown"], "{edition}");
        assert_eq!(stored.import("from_module"), [""; 0], "{edition}");
    }
}

#[test]
#[ignore = "lane links"]
fn a_glob_takes_no_macro_that_has_no_path() {
    let macros = r#"
macro_rules! hidden { () => {}; }
#[macro_export]
macro_rules! shown { () => {}; }
"#;
    for edition in ["2018", "2021"] {
        let of_module = format!("pub mod a {{ {macros} pub mod below {{ pub use super::*; }} }}");
        let stored = Stored::library(edition, &of_module);
        let taken = stored.import("super::*");
        assert_eq!(taken, ["module below"], "{edition}");

        let of_root = format!("pub mod a {{ {macros} }} pub mod top {{ pub use crate::*; }}");
        let stored = Stored::library(edition, &of_root);
        let taken = stored.import("crate::*");
        assert!(
            taken.iter().any(|item| item == "macro shown"),
            "{edition}: {taken:?}"
        );
        assert!(
            !taken.iter().any(|item| item == "macro hidden"),
            "{edition}: {taken:?}"
        );
    }
}

#[test]
#[ignore = "lane links"]
fn self_in_a_use_takes_only_what_has_a_path() {
    let source = r#"
pub mod a { pub mod b {} pub fn b() {} pub enum En { V } pub trait Tt {} pub struct St; pub fn lone() {} }
pub mod u1 { use crate::a::b::{self}; }
pub mod u2 { use crate::a::b::{self as cc}; }
pub mod u3 { use crate::a::b as both; }
pub mod u4 { use crate::a::En::{self as en}; }
pub mod u5 { use crate::a::Tt::{self as tt}; }
pub mod u6 { use crate::a::St::{self as st}; }
pub mod u7 { use crate::a::lone::{self as ff}; }
"#;
    for edition in EDITIONS {
        let stored = Stored::library(edition, source);
        assert_eq!(stored.import("b"), ["module b"]);
        assert_eq!(stored.import("cc"), ["module b"]);
        assert_eq!(stored.import("both"), ["function b", "module b"]);
        assert_eq!(stored.import("en"), ["enum En"]);
        assert_eq!(stored.import("tt"), ["trait Tt"]);
        assert_eq!(stored.import("st"), [""; 0]);
        assert_eq!(stored.import("ff"), [""; 0]);
    }
}

#[test]
#[ignore = "lane links"]
fn a_type_parameter_hides_a_module() {
    let source = r#"
pub mod T { pub struct Out; }
pub trait Tr { type Out; }
pub fn hidden<T: Tr>(under: T::Out) {}
pub fn direct(module: T::Out) {}
"#;
    for edition in EDITIONS {
        let stored = Stored::library(edition, source);
        assert_eq!(stored.param("under", "T::Out"), [""; 0]);
        assert_eq!(stored.param("module", "T::Out"), ["struct Out"]);
    }
}

#[test]
#[ignore = "lane links"]
fn a_trait_object_without_dyn() {
    let source = "pub trait Tr {}\npub fn bare(boxed: Box<Tr>) {}\n";
    for edition in ["2015", "2018"] {
        let stored = Stored::library(edition, source);
        assert_eq!(stored.param("boxed", "Tr"), ["trait Tr"], "{edition}");
    }
}

#[test]
#[ignore = "lane links"]
fn self_is_what_the_impl_is_for() {
    let source = r#"
pub enum D { One }
pub trait Dims { fn dims(own: Self) -> u8; }
impl<D> Dims for D { fn dims(any: Self) -> u8 { 0 } }
pub mod other { pub enum D { Two } impl D { pub fn plain(this: Self) {} } }
pub struct Node { pub next: Option<Box<Self>> }
"#;
    for edition in EDITIONS {
        let stored = Stored::library(edition, source);
        assert_eq!(stored.param("any", "Self"), ["generic_type D"]);
        assert_eq!(stored.param("this", "Self"), ["enum D"]);
        let next = to_uuid(&stored.named("field", "next")["type_id"]).expect("an ID");
        let own = stored.inside(next, "Self");
        assert_eq!(own.len(), 1);
        assert_eq!(stored.links(own[0]), ["struct Node"]);
    }
}

#[test]
#[ignore = "lane links"]
fn an_own_struct_wins_over_a_primitive() {
    let source = "pub struct f16(pub u8);\npub fn half(own: f16) {}\npub mod user { use crate::f16; pub fn far(taken: f16) {} }\n";
    for edition in EDITIONS {
        let stored = Stored::library(edition, source);
        assert_eq!(stored.param("own", "f16"), ["struct f16"]);
        assert_eq!(stored.param("taken", "f16"), ["struct f16"]);
    }
}

// ---- macros ----

const LAMP: [(&str, &str); 2] = [
    (
        "../lamp/Cargo.toml",
        "[package]\nname = \"lamp\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    ),
    (
        "../lamp/src/lib.rs",
        r#"
pub struct Bulb;
pub trait Glow {}
#[macro_export]
macro_rules! lamp { ($n:ident) => { pub struct $n(pub $crate::Bulb); impl $crate::Glow for $n {} }; }
"#,
    ),
];
const NEEDS_LAMP: &str = "[dependencies]\nlamp = { path = \"../lamp\" }\n";

#[test]
#[ignore = "lane review"]
fn a_macro_with_the_name_of_its_crate() {
    let source = r#"
pub mod by_path { lamp::lamp! { ByPath } }
pub mod by_name { use lamp::lamp as other; other! { ByName } }
pub mod by_use { use lamp::lamp; lamp! { ByUse } }
"#;
    for edition in ["2018", "2021"] {
        let files = [LAMP[0], LAMP[1], ("src/lib.rs", source)];
        let stored = Stored::package(edition, NEEDS_LAMP, &files);
        for name in ["ByPath", "ByName", "ByUse"] {
            assert!(stored.find("struct", name).is_some(), "{edition}: {name}");
        }
    }
}

#[test]
#[ignore = "lane review"]
fn dollar_crate_of_a_dependency_is_not_this_package() {
    let source = "pub struct Bulb;\npub trait Glow { fn needed(); }\nlamp::lamp! { Desk }\n";
    let files = [LAMP[0], LAMP[1], ("src/lib.rs", source)];
    let stored = Stored::package("2021", NEEDS_LAMP, &files);
    let desk = &stored.named("struct", "Desk")["id"];
    let mut fields = stored.0.of("field").iter();
    let field = fields
        .find(|row| &row["owner_id"] == desk)
        .expect("a field");
    let kind = stored.links(to_uuid(&field["type_id"]).expect("an ID"));
    assert_eq!(kind, [""; 0], "`Bulb` is an item of `lamp`");
    let shine = &stored.0.of("impl")[0]["trait_type"];
    assert_eq!(stored.links(to_uuid(shine).expect("a trait")), [""; 0]);
}

#[test]
#[ignore = "lane review"]
fn dollar_crate_in_a_test_is_the_library() {
    let library = r#"
pub struct OnlyLib;
#[macro_export]
macro_rules! make { ($n:ident) => { pub struct $n(pub $crate::OnlyLib); }; }
"#;
    let test = "own::make! { InTest }\nfn main() {}\n";
    let files = [("src/lib.rs", library), ("tests/it.rs", test)];
    let stored = Stored::package("2021", "", &files);
    let made = &stored.named("struct", "InTest")["id"];
    let mut fields = stored.0.of("field").iter();
    let field = fields
        .find(|row| &row["owner_id"] == made)
        .expect("a field");
    let kind = stored.links(to_uuid(&field["type_id"]).expect("an ID"));
    assert_eq!(kind, ["struct OnlyLib"]);
}

#[test]
fn a_call_that_no_rule_fits_is_a_gap() {
    let source = r#"
macro_rules! two { ($a:ident, $b:ident) => { pub struct $a; pub struct $b; }; }
two! { Fine, Good }
two! { Broken }
pub struct After;
"#;
    for edition in EDITIONS {
        let stored = Stored::library(edition, source);
        for name in ["Fine", "Good", "After"] {
            assert!(stored.find("struct", name).is_some(), "{edition}: {name}");
        }
        assert!(stored.find("struct", "Broken").is_none());
        assert_eq!(stored.0.of("macro_gap").len(), 1, "{edition}");
    }
}

// ---- derives ----

#[test]
#[ignore = "lane derives"]
fn a_derive_makes_its_impl() {
    for edition in EDITIONS {
        let stored = Stored::library(
            edition,
            "#[derive(Clone)]\npub struct Bulb { pub watt: u8 }\n",
        );
        let impls = stored.0.of("impl");
        assert_eq!(impls.len(), 1, "{edition}");
        let kind = to_uuid(&impls[0]["self_type"]).expect("an ID");
        assert_eq!(stored.links(kind), ["struct Bulb"]);
        assert!(stored.find("method", "clone").is_some());
    }
}
