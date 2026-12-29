//! Puts a parsed crate in the place of what the database holds of it.
//!
//! The rows of the parse are collected in memory. Comparing them with the stored ones shows which are gone,
//! new or changed, so afterwards the rows of the crate are those a fresh database would have, whatever
//! changed in the source. [`CrateUpdate`] holds the differences until they are written, so that a caller can
//! add rows that must change with them. Everything is written in one transaction.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::OnceLock;

use cozo::{DataValue, Db, MemStorage, NamedRows, Num, ScriptMutability, UuidWrapper};
use itertools::Itertools;
use syn_parser::SkippedTarget;
use uuid::Uuid;

use crate::error::TransformError;
use crate::schema::crate_node::{CrateContextSchema, IdCrateSchema, WorkspaceMetadataSchema};
use crate::schema::meta::Bm25MetaSchema;
use crate::schema::subnode_variants::FileModuleNodeSchema;
use crate::schema::{create_schema_all, list_stored_relations};

/// Tables that hold no rows of a parsed crate: keyword search and the workspace write these.
const OTHER_TABLES: [&str; 2] = [
    Bm25MetaSchema::SCHEMA.relation,
    WorkspaceMetadataSchema::SCHEMA.relation,
];

/// What changed when a crate was stored.
#[derive(Debug, Default)]
pub struct CrateChange {
    /// Rows written or retracted.
    pub rows: usize,
    /// IDs the crate no longer has.
    pub removed: BTreeSet<Uuid>,
    /// Files that were added, changed or removed, by the ID of their module.
    pub files: BTreeMap<Uuid, PathBuf>,
    /// Tests, examples and benches that could not be read. Their items are not stored.
    pub skipped_targets: Vec<SkippedTarget>,
}

/// The differences between a parsed crate and the stored one, not written yet.
#[must_use = "nothing is stored until this is written"]
pub struct CrateUpdate {
    pub change: CrateChange,
    writes: BTreeMap<String, NamedRows>,
}

impl CrateUpdate {
    /// Adds rows of tables that do not hold parsed crates, such as embeddings.
    pub fn also_write(&mut self, rows: BTreeMap<String, NamedRows>) -> Result<(), TransformError> {
        for (table, rows) in rows {
            if self.writes.contains_key(&table) {
                return Err(TransformError::TableWrittenTwice(table));
            }
            self.writes.insert(table, rows);
        }
        Ok(())
    }

    pub fn write(self, db: &Db<MemStorage>) -> Result<CrateChange, TransformError> {
        db.import_relations(self.writes)?;
        Ok(self.change)
    }
}

/// Takes the rows that the `transform_*` functions make.
pub trait PutRow {
    /// `row` has a value for every column but `at`. It takes the place of an earlier row with the same key.
    fn put_row(&self, table: &str, row: BTreeMap<String, DataValue>) -> Result<(), TransformError>;
}

/// Writes the row at once, which is slow. A whole crate goes through [`ParsedRows`].
impl PutRow for Db<MemStorage> {
    fn put_row(&self, table: &str, row: BTreeMap<String, DataValue>) -> Result<(), TransformError> {
        let columns = row.keys().join(", ");
        let values = row.keys().map(|column| format!("${column}")).join(", ");
        let script = format!("?[{columns}, at] <- [[{values}, 'ASSERT']] :put {table}");
        self.run_script(&script, row, ScriptMutability::Mutable)?;
        Ok(())
    }
}

type Tables = BTreeMap<String, (Table, Rows)>;

/// The rows of one parsed crate, in memory.
pub(super) struct ParsedRows(RefCell<Tables>);

impl ParsedRows {
    pub(super) fn new() -> Result<Self, TransformError> {
        let tables = crate_tables()?
            .iter()
            .map(|table| (table.name.clone(), (table.clone(), Rows::new())));
        Ok(Self(RefCell::new(tables.collect())))
    }
}

impl PutRow for ParsedRows {
    fn put_row(&self, table: &str, row: BTreeMap<String, DataValue>) -> Result<(), TransformError> {
        const NAMED: [&str; 13] = ["function", "const", "enum", "macro", "module", "static", "struct", "trait", "type_alias", "union", "method", "assoc_const", "assoc_type"];
        if NAMED.contains(&table) && std::env::var_os("NO_BY_NAME").is_none() {
            let named = BTreeMap::from([("name".to_string(), row["name"].clone()), ("kind".to_string(), DataValue::from(table)), ("id".to_string(), row["id"].clone())]);
            self.put_row("item_by_name", named)?;
        }
        let mut tables = self.0.borrow_mut();
        let (table, rows) = tables.get_mut(table).ok_or_else(|| no_table(table))?;
        let (key, vals) = table.key_and_vals(row)?;
        rows.insert(key, vals);
        Ok(())
    }
}

fn no_table(name: &str) -> TransformError {
    TransformError::SchemaValidation(format!("no table `{name}` for parsed crates"))
}

/// What has to be written to make the rows of one crate in `db` equal to those in `parsed`, which holds
/// only that crate.
pub(super) fn compare_crate(
    db: &Db<MemStorage>,
    parsed: ParsedRows,
) -> Result<CrateUpdate, TransformError> {
    let (namespace, replaced) = replaced_crates(db, &parsed)?;
    differences(db, parsed, namespace, replaced)
}

/// Removes every row of a crate.
pub fn remove_crate(db: &Db<MemStorage>, namespace: Uuid) -> Result<CrateChange, TransformError> {
    let replaced = BTreeSet::from([namespace]);
    differences(db, ParsedRows::new()?, namespace, replaced)?.write(db)
}

fn differences(
    db: &Db<MemStorage>,
    parsed: ParsedRows,
    namespace: Uuid,
    replaced: BTreeSet<Uuid>,
) -> Result<CrateUpdate, TransformError> {
    let mut change = CrateChange::default();
    let mut ids = Vec::new();
    let mut writes = BTreeMap::new();

    let mut tables = parsed.0.into_inner();
    // Its rows come from the IDs in the other tables.
    let id_crate = IdCrateSchema::SCHEMA.relation;
    let (id_table, _) = tables.remove(id_crate).ok_or_else(|| no_table(id_crate))?;
    let old_ids = id_table.crate_rows(db, &replaced)?;

    for (table, new) in tables.into_values() {
        for key in new.keys() {
            if table.name != "item_by_name" { ids.push(first_id(key)?); }
        }
        // Without an ID of these crates no table has a row of them. To ask each would take longer than to store a
        // small crate.
        let old = match old_ids.is_empty() {
            true => Rows::new(),
            false => table.crate_rows(db, &replaced)?,
        };
        if table.name == FileModuleNodeSchema::SCHEMA.relation {
            change.files = changed_files(&table, &old, &new)?;
        }
        change.rows += table.push_changes(old, new, &mut writes);
    }

    // All at once, which is faster than one by one.
    let ids: BTreeSet<_> = ids.into_iter().collect();
    let owner = DataValue::Uuid(UuidWrapper(namespace));
    let new = ids
        .iter()
        .map(|id| (vec![DataValue::Uuid(UuidWrapper(*id))], vec![owner.clone()]))
        .collect();
    for key in old_ids.keys() {
        let id = first_id(key)?;
        if !ids.contains(&id) {
            change.removed.insert(id);
        }
    }
    change.rows += id_table.push_changes(old_ids, new, &mut writes);

    Ok(CrateUpdate { change, writes })
}

/// The current rows of one table that belong to a crate.
#[derive(Debug, Clone, PartialEq)]
pub struct CrateRows {
    pub table: String,
    pub keys: Vec<String>,
    pub vals: Vec<String>,
    /// Values in the order of `keys`, then `vals`.
    pub rows: Vec<Vec<DataValue>>,
}

/// The rows of a crate in every table that holds rows of parsed crates.
pub fn rows_of_crate(
    db: &Db<MemStorage>,
    namespace: Uuid,
) -> Result<Vec<CrateRows>, TransformError> {
    crate_tables()?
        .iter()
        .map(|table| {
            let rows = table.crate_rows(db, &BTreeSet::from([namespace]))?;
            Ok(CrateRows {
                rows: rows
                    .into_iter()
                    .map(|(key, vals)| [key, vals].concat())
                    .collect(),
                table: table.name.clone(),
                keys: table.keys.clone(),
                vals: table.vals.clone(),
            })
        })
        .collect()
}

/// Every table that holds rows of parsed crates, as the schema creates them. Cozo has to create the tables to
/// tell their columns, so this is done once and kept.
fn crate_tables() -> Result<&'static [Table], TransformError> {
    static TABLES: OnceLock<Vec<Table>> = OnceLock::new();
    if let Some(tables) = TABLES.get() {
        return Ok(tables);
    }
    let db = Db::new(MemStorage::default())?;
    db.initialize()?;
    create_schema_all(&db)?;
    let tables = list_stored_relations(&db)?
        .into_iter()
        .filter(|name| !OTHER_TABLES.contains(&name.as_str()))
        .map(|name| Table::describe(&db, name))
        .collect::<Result<_, _>>()?;
    Ok(TABLES.get_or_init(|| tables))
}

/// The namespace of the parsed crate, and those of the stored crates it takes the place of: itself, and
/// what was stored from the same folder before the package was renamed.
///
/// Fails if a crate of that name is stored from another folder that still has a package. The two would
/// have the same namespace, so storing one would remove the other.
fn replaced_crates(
    db: &Db<MemStorage>,
    parsed: &ParsedRows,
) -> Result<(Uuid, BTreeSet<Uuid>), TransformError> {
    let tables = parsed.0.borrow();
    let context = CrateContextSchema::SCHEMA.relation;
    let (table, crates) = tables.get(context).ok_or_else(|| no_table(context))?;
    let root = |vals: &Vec<DataValue>| {
        let text = table.text(vals, CrateContextSchema::SCHEMA.root_path())?;
        Ok::<_, TransformError>(PathBuf::from(text))
    };
    let (key, vals) = crates.iter().exactly_one().map_err(|found| {
        TransformError::Transformation(format!("expected one parsed crate, found {}", found.len()))
    })?;
    let new_root = root(vals)?;
    let mut replaced = BTreeSet::from([first_id(key)?]);
    for (stored_key, stored) in table.all_rows(db)? {
        let stored_root = root(&stored)?;
        if stored_root == new_root {
            replaced.insert(first_id(&stored_key)?);
        } else if stored_key == *key && stored_root.join("Cargo.toml").exists() {
            return Err(TransformError::CrateInTwoPlaces {
                name: table.text(vals, CrateContextSchema::SCHEMA.name())?,
                stored: stored_root,
                parsed: new_root,
            });
        }
    }
    Ok((first_id(key)?, replaced))
}

fn changed_files(
    table: &Table,
    old: &Rows,
    new: &Rows,
) -> Result<BTreeMap<Uuid, PathBuf>, TransformError> {
    let hash = table.val_index(FileModuleNodeSchema::SCHEMA.file_hash())?;
    let same = |key, vals: &Vec<DataValue>, other: &Rows| {
        other
            .get(key)
            .is_some_and(|others| others[hash] == vals[hash])
    };
    let gone = old.iter().filter(|(key, vals)| !same(*key, *vals, new));
    let added = new.iter().filter(|(key, vals)| !same(*key, *vals, old));
    gone.chain(added)
        .map(|(key, vals)| {
            let path = table.text(vals, FileModuleNodeSchema::SCHEMA.file_path())?;
            Ok((first_id(key)?, path.into()))
        })
        .collect()
}

/// The rows of a table, values by key, without the time of writing.
type Rows = BTreeMap<Vec<DataValue>, Vec<DataValue>>;

#[derive(Clone)]
struct Table {
    name: String,
    keys: Vec<String>,
    vals: Vec<String>,
    /// Of `keys`, then `vals`.
    types: Vec<String>,
}

impl Table {
    fn describe(db: &Db<MemStorage>, name: String) -> Result<Self, TransformError> {
        let columns = query(db, &format!("::columns {name}"), BTreeMap::new())?;
        let (mut keys, mut vals, mut types) = (Vec::new(), Vec::new(), Vec::new());
        for column in columns {
            let (Some(column_name), Some(is_key), Some(column_type)) = (
                column[0].get_str(),
                column[1].get_bool(),
                column[3].get_str(),
            ) else {
                return Err(TransformError::Database(format!(
                    "unexpected column description in `{name}`: {column:?}"
                )));
            };
            match (column_name, is_key) {
                ("at", true) => continue,
                (key, true) => keys.push(key.to_string()),
                (val, false) => vals.push(val.to_string()),
            }
            types.push(column_type.to_string());
        }
        Ok(Self {
            name,
            keys,
            vals,
            types,
        })
    }

    fn columns(&self) -> String {
        self.keys.iter().chain(&self.vals).join(", ")
    }

    fn all_rows(&self, db: &Db<MemStorage>) -> Result<Rows, TransformError> {
        let columns = self.columns();
        let script = format!("?[{columns}] := *{} {{ {columns} @ 'NOW' }}", self.name);
        Ok(self.split(query(db, &script, BTreeMap::new())?))
    }

    /// The rows whose first key column is an ID of one of the crates. Reads the table once: a lookup for each ID
    /// is much slower, as most IDs have no row in most tables.
    fn crate_rows(
        &self,
        db: &Db<MemStorage>,
        crates: &BTreeSet<Uuid>,
    ) -> Result<Rows, TransformError> {
        let columns = self.columns();
        let script = format!(
            "owned[id] := *{ids} {{ id, namespace @ 'NOW' }}, is_in(namespace, $crates)\n\
             ?[{columns}] := *{name} {{ {columns} @ 'NOW' }}, owned[{id}]",
            ids = IdCrateSchema::SCHEMA.relation,
            id = if self.name == "item_by_name" { "id" } else { &self.keys[0] },
            name = self.name,
        );
        let crates = crates.iter().map(|id| DataValue::Uuid(UuidWrapper(*id)));
        let params = BTreeMap::from([("crates".to_string(), DataValue::List(crates.collect()))]);
        Ok(self.split(query(db, &script, params)?))
    }

    fn split(&self, rows: Vec<Vec<DataValue>>) -> Rows {
        rows.into_iter()
            .map(|mut key| {
                let vals = key.split_off(self.keys.len());
                (key, vals)
            })
            .collect()
    }

    /// Splits a row into its key and its values, in the order of the columns. The types are checked here
    /// because Cozo would find a wrong one only when the whole crate is written, and not name the column.
    fn key_and_vals(
        &self,
        mut row: BTreeMap<String, DataValue>,
    ) -> Result<(Vec<DataValue>, Vec<DataValue>), TransformError> {
        let mut key = Vec::with_capacity(self.types.len());
        for (column, column_type) in self.keys.iter().chain(&self.vals).zip(&self.types) {
            match row.remove(column) {
                Some(value) if has_type(&value, column_type) => key.push(value),
                found => {
                    return Err(TransformError::SchemaValidation(format!(
                        "`{}.{column}` must be `{column_type}`, found {found:?}",
                        self.name
                    )));
                }
            }
        }
        if let Some(column) = row.keys().next() {
            return Err(TransformError::SchemaValidation(format!(
                "`{}` has no `{column}`",
                self.name
            )));
        }
        let vals = key.split_off(self.keys.len());
        Ok((key, vals))
    }

    fn val_index(&self, column: &str) -> Result<usize, TransformError> {
        self.vals
            .iter()
            .position(|val| val == column)
            .ok_or_else(|| {
                TransformError::SchemaValidation(format!("`{}` has no `{column}`", self.name))
            })
    }

    fn text(&self, vals: &[DataValue], column: &str) -> Result<String, TransformError> {
        let value = &vals[self.val_index(column)?];
        value.get_str().map(str::to_string).ok_or_else(|| {
            TransformError::Database(format!("`{}.{column}` is not text: {value:?}", self.name))
        })
    }

    /// Adds the rows that turn `old` into `new` to `writes`, and returns how many there are.
    fn push_changes(
        &self,
        old: Rows,
        new: Rows,
        writes: &mut BTreeMap<String, NamedRows>,
    ) -> usize {
        // The rows are copied. Moving them made storing a large crate slower, as Cozo then reads them from all over
        // the memory.
        let gone = old.iter().filter(|(key, _)| !new.contains_key(*key));
        let written = new
            .iter()
            .filter(|(key, vals)| old.get(*key) != Some(*vals));
        let rows = gone
            .map(|row| ("RETRACT", row))
            .chain(written.map(|row| ("ASSERT", row)))
            .map(|(at, (key, vals))| {
                let at = std::iter::once(DataValue::from(at));
                key.iter()
                    .cloned()
                    .chain(at)
                    .chain(vals.iter().cloned())
                    .collect()
            })
            .collect_vec();
        let count = rows.len();
        if count > 0 {
            let at = std::iter::once("at".to_string());
            let headers = self
                .keys
                .iter()
                .cloned()
                .chain(at)
                .chain(self.vals.iter().cloned());
            writes.insert(self.name.clone(), NamedRows::new(headers.collect(), rows));
        }
        count
    }
}

/// Whether a value is of a type that the schema uses, without converting it.
fn has_type(value: &DataValue, column_type: &str) -> bool {
    if let Some(inner) = column_type.strip_suffix('?') {
        return *value == DataValue::Null || has_type(value, inner);
    }
    let list = column_type
        .strip_prefix('[')
        .and_then(|list| list.strip_suffix(']'));
    if let Some(list) = list {
        let (item, len) = match list.split_once(';') {
            Some((item, len)) => (item, Some(len)),
            None => (list, None),
        };
        return matches!(value, DataValue::List(values)
            if len.is_none_or(|len| len == values.len().to_string())
                && values.iter().all(|value| has_type(value, item)));
    }
    match column_type {
        "Uuid" => matches!(value, DataValue::Uuid(_)),
        "String" => matches!(value, DataValue::Str(_)),
        "Int" => matches!(value, DataValue::Num(Num::Int(_))),
        "Bool" => matches!(value, DataValue::Bool(_)),
        "Bytes" => matches!(value, DataValue::Bytes(_)),
        _ => false,
    }
}

fn first_id(key: &[DataValue]) -> Result<Uuid, TransformError> {
    match key.first() {
        Some(DataValue::Uuid(UuidWrapper(id))) => Ok(*id),
        other => Err(TransformError::Database(format!(
            "expected a row that starts with an ID, found {other:?}"
        ))),
    }
}

fn query(
    db: &Db<MemStorage>,
    script: &str,
    params: BTreeMap<String, DataValue>,
) -> Result<Vec<Vec<DataValue>>, TransformError> {
    Ok(db
        .run_script(script, params, ScriptMutability::Immutable)?
        .rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_that_does_not_fit_its_table_is_refused_by_name() {
        let schema = CrateContextSchema::SCHEMA;
        let id = DataValue::Uuid(UuidWrapper(Uuid::nil()));
        let text = |text: &str| DataValue::from(text);
        let fitting = BTreeMap::from([
            (schema.id().to_string(), id.clone()),
            (schema.name().to_string(), text("lamp")),
            (schema.version().to_string(), text("0.1.0")),
            (schema.namespace().to_string(), id),
            (schema.root_path().to_string(), text("/lamp")),
            (schema.files().to_string(), DataValue::List(vec![text("a")])),
            (schema.inputs_hash().to_string(), DataValue::Null),
        ]);
        let rows = ParsedRows::new().expect("the tables of the schema");
        let put = |table: &str, change: &dyn Fn(&mut BTreeMap<String, DataValue>)| {
            let mut row = fitting.clone();
            change(&mut row);
            rows.put_row(table, row).map_err(|error| error.to_string())
        };
        put(schema.relation, &|_| {}).expect("a fitting row");

        let name = schema.name();
        let refused = |change: &dyn Fn(&mut BTreeMap<String, DataValue>), column: &str| {
            let error = put(schema.relation, change).expect_err("a row that does not fit");
            assert!(error.contains(schema.relation), "{error}");
            assert!(error.contains(column), "{error}");
        };
        refused(&|row| drop(row.remove(name)), name);
        refused(&|row| drop(row.insert(name.into(), DataValue::Null)), name);
        refused(&|row| drop(row.insert(name.into(), 1.into())), name);
        refused(
            &|row| drop(row.insert(schema.files().into(), DataValue::List(vec![1.into()]))),
            schema.files(),
        );
        refused(&|row| drop(row.insert("extra".into(), 1.into())), "extra");
        put("no_such_table", &|_| {}).expect_err("an unknown table");
    }
}
