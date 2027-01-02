//! What every table holds after a small package has been parsed and stored.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use cozo::DataValue;
use ploke_db::{
    Database, TypeContextOptions, TypeContextRelation, TypeContextSeed, TypeUseRole, to_uuid,
};
use ploke_transform::schema::data_format::{DATA_FORMAT_TABLE, FINGERPRINT};
use syn_parser_fixtures::variants;
use syn_parser_fixtures::variants::assert_seen;
use uuid::Uuid;

pub type Row = BTreeMap<String, DataValue>;

/// `~const `, or nothing.
fn tilde_const(row: &Row) -> &'static str {
    match row["is_tilde_const"].get_bool().unwrap() {
        true => "~const ",
        false => "",
    }
}

/// `for<'a> `, or nothing.
fn for_names(row: &Row) -> String {
    let names = row["for_lifetimes"].get_slice().unwrap().iter();
    let names: Vec<_> = names.map(|name| format!("'{}", text(name))).collect();
    match names.is_empty() {
        true => String::new(),
        false => format!("for<{}> ", names.join(", ")),
    }
}

/// The current rows of every table, by column.
pub struct Tables(BTreeMap<String, Vec<Row>>);

impl Tables {
    pub fn read(db: &Database) -> Self {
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
            let mut columns: Vec<_> = columns.collect();
            let all = columns.len();
            columns.retain(|name| *name != "at");
            let now = if columns.len() < all { "@ 'NOW'" } else { "" };
            let list = columns.join(", ");
            let script = format!("?[{list}] := *{table} {{ {list} {now} }}");
            let found = db.raw_query(&script).expect("rows").rows.into_iter();
            let names = || columns.iter().map(|name| name.to_string());
            let rows = found.map(|row| names().zip(row).collect()).collect();
            tables.insert(table, rows);
        }
        Self(tables)
    }

    pub fn all(&self) -> &BTreeMap<String, Vec<Row>> {
        &self.0
    }

    pub fn of(&self, table: &str) -> &[Row] {
        &self.0[table]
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
        if let Some(call) = self.with("macro_call", "id", item).next() {
            return self.file_of(to_uuid(&call["owner_id"]).unwrap());
        }
        let above = [
            "Contains",
            "InitializerItem",
            "ImplAssociatedItem",
            "TraitAssociatedItem",
        ];
        let mut edges = self.with("syntax_edge", "target_id", item);
        let edge = edges.find(|edge| above.contains(&text(&edge["relation_kind"]).as_str()));
        let edge = edge.unwrap_or_else(|| panic!("nothing contains {item}"));
        self.file_of(to_uuid(&edge["source_id"]).unwrap())
    }

    /// What an ID stands for: a type as written, or an item as its name and line. `NOWHERE` if no table has it.
    fn label(&self, id: Uuid) -> String {
        for (table, rows) in &self.0 {
            let key = if is_type(table) { "type_id" } else { "id" };
            if table == "crate_ids" || !rows.first().is_some_and(|row| row.contains_key(key)) {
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
                    // What a call made has the line of the call.
                    let call = row["span"].get_slice().is_none().then(|| {
                        let made = self.with("item_of_call", "item_id", id).next().unwrap();
                        let call = to_uuid(&made["call_id"]).unwrap();
                        self.with("macro_call", "id", call).next().unwrap()
                    });
                    let span = &call.unwrap_or(row)["span"];
                    let start = span.get_slice().unwrap()[0].get_int().unwrap() as usize;
                    let line = source[..start].matches('\n').count() + 1;
                    let name = row.get("name").or(row.get("path"));
                    let name = name.map_or("impl".to_string(), text);
                    let stem = Path::new(&file).file_stem().unwrap().to_string_lossy();
                    format!("{name}@{stem}:{line}")
                }
            };
        }
        "NOWHERE".to_string()
    }

    /// The generic arguments of one segment of a path, as written.
    fn arguments(&self, id: Uuid, segment: usize) -> String {
        let rows = self.with("type_argument", "type_id", id);
        let mut rows: Vec<_> = rows
            .filter(|row| row["segment"] == DataValue::from(segment as i64))
            .collect();
        rows.sort_by_key(|row| row["position"].get_int());
        let mut inputs = Vec::new();
        let mut output = String::new();
        let mut is_fn = false;
        for row in rows {
            let mut parts = self.with("type_contains", "parent_type_id", id);
            let child = parts.find(|part| {
                part["position"] == row["position"] && !text(&part["kind"]).starts_with("Qualified")
            });
            let child = child.map(|part| self.show(&part["child_type_id"]));
            let child = || child.clone().unwrap_or("NOWHERE".to_string());
            let name = || text(&row["name"]) + row["own_args"].get_str().unwrap_or_default();
            match text(&row["kind"]).as_str() {
                "Lifetime" => inputs.push(format!("'{}", name())),
                "Type" => inputs.push(child()),
                "Const" => inputs.push(text(&row["value"])),
                "AssocType" => inputs.push(format!("{} = {}", name(), child())),
                "AssocConst" => inputs.push(format!("{} = {}", name(), text(&row["value"]))),
                "AssocBounds" => inputs.push(format!("{}: {}", name(), child())),
                "FunctionParam" => {
                    is_fn = true;
                    inputs.push(child());
                }
                "FunctionReturn" => {
                    is_fn = true;
                    output = format!(" -> {}", child());
                }
                kind => panic!("unknown kind of argument `{kind}`"),
            }
        }
        match inputs.join(", ") {
            inputs if is_fn => format!("({inputs}){output}"),
            inputs if inputs.is_empty() => inputs,
            inputs => format!("<{inputs}>"),
        }
    }

    /// The bounds of a `dyn` or `impl` type, as written.
    fn bounds(&self, row: &Row, id: Uuid) -> String {
        let bounds = self.with("type_contains", "parent_type_id", id);
        let mut bounds: Vec<_> = bounds.collect();
        bounds.sort_by_key(|bound| bound["position"].get_int());
        let bounds = bounds.into_iter().map(|bound| {
            let mark = match text(&bound["polarity"]).as_str() {
                "Positive" => "",
                "Maybe" => "?",
                other => panic!("unknown polarity `{other}`"),
            };
            format!(
                "{}{mark}{}{}",
                tilde_const(bound),
                for_names(bound),
                self.show(&bound["child_type_id"])
            )
        });
        let lifetimes = row["lifetimes"].get_slice().unwrap().iter();
        let lifetimes = lifetimes.map(|name| format!("'{}", text(name)));
        let captures = row.get("captures").and_then(DataValue::get_slice);
        let captures = captures.map(|names| {
            let names: Vec<_> = names.iter().map(text).collect();
            format!("use<{}>", names.join(", "))
        });
        let all: Vec<_> = bounds.chain(lifetimes).chain(captures).collect();
        all.join(" + ")
    }

    fn type_text(&self, table: &str, row: &Row, id: Uuid) -> String {
        let list = |column: &str, separator: &str| {
            let ids = row[column].get_slice().unwrap().iter();
            ids.map(|id| self.show(id))
                .collect::<Vec<_>>()
                .join(separator)
        };
        let one = |kind: &str| {
            let mut parts = self.with("type_contains", "parent_type_id", id);
            let part = parts.find(|part| text(&part["kind"]) == kind)?;
            Some(self.show(&part["child_type_id"]))
        };
        let path = || {
            let path = row["path"]
                .get_slice()
                .unwrap()
                .iter()
                .enumerate()
                .map(|(segment, name)| format!("{}{}", text(name), self.arguments(id, segment)))
                .collect::<Vec<_>>();
            {
                let of_self = one("QualifiedSelf");
                let of_trait =
                    one("QualifiedTrait").map_or(String::new(), |name| format!(" as {name}"));
                let qualifier = of_self.map(|name| format!("<{name}{of_trait}>::"));
                format!("{}{}", qualifier.unwrap_or_default(), path.join("::"))
            }
        };
        let all_parts = |kind: &str| {
            let parts = self.with("type_contains", "parent_type_id", id);
            let parts = parts.filter(|part| text(&part["kind"]) == kind);
            let parts: BTreeMap<_, _> = parts
                .map(|part| {
                    (
                        part["position"].get_int(),
                        self.show(&part["child_type_id"]),
                    )
                })
                .collect();
            parts.into_values().collect::<Vec<_>>()
        };
        let parts = |kind: &str| all_parts(kind).join(", ");
        let mutable = |other: &'static str| match row["is_mutable"].get_bool().unwrap() {
            true => "mut ",
            false => other,
        };
        match table {
            "named_type" | "trait_ref_type" => path(),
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
                let names = for_names(row);
                let abi = row["abi"].get_str().map(|name| format!("{name:?}"));
                let abi = abi.unwrap_or_default();
                let words = [word("is_unsafe"), word("is_extern"), &abi, "fn"];
                let words: Vec<_> = words.into_iter().filter(|word| !word.is_empty()).collect();
                let words = words.join(" ");
                let name = |name: &DataValue| match name {
                    DataValue::Null => String::new(),
                    name => format!("{}: ", text(name)),
                };
                let mut params = all_parts("FunctionParam");
                let given = row["param_names"].get_slice().unwrap();
                for (param, given) in params.iter_mut().zip(given) {
                    *param = name(given) + param.as_str();
                }
                if row["is_variadic"].get_bool().unwrap() {
                    params.push(name(&row["variadic_name"]) + "...");
                }
                let (params, output) = (params.join(", "), parts("FunctionReturn"));
                format!("{names}{words}({params}) {output}")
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
                format!("{word}{}", self.bounds(row, id))
            }
            "impl_trait_type" => format!("impl {}", self.bounds(row, id)),
            "paren_type" => format!("({})", self.show(&row["inner_type"])),
            "macro_type" => {
                let [open, close] = match text(&row["brackets"]).as_str() {
                    "Paren" => ["(", ")"],
                    "Brace" => ["{", "}"],
                    "Bracket" => ["[", "]"],
                    other => panic!("unknown brackets `{other}`"),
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

/// Each row as a line of text. Hashes are only checked to be there.
fn lines(tables: &Tables) -> Vec<String> {
    let mut lines = Vec::new();
    let owned = tables.0["crate_ids"].iter();
    let owned = owned.flat_map(|row| row["ids"].get_slice().unwrap());
    let owned: BTreeSet<_> = owned.map(|id| to_uuid(id).unwrap()).collect();
    for (table, rows) in &tables.0 {
        if table == "crate_ids" || is_type(table) {
            continue;
        }
        for row in rows {
            let mut line = format!("{table}:");
            for (column, value) in row {
                if [DataValue::Null, DataValue::List(vec![])].contains(value) {
                    continue;
                }
                // A use of a type is found by its owner, which is listed
                let is_use = table == "type_use" && column == "id";
                if let DataValue::Uuid(id) = value
                    && !column.ends_with("hash")
                    && !is_use
                {
                    assert!(
                        owned.contains(&id.0),
                        "`{table}.{column}`: {} has no crate",
                        id.0
                    );
                }
                let shown = match column.as_str() {
                    "tracking_hash" | "file_hash" | "inputs_hash" | "macro_hash" => {
                        "some".to_string()
                    }
                    "span" => ends(&tables.file_of(to_uuid(&row["id"]).unwrap()), value),
                    _ => tables.show(value),
                };
                line += &format!(" {column}={shown}");
            }
            lines.push(line);
        }
    }
    lines
}

fn stored(root: &Path) -> Database {
    let mut output = syn_parser::try_run_phases_and_merge(root).expect("parsed");
    let trees = output.extract_module_trees();
    let db = Database::init_with_schema().expect("database");
    let graph = output.extract_merged_graph().expect("a graph");
    db.store_crate(graph, &trees).expect("stored");
    db
}

/// The expected rows were checked by hand against the source of `fixture_lamps`. If a change to the parser or the schema
/// changes them, check the new ones in the same way.
#[test]
fn every_row_of_a_package() {
    // A build in the folder of the fixture would change the rows.
    let folder = copied_lamps();
    let db = stored(folder.path());

    let root = folder.path().to_str().expect("path");
    let mut extra: Vec<_> = lines(&Tables::read(&db))
        .into_iter()
        .map(|line| line.replace(root, "ROOT"))
        .collect();
    let mut missing = Vec::new();
    // `level` has no row, since this name is local. `price(1)` is a gap: it runs what the caller hands over.
    let of_code = match cfg!(feature = "body_uses") {
        true => include_str!("source_to_rows_body_uses.txt"),
        false => "",
    };
    let expected = include_str!("source_to_rows.txt").lines();
    // One by one, so that a row stored twice is noticed.
    for line in expected.chain(of_code.lines()) {
        // After `//`: the finding, if the parser or the schema gives a wrong or incomplete value.
        let line = line.split("  // ").next().unwrap_or(line);
        match extra.iter().position(|found| found == line) {
            Some(place) => drop(extra.swap_remove(place)),
            None => missing.push(line),
        }
    }
    extra.sort();
    let (missing, extra) = (missing.join("\n  "), extra.join("\n  "));
    assert!(
        missing.is_empty() && extra.is_empty(),
        "missing:\n  {missing}\nnot expected:\n  {extra}"
    );
}

#[test]
fn every_doc_comment_is_stored() {
    let root = ploke_common::fixtures_crates_dir().join("fixture_lamps");
    let db = stored(&root);
    let stored = lines(&Tables::read(&db)).join("\n");
    let mut lost = Vec::new();
    for file in ["src/lib.rs", "src/shapes.rs", "src/odd/place.rs"] {
        let source = std::fs::read_to_string(root.join(file)).expect("source");
        let comments = source.split("/// ").skip(1);
        let comments = comments.map(|after| after.lines().next().expect("a line").to_string());
        lost.extend(comments.filter(|text| !stored.contains(&format!("docstring=\"{text}"))));
    }
    assert!(lost.is_empty(), "in no table: {lost:?}");
}

variants!(role: TypeUseRole {
    FunctionReturn,
    FunctionParam,
    MethodReturn,
    MethodParam,
    FieldType,
    TypeAliasTarget,
    ImplSelf,
    ImplTrait,
    TraitSuper,
    AssociatedTypeBound,
    ConstType,
    StaticType,
    GenericBound,
    GenericParamBound,
    GenericParamDefault,
    ConstParamType,
    WherePredicateSubject,
    WherePredicateBound,
    WhereGenericParamBound,
});

#[test]
fn every_role_of_a_type() {
    let _names: fn(&TypeUseRole) -> &str = role::name;
    let rows = include_str!("source_to_rows.txt");
    let names = role::LISTED.iter().map(|(name, _)| *name);
    assert_seen(
        role::LISTED,
        names.filter(|name| rows.contains(&format!("role=\"{name}\""))),
    );
}

fn stored_source(edition: &str, source: &str) -> Database {
    let dir = tempfile::tempdir().expect("temporary folder");
    std::fs::create_dir(dir.path().join("src")).expect("folder");
    let manifest =
        format!("[package]\nname = \"lit\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
    std::fs::write(dir.path().join("src/lib.rs"), source).expect("source");
    stored(dir.path())
}

/// Every use of a type outside of generic parameters: its role, `?` or not, and the type.
fn uses(db: &Database) -> Vec<String> {
    let tables = Tables::read(db);
    let uses = tables.of("type_use").iter();
    let mut uses: Vec<_> = uses
        .filter(|row| !text(&row["role"]).contains("GenericParam"))
        .map(|row| {
            let mark = row["polarity"].get_str().unwrap_or("-");
            let ty = tables.show(&row["root_type_id"]);
            let front = format!("{}{}", tilde_const(row), for_names(row));
            format!("{} {mark} {front}{ty}", text(&row["role"]))
        })
        .collect();
    uses.sort();
    uses
}

#[test]
fn what_is_written_around_a_bound_is_stored() {
    let source = "
pub trait Lit {}
pub unsafe fn f<'a, T: ?Sized, F: for<'x> Fn(&'x u8)>(
    _: Box<dyn Lit + 'a>,
    _: unsafe extern \"C\" fn(u8, ...),
    _: for<'y> fn(&'y u8),
    _: Box<dyn for<'w> Fn(&'w T)>,
) -> impl Lit + use<'a, T, F> where for<'z> &'z T: Lit { todo!() }
";
    let uses = uses(&stored_source("2021", source));
    let expected = [
        "FunctionParam - Box<dyn Lit + 'a>",
        "FunctionParam - Box<dyn for<'w> Fn(&'w T)>",
        "FunctionParam - for<'y> fn(&'y u8)",
        "FunctionParam - unsafe extern \"C\" fn(u8, ...)",
        "FunctionReturn - impl Lit + use<'a, T, F>",
        "GenericBound Maybe Sized",
        "GenericBound Positive for<'x> Fn(&'x u8)",
        "WherePredicateBound Positive Lit",
        "WherePredicateSubject - for<'z> &'z T",
    ];
    assert_eq!(uses, expected);
}

/// Names and brackets are stored in every edition.
#[test]
fn small_words_in_types_are_stored() {
    let source = "
pub fn pointers(_: fn(a: u8, u8, _: u8), _: unsafe extern \"C\" fn(u8, rest: ...), _: fn(u8)) {}
pub fn macros(_: m!(a), _: m![a], _: m!{a}) {}
pub const fn bounds<T: Lit + ?Sized, U>(_: &T) where U: Copy + for<'x> Of<'x> {}
";
    let expected = [
        "FunctionParam - &T",
        "FunctionParam - fn(a: u8, u8, _: u8)",
        "FunctionParam - fn(u8)",
        "FunctionParam - m![a]",
        "FunctionParam - m!(a)",
        "FunctionParam - m!{a}",
        "FunctionParam - unsafe extern \"C\" fn(u8, rest: ...)",
        "GenericBound Maybe Sized",
        "GenericBound Positive Lit",
        "WherePredicateBound Positive Copy",
        "WherePredicateBound Positive for<'x> Of<'x>",
        "WherePredicateSubject - U",
    ];
    for edition in ["2015", "2021"] {
        let uses = uses(&stored_source(edition, source));
        let mut expected = expected.to_vec();
        expected.sort();
        assert_eq!(uses, expected, "{edition}");
    }
}

#[test]
fn a_negative_impl_is_not_an_impl_of_the_trait() {
    let source = "
pub trait Lit {}
pub struct Torch;
pub struct Stone;
impl Lit for Torch {}
impl !Lit for Stone {}
";
    let db = stored_source("2021", source);
    let tables = Tables::read(&db);
    let id = to_uuid(&tables.of("trait")[0]["id"]).expect("the trait");
    let seed = TypeContextSeed::Target(id);
    let found = db.expand_type_context(seed, TypeContextOptions::default());
    let found = found.expect("the query runs").into_iter();
    let impls = found.filter(|found| found.relation == TypeContextRelation::ImplOfTrait);
    let types: Vec<_> = impls
        .map(|found| {
            let row = tables
                .with("impl", "id", found.node_id)
                .next()
                .expect("a row");
            tables.show(&row["self_type"])
        })
        .collect();
    assert_eq!(types, ["Torch"]);
}

#[test]
fn lifetime_bounds_of_items_are_stored() {
    let source = "
pub trait Lit<'a>: 'static + Copy { type Beam: Clone + 'a; }
pub fn f<'a, 'b, T: 'a + Copy, U>(_: &'a T, _: &'b U) where 'a: 'b + 'static, T: Copy, U: 'b {}
";
    for edition in ["2015", "2021"] {
        let tables = Tables::read(&stored_source(edition, source));
        let rows = tables.of("lifetime_bound").iter();
        let mut rows: Vec<_> = rows
            .map(|row| {
                let owner = to_uuid(&row["owner_id"]).expect("an ID");
                let mut owners = ["trait", "function", "assoc_type"]
                    .into_iter()
                    .flat_map(|table| tables.with(table, "id", owner));
                let owner = text(&owners.next().expect("the owner")["name"]);
                let subject = row["subject"].get_str().unwrap_or("-");
                let (kind, lifetime) = (text(&row["kind"]), text(&row["lifetime"]));
                let place = format!("{}.{}", row["index"], row["position"]);
                format!("{owner} {kind} {place} {subject}: '{lifetime}")
            })
            .collect();
        rows.sort();
        let expected = [
            "Beam AssocType 0.0 -: 'a",
            "Lit TraitSuper 0.0 -: 'static",
            "f GenericParam 2.0 -: 'a",
            "f WhereLifetime 0.0 a: 'b",
            "f WhereLifetime 0.1 a: 'static",
            "f WhereType 2.0 -: 'b",
        ];
        assert_eq!(rows, expected, "edition {edition}");
        // The subject of a predicate that has only a lifetime, under the same number.
        let subjects = tables.of("type_use_where_subject_slot").iter();
        let mut places: Vec<_> = subjects
            .map(|row| row["predicate_index"].get_int())
            .collect();
        places.sort();
        assert_eq!(places, [Some(1), Some(2)], "edition {edition}");
    }
}

#[test]
fn docs_and_attributes_of_impls_and_imports_are_stored() {
    let source = "
/// Of std.
#[macro_use]
pub extern crate std as base;
/// Two at once.
#[allow(unused)]
use std::{fmt, io};
pub struct Lamp;
/// How it shines.
#[allow(dead_code)]
impl Lamp {}
";
    for edition in ["2015", "2021"] {
        let tables = Tables::read(&stored_source(edition, source));
        let docs = |table: &str| {
            let rows = tables.of(table).iter().map(|row| {
                let id = to_uuid(&row["id"]).expect("an ID");
                let attributes = tables.with("attribute", "owner_id", id);
                let attributes: Vec<_> = attributes.map(|row| text(&row["name"])).collect();
                let kind = row.get("vis_kind").map_or(String::new(), text);
                format!(
                    "{kind} {} {}",
                    text(&row["docstring"]),
                    attributes.join(" ")
                )
            });
            let mut rows: Vec<_> = rows.collect();
            rows.sort();
            rows
        };
        let imports = [
            "inherited Two at once. allow",
            "inherited Two at once. allow",
            "public Of std. macro_use",
        ];
        assert_eq!(docs("import"), imports, "edition {edition}");
        assert_eq!(docs("impl"), [" How it shines. allow"], "edition {edition}");
    }
}

/// `fixture_lamps` in a folder of its own.
fn copied_lamps() -> tempfile::TempDir {
    let from = ploke_common::fixtures_crates_dir().join("fixture_lamps");
    let to = tempfile::tempdir().expect("temporary folder");
    std::fs::create_dir_all(to.path().join("src/odd")).expect("folders");
    for file in [
        "Cargo.toml",
        "src/lib.rs",
        "src/shapes.rs",
        "src/odd/place.rs",
    ] {
        std::fs::copy(from.join(file), to.path().join(file)).expect("a copy");
    }
    to
}

/// Items that calls make or repeat, and calls that could not be expanded. Nothing was built, so the code of derives is not
/// known.
const CALLS: &str = "
macro_rules! lamp { ($name:ident) => { pub fn $name() {} }; }
macro_rules! lamps { ($($name:ident)*) => { $( lamp!($name); )* }; }
macro_rules! as_is { ($($item:item)*) => { $($item)* }; }
lamps!(floor wall);
as_is! { pub struct Written; }
absent!(desk);
pub fn sit(_: Desk) {}
#[derive(Clone)] pub struct Rug;
pub fn hang() { struct Hook; impl Hook { fn hold() {} } }
";

/// Two packages: a feature that only the build turns on, names of the one in the other, with and without a link, and a file
/// that no build has beside a module of the same name, and `$crate` in what a macro of the one makes in the other. They were built with the rustc whose derives are known.
fn stored_members(root: &Path) -> Database {
    use super::links_between_packages::{index, write};

    let head = |name: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n")
    };
    let shared = "[workspace]\nresolver = \"2\"\nmembers = [\"far\", \"near\"]\n";
    write(root, "Cargo.toml", shared);
    let far = head("far") + "[features]\nloud = []\n";
    write(root, "far/Cargo.toml", &far);
    let far = "pub struct Lamp;\nimpl Lamp { pub fn glow(&self) {} }\npub fn light() -> Lamp { Lamp }\n\
               absent!(desk);\npub struct Cord<'a, 'b: 'a>(pub &'a u8, pub &'b u8, pub absent!());\n\
               pub struct Held<'a, T: 'a>(pub &'a T);\n\
               include!(\"more.in\");\n\
               #[derive(Clone, Debug)] pub struct Shade { height: u8 }\n\
               #[macro_export] macro_rules! lit { () => { pub fn lit(_: $crate::Lamp) { $crate::light(); } } }\n";
    let built = r#"{"outputs":{"1":{"stdout":"rustc 1.101.0 (4fe83d837 2026-12-22)\n"}}}"#;
    write(root, "target/.rustc_info.json", built);
    write(root, "far/src/lib.rs", far);
    write(root, "far/src/more.in", "pub fn included() {}\n");
    let near = "[dependencies]\nfar = { path = \"../far\", features = [\"loud\"] }\n";
    write(root, "near/Cargo.toml", &(head("near") + near));
    let near = "use far::{Lamp, Missing};\npub fn on(_: Lamp, _: Missing, _: Nowhere) { far::light(); far::dark(); }\n\
                mod os;\npub mod all { pub mod os { pub fn go() {} } }\npub use all::*;\npub use os::go;\nfar::lit! {}\n";
    write(root, "near/src/lib.rs", near);
    write(root, "near/src/os.rs", "#![cfg(windows)]\npub fn go() {}\n");
    index(root)
}

/// The tables that have no row in the packages of [`fingerprint`]. It has their columns only, so a change of what a row in
/// them means is not noticed.
const WITHOUT_ROWS: &[&str] = &[
    "bm25_doc_meta",
    "build_script",
    "compilation_unit",
    "compilation_unit_enabled_edge",
    "compilation_unit_enabled_file",
    "compilation_unit_enabled_node",
    "compilation_unit_meta",
    "inferred_type",
    "unread_item",
];

/// Of the columns of every table, and of every value in every row, IDs and hashes too. Left out are
/// `inputs_hash`, which covers the folder, and an old one only makes ploke parse the crate again, and the ID of a workspace,
/// which comes from its folder.
fn fingerprint() -> String {
    let (lamps, members) = (copied_lamps(), tempfile::tempdir().expect("a folder"));
    let samples = [
        (stored(lamps.path()), lamps.path()),
        (stored_source("2021", CALLS), Path::new("")),
        (stored_members(members.path()), members.path()),
    ];
    let mut text = String::new();
    let mut without_rows: BTreeSet<String> = Tables::read(&samples[0].0).0.into_keys().collect();
    for table in &without_rows {
        let columns = samples[0].0.raw_query(&format!("::columns {table}"));
        text += &format!("{table} {:?}\n", columns.expect("columns").rows);
    }
    for (db, folder) in samples {
        let mut tables = Tables::read(&db).0;
        let crates = tables.get_mut("crate_context").expect("the crate");
        let own = crates[0]["root_path"]
            .get_str()
            .expect("a path")
            .to_string();
        let folder = match folder.to_str() {
            Some("") | None => own,
            Some(folder) => folder.to_string(),
        };
        for row in crates {
            row.remove("inputs_hash").expect("the hash of the files");
        }
        for row in tables.get_mut("workspace_metadata").expect("a table") {
            row.retain(|column, _| column != "id" && column != "namespace");
        }
        tables.retain(|_, rows| !rows.is_empty());
        without_rows.retain(|table| !tables.contains_key(table));
        let tables = tables.into_iter();
        let sorted = tables.map(|(table, rows)| (table, BTreeSet::from_iter(rows)));
        let rows = format!("{:?}", sorted.collect::<Vec<_>>());
        text += &rows.replace(&folder, "ROOT");
    }
    assert!(without_rows.iter().eq(WITHOUT_ROWS), "{without_rows:?}");
    Uuid::new_v5(&Uuid::NAMESPACE_OID, text.as_bytes()).to_string()
}

/// Saved databases of another format are refused. The rows of a table can change their meaning while its columns
/// stay, and then only the number of the format tells.
// Without `body_uses`, code has no rows, and `every_row_of_a_package` shows that the others are the same.
#[cfg(feature = "body_uses")]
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
        "The same source gives other rows or columns than before. In `FORMATS` (ploke-transform/src/schema/data_format.rs):
- If only the source of this test changed, put \"{found}\" in the place of the last line.
- Otherwise add \"{found}\" as a new line. Saved databases are then refused until their code is indexed again. \
Make the test databases again (docs/testing/BACKUP_DB_FIXTURES.md), and raise `STARTING_DB_CACHE_VERSION` in ploke-eval."
    );
}
