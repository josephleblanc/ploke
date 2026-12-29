//! What every table holds after a small package has been parsed and stored.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use cozo::DataValue;
use ploke_db::{Database, to_uuid};
use ploke_transform::schema::data_format::{DATA_FORMAT_TABLE, FINGERPRINT};
use uuid::Uuid;

const MANIFEST: &str = "[package]\nname = \"lamps\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
const LIB: &str = r#"//! Lamps for sale.
/// Outlines.
pub mod shapes;
#[path = "odd/place.rs"]
mod placed;
pub(crate) use shapes::Shape as Form;
use shapes::*;

/// Gives light.
#[derive(Clone, Debug)]
#[cfg(not(feature = "dim"))]
pub struct Lamp<'a, 'b: 'a, T: Clone + Send = u8, const N: usize = 2> {
    /// Its name.
    pub name: &'a str,
    parts: [T; N],
    other: Option<&'b mut Lamp<'a, 'b>>,
}
impl<'a, 'b> Lamp<'a, 'b> where 'b: 'a {
    pub const WATTS: u32 = 60;
    /// Lights up.
    pub(in crate::shapes) fn glow(&mut self, mut level: u8) -> bool { level += 1; level > 0 }
}
#[doc = "Lit up, it has a shape."] #[allow(warnings)] impl Form for Lamp<'_, '_> {
    const SIDES: usize = 4;
    type Unit = (u8, u16);
    fn area(&self) -> Self::Unit { (0, 0) }
}
pub(super) enum Mode { Off = 3, Dim(u8), Bright { level: u16 } }
pub union Bits { whole: u32, half: [u16; 2] }
/// Many lamps.
pub type Lamps<'a> = Vec<Lamp<'a, 'a>>;
/// How many.
pub const COUNT: usize = 1 + 1;
static mut TOTAL: *const u8 = std::ptr::null();
/// Makes one.
#[macro_export]
macro_rules! lamp { () => {}; }
/// Sells them.
#[inline(always)]
pub fn sell<F: Fn(u8) -> u8>(price: F, _: &dyn Form<Unit = u8, SIDES = 1>) -> impl Iterator<Item = u8> + use<F> where for<'x> F: 'static + Send { std::iter::once(price(1)) }
const _: () = { fn hidden() -> ! { loop {} } };
use shapes::inner::{self, Unit as Nothing};
extern crate std as base;
#[cfg(feature = "dim")]
pub struct Gone;
"#;
const SHAPES: &str = r#"/// Has sides.
pub trait Shape: 'static + Sized {
    const SIDES: usize;
    /// Of the area.
    type Unit: Copy;
    fn area(&self) -> Self::Unit;
    #[cfg(not(feature = "dim"))]
    fn double(&self) -> usize { Self::SIDES * 2 }
}
/// Hidden.
pub(crate) mod inner { pub struct Unit; pub struct Pair(pub u8, super::super::Lamp<'static, 'static>); }
"#;
const PLACE: &str = "#[cfg(not(test))]\npub fn found(call: for<'a> unsafe extern \"C\" fn(size: &'a u8, ...), any: *mut [u8], odd: (u8)) {}\n";

type Row = BTreeMap<String, DataValue>;

/// The current rows of every table, by column.
struct Tables(BTreeMap<String, Vec<Row>>);

impl Tables {
    fn read(db: &Database) -> Self {
        let mut tables = BTreeMap::new();
        for table in db.relations_vec().expect("tables") {
            // The number of the format, which follows from the rows of the others.
            if table == DATA_FORMAT_TABLE {
                continue;
            }
            let described = db
                .raw_query(&format!("::columns {table}"))
                .expect("columns");
            let columns = described.rows.iter().map(|row| row[0].get_str().unwrap());
            let columns: Vec<_> = columns.filter(|name| *name != "at").collect();
            let list = columns.join(", ");
            let script = format!("?[{list}] := *{table} {{ {list} @ 'NOW' }}");
            let found = db.raw_query(&script).expect("rows").rows.into_iter();
            let names = || columns.iter().map(|name| name.to_string());
            let rows = found.map(|row| names().zip(row).collect()).collect();
            tables.insert(table, rows);
        }
        Self(tables)
    }

    /// The rows of a table that have this ID in this column.
    fn with<'t>(&'t self, table: &str, column: &'t str, id: Uuid) -> impl Iterator<Item = &'t Row> {
        let rows = self.0[table].iter();
        rows.filter(move |row| to_uuid(&row[column]).is_ok_and(|found| found == id))
    }

    fn file_of(&self, item: Uuid) -> String {
        if let Some(file) = self.with("file_mod", "owner_id", item).next() {
            return text(&file["file_path"]);
        }
        let above = ["Contains", "ImplAssociatedItem", "TraitAssociatedItem"];
        let mut edges = self.with("syntax_edge", "target_id", item);
        let edge = edges.find(|edge| above.contains(&text(&edge["relation_kind"]).as_str()));
        let edge = edge.unwrap_or_else(|| panic!("nothing contains {item}"));
        self.file_of(to_uuid(&edge["source_id"]).unwrap())
    }

    /// What an ID stands for: a type as written, or an item as its name and line. `NOWHERE` if no table has it.
    fn label(&self, id: Uuid) -> String {
        for (table, rows) in &self.0 {
            let key = if is_type(table) { "type_id" } else { "id" };
            if table == "id_crate" || !rows.first().is_some_and(|row| row.contains_key(key)) {
                continue;
            }
            let Some(row) = self.with(table, key, id).next() else {
                continue;
            };
            return match table.as_str() {
                "crate_context" => text(&row["name"]),
                "field" | "variant" | "generic_type" | "generic_const" | "generic_lifetime" => {
                    let place = row.get("index").or(row.get("param_index")).unwrap();
                    let name = row["name"]
                        .get_str()
                        .map_or(place.to_string(), str::to_string);
                    format!("{}.{name}", self.show(&row["owner_id"]))
                }
                "type_use" => format!("{} of {}", text(&row["role"]), self.show(&row["owner_id"])),
                _ if key == "type_id" => self.type_text(table, row, id),
                _ => {
                    let file = self.file_of(id);
                    let source = std::fs::read_to_string(&file).unwrap();
                    let start = row["span"].get_slice().unwrap()[0].get_int().unwrap() as usize;
                    let line = source[..start].matches('\n').count() + 1;
                    let name = row.get("name").map_or("impl".to_string(), text);
                    let stem = Path::new(&file).file_stem().unwrap().to_string_lossy();
                    format!("{name}@{stem}:{line}")
                }
            };
        }
        "NOWHERE".to_string()
    }

    fn type_text(&self, table: &str, row: &Row, id: Uuid) -> String {
        let list = |column: &str, separator: &str| {
            let ids = row[column].get_slice().unwrap().iter();
            ids.map(|id| self.show(id))
                .collect::<Vec<_>>()
                .join(separator)
        };
        let parts = |kind: &str| {
            let parts = self.with("type_contains", "parent_type_id", id);
            let parts = parts.filter(|part| text(&part["kind"]) == kind);
            let parts: BTreeMap<_, _> = parts
                .map(|part| (part["place"].clone(), self.show(&part["child_type_id"])))
                .collect();
            parts.into_values().collect::<Vec<_>>().join(", ")
        };
        let binder = || {
            let names = row["binder"].get_slice().unwrap().iter();
            let names: Vec<_> = names.map(|name| format!("'{}", text(name))).collect();
            match names.is_empty() {
                true => String::new(),
                false => format!("for<{}> ", names.join(", ")),
            }
        };
        let mutable = |other: &'static str| match row["is_mutable"].get_bool().unwrap() {
            true => "mut ",
            false => other,
        };
        match table {
            "named_type" => {
                let qualifier = [parts("QualifiedSelf"), parts("QualifiedTrait")];
                let qualifier = match &qualifier.each_ref().map(String::as_str) {
                    ["", _] => String::new(),
                    [own, ""] => format!("<{own}>::"),
                    [own, of] => format!("<{own} as {of}>::"),
                };
                format!("{qualifier}{}", self.path_text(row, id))
            }
            "trait_bound_type" => {
                let sign = |column: &str, sign: &'static str| match row[column].get_bool().unwrap()
                {
                    true => sign,
                    false => "",
                };
                let signs = [sign("is_tilde_const", "~const "), sign("is_maybe", "?")].concat();
                let bound = format!("{signs}{}{}", binder(), self.path_text(row, id));
                match row["is_paren"].get_bool().unwrap() {
                    true => format!("({bound})"),
                    false => bound,
                }
            }
            "reference_type" => {
                let life = row["lifetime"]
                    .get_str()
                    .map_or(String::new(), |name| format!("'{name} "));
                format!(
                    "&{life}{}{}",
                    mutable(""),
                    self.show(&row["references_type"])
                )
            }
            "raw_pointer_type" => format!("*{}{}", mutable("const "), self.show(&row["points_to"])),
            "slice_type" => format!("[{}]", self.show(&row["element_type"])),
            "array_type" => {
                let element = self.show(&row["element_type"]);
                format!("[{element}; {}]", text(&row["length"]))
            }
            "tuple_type" => format!("({})", list("element_types", ", ")),
            "function_type" => {
                let word = |column: &'static str| {
                    if row[column].get_bool().unwrap() {
                        column.trim_start_matches("is_")
                    } else {
                        ""
                    }
                };
                let words = [word("is_unsafe"), word("is_extern")].join(" ");
                let (params, output) =
                    (self.arguments(id, &[]).join(", "), parts("FunctionReturn"));
                format!("{}{words} {} fn({params}) {output}", binder(), row["abi"])
                    .trim()
                    .to_string()
            }
            "never_type" => "!".to_string(),
            "inferred_type" => "_".to_string(),
            "trait_object_type" => {
                let word = if row["dyn_token"].get_bool().unwrap() {
                    "dyn "
                } else {
                    ""
                };
                format!("{word}{}", self.arguments(id, &[]).join(" + "))
            }
            "impl_trait_type" => format!("impl {}", self.arguments(id, &[]).join(" + ")),
            "paren_type" => format!("({})", self.show(&row["inner_type"])),
            "macro_type" => {
                let [open, close] = match text(&row["brackets"]).as_str() {
                    "Paren" => ["(", ")"],
                    "Brace" => ["{", "}"],
                    "Bracket" => ["[", "]"],
                    other => panic!("{other} is not a kind of brackets"),
                };
                format!(
                    "{}!{open}{}{close}",
                    text(&row["name"]),
                    text(&row["tokens"])
                )
            }
            _ => panic!("the text of a `{table}` is not known here"),
        }
    }

    /// The path of a type with its arguments.
    fn path_text(&self, row: &Row, id: Uuid) -> String {
        let names = row["path"].get_slice().unwrap().iter().map(text);
        let segments = names.enumerate().map(|(index, name)| {
            let place = [DataValue::from(index as i64)];
            let kinds = self.with("type_part", "type_id", id);
            let mut kinds = kinds.filter(|part| part["place"].get_slice() == Some(&place));
            let arguments = self.arguments(id, &place);
            let kind = kinds
                .next()
                .map_or("Angle".to_string(), |part| text(&part["kind"]));
            match (kind.as_str(), arguments.is_empty()) {
                ("Paren", _) => {
                    let (output, inputs) = match arguments.split_last() {
                        Some((last, inputs)) if last.starts_with("->") => {
                            (format!(" {last}"), inputs)
                        }
                        _ => (String::new(), &arguments[..]),
                    };
                    format!("{name}({}){output}", inputs.join(", "))
                }
                ("Angle", true) => name,
                ("Angle", false) => format!("{name}<{}>", arguments.join(", ")),
                (other, _) => panic!("{other} is not a kind of brackets"),
            }
        });
        let global = match row["global"].get_bool().unwrap() {
            true => "::",
            false => "",
        };
        format!("{global}{}", segments.collect::<Vec<_>>().join("::"))
    }

    /// The arguments of a segment or of an associated type, or the bounds of a type, by the rows directly below `place`.
    fn arguments(&self, id: Uuid, place: &[DataValue]) -> Vec<String> {
        let mut found = BTreeMap::<DataValue, String>::new();
        let below = |part: &&Row| {
            let at = part["place"].get_slice().unwrap();
            at.split_last().is_some_and(|(_, above)| above == place)
        };
        let children = self.with("type_contains", "parent_type_id", id);
        let in_path = |part: &&Row| {
            let elsewhere = ["QualifiedSelf", "QualifiedTrait", "FunctionReturn"];
            !elsewhere.contains(&text(&part["kind"]).as_str())
        };
        for part in children.filter(in_path).filter(below) {
            let ty = self.show(&part["child_type_id"]);
            let shown = match text(&part["kind"]).as_str() {
                "Argument" | "ParenInput" | "TraitBound" | "FunctionParam" => ty,
                "ParenOutput" => format!("-> {ty}"),
                "AssocType" => format!("= {ty}"),
                other => panic!("the text of `{other}` is not known here"),
            };
            found.insert(part["place"].clone(), shown);
        }
        for part in self.with("type_part", "type_id", id).filter(below) {
            let at = part["place"].clone();
            let shown = match text(&part["kind"]).as_str() {
                "Lifetime" | "LifetimeBound" => format!("'{}", text(&part["name"])),
                "CapturedLifetime" => format!("'{}", text(&part["name"])),
                "CapturedParam" => text(&part["name"]),
                "Captures" => {
                    let captured = self.arguments(id, at.get_slice().unwrap());
                    format!("use<{}>", captured.join(", "))
                }
                "Const" => text(&part["text"]),
                "AssocConst" => format!("{} = {}", text(&part["name"]), text(&part["text"])),
                "AssocType" => format!("{} {}", text(&part["name"]), found[&at]),
                "ParamName" => format!("{}: {}", text(&part["name"]), found[&at]),
                "Variadic" => "...".to_string(),
                other => panic!("the text of `{other}` is not known here"),
            };
            found.insert(at, shown);
        }
        found.into_values().collect()
    }

    fn show(&self, value: &DataValue) -> String {
        match value {
            DataValue::Uuid(id) => self.label(id.0),
            DataValue::List(values) => {
                let values = values.iter().map(|value| self.show(value));
                format!("[{}]", values.collect::<Vec<_>>().join(", "))
            }
            DataValue::Str(text) => format!("{text:?}"),
            other => other.to_string(),
        }
    }
}

/// Whether the rows of a table are types. The text that stands for a type has all their columns.
fn is_type(table: &str) -> bool {
    table.ends_with("_type") && !["assoc_type", "generic_type"].contains(&table)
}

fn text(value: &DataValue) -> String {
    value.get_str().expect("text").to_string()
}

/// The start and the end of the source text of an item.
fn ends(file: &str, span: &DataValue) -> String {
    let source = std::fs::read_to_string(file).unwrap();
    let ends = span
        .get_slice()
        .unwrap()
        .iter()
        .map(|end| end.get_int().unwrap() as usize);
    let ends: Vec<_> = ends.collect();
    let item = &source[ends[0]..ends[1]];
    if item.len() < 30 {
        return format!("{item:?}");
    }
    format!("{:?} to {:?}", &item[..16], &item[item.len() - 8..])
}

/// A value that is stored wrongly (F108): the visibility of `extern crate`.
fn wrong(table: &str, row: &Row, column: &str) -> bool {
    column == "vis_kind" && table == "import" && text(&row["import_kind"]) == "ExternCrate"
}

/// Tables that repeat the rows of another one in another order. `type_graph_queries::reach` compares each pair.
const REORDERED: [&str; 3] = [
    "type_use_by_root",
    "type_contains_by_child",
    "type_relation_by_target",
];

/// Each row as a line of text. Hashes are only checked to be there.
fn lines(tables: &Tables) -> BTreeSet<String> {
    let mut lines = BTreeSet::new();
    let owned = &tables.0["id_crate"];
    let owned: BTreeSet<_> = owned
        .iter()
        .map(|row| to_uuid(&row["id"]).unwrap())
        .collect();
    for (table, rows) in &tables.0 {
        if table == "id_crate" || is_type(table) || REORDERED.contains(&table.as_str()) {
            continue;
        }
        for row in rows {
            let mut line = format!("{table}:");
            for (column, value) in row {
                if [DataValue::Null, DataValue::List(vec![])].contains(value)
                    || wrong(table, row, column)
                {
                    continue;
                }
                // A type use is found by its owner, which has a crate.
                let by_owner = table == "type_use" && column == "id";
                if let DataValue::Uuid(id) = value
                    && !column.ends_with("hash")
                    && !by_owner
                {
                    assert!(
                        owned.contains(&id.0),
                        "`{table}.{column}`: {} has no crate",
                        id.0
                    );
                }
                let shown = match column.as_str() {
                    "tracking_hash" | "file_hash" | "inputs_hash" => "some".to_string(),
                    "span" => ends(&tables.file_of(to_uuid(&row["id"]).unwrap()), value),
                    _ => tables.show(value),
                };
                line += &format!(" {column}={shown}");
            }
            lines.insert(line);
        }
    }
    lines
}

/// The expected rows were checked by hand against the source above. If a change to the parser or the schema
/// changes them, check the new ones in the same way.
#[test]
fn every_row_of_a_package() {
    let (package, db) = stored_package();
    let root = std::fs::canonicalize(package.path()).expect("path");
    let root = root.to_str().expect("path");
    let found = lines(&Tables::read(&db)).into_iter();
    let found: BTreeSet<_> = found.map(|line| line.replace(root, "ROOT")).collect();
    let expected = include_str!("source_to_rows.txt")
        .lines()
        .map(str::to_string);
    let expected: BTreeSet<_> = expected.collect();
    let list = |lines: Vec<&String>| {
        lines
            .iter()
            .map(|line| format!("  {line}\n"))
            .collect::<String>()
    };
    let missing = list(expected.difference(&found).collect());
    let extra = list(found.difference(&expected).collect());
    assert!(
        missing.is_empty() && extra.is_empty(),
        "missing:\n{missing}not expected:\n{extra}"
    );
}

/// Of every value in every row, IDs and hashes too. Only `inputs_hash` is left out: it covers the folder, and an
/// old one only makes ploke parse the crate again.
fn fingerprint() -> String {
    let (package, db) = stored_package();
    let root = std::fs::canonicalize(package.path()).expect("path");
    let mut tables = Tables::read(&db).0;
    for row in tables.get_mut("crate_context").expect("the crate") {
        row.remove("inputs_hash").expect("the hash of the files");
    }
    let tables = tables.into_iter();
    let tables = tables.filter(|(_, rows)| !rows.is_empty());
    let sorted = tables.map(|(table, rows)| (table, BTreeSet::from_iter(rows)));
    let text = format!("{:?}", sorted.collect::<Vec<_>>());
    let text = text.replace(root.to_str().expect("path"), "ROOT");
    Uuid::new_v5(&Uuid::NAMESPACE_OID, text.as_bytes()).to_string()
}

/// Saved databases of another format are refused. The rows of a table can change their meaning while its columns
/// stay, and then only the number of the format tells.
#[test]
fn the_data_format_is_known() {
    let found = fingerprint();
    assert_eq!(
        found,
        fingerprint(),
        "it depends on the folder or on chance"
    );
    assert!(
        found == FINGERPRINT,
        "The same source gives other rows than before. In `FORMATS` (ploke-transform/src/schema/data_format.rs):
- If only the source in this file changed, put \"{found}\" in the place of the last line.
- Otherwise add \"{found}\" as a new line. Saved databases are then refused until their code is indexed again. \
Make the test databases again (docs/testing/BACKUP_DB_FIXTURES.md), and raise `STARTING_DB_CACHE_VERSION` in ploke-eval."
    );
}

/// The package above, parsed and stored.
fn stored_package() -> (tempfile::TempDir, Database) {
    let package = tempfile::tempdir().expect("package");
    let root = std::fs::canonicalize(package.path()).expect("path");
    std::fs::create_dir_all(root.join("src/odd")).expect("folders");
    let files = [
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", LIB),
        ("src/shapes.rs", SHAPES),
        ("src/odd/place.rs", PLACE),
    ];
    for (file, source) in files {
        std::fs::write(root.join(file), source).expect("write");
    }
    let mut output = syn_parser::try_run_phases_and_merge(&root).expect("parsed");
    let trees = output.extract_module_trees();
    let db = Database::init_with_schema().expect("database");
    let graph = output.extract_merged_graph().expect("a graph");
    db.store_crate(graph, &trees).expect("stored");
    (package, db)
}
