//! Puts a parsed crate in the place of what the database holds of it.
//!
//! The rows of the parse are collected in memory. Comparing them with the stored ones shows which are gone,
//! new or changed, so afterwards the rows of the crate are those a fresh database would have, whatever
//! changed in the source. [`CrateUpdate`] holds the differences until they are written, so that a caller can
//! add rows that must change with them. Everything is written in one transaction.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, btree_map::Entry};
use std::path::PathBuf;
use std::sync::OnceLock;

use cozo::{DataValue, Db, MemStorage, NamedRows, Num, ScriptMutability, UuidWrapper};
use itertools::{EitherOrBoth, Itertools};
use syn_parser::SkippedTarget;
use syn_parser::parser::nodes::UnreadItem;
use uuid::Uuid;

use crate::error::TransformError;
use crate::schema::crate_node::{CrateContextSchema, IdCrateSchema, WorkspaceMetadataSchema};
use crate::schema::data_format::DATA_FORMAT_TABLE;
use crate::schema::meta::Bm25MetaSchema;
use crate::schema::subnode_variants::FileModuleNodeSchema;
use crate::schema::{create_schema_all, list_stored_relations};

/// Tables that hold no rows of a parsed crate: keyword search, the workspace and the schema write these.
const OTHER_TABLES: [&str; 3] = [
    Bm25MetaSchema::SCHEMA.relation,
    WorkspaceMetadataSchema::SCHEMA.relation,
    DATA_FORMAT_TABLE,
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
    /// Items that the parser cannot name. They are not stored either.
    pub unread_items: Vec<UnreadItem>,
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
    /// `row` has a value for every column but `at`.
    fn put_row(&self, table: &str, row: BTreeMap<String, DataValue>) -> Result<(), TransformError>;
}

/// Writes the row at once, which is slow, and in the place of an earlier one with the same key. A whole crate goes
/// through [`ParsedRows`].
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

/// The same row may come twice. Another one with its key is an error, since one of the two would be lost.
impl PutRow for ParsedRows {
    fn put_row(&self, table: &str, row: BTreeMap<String, DataValue>) -> Result<(), TransformError> {
        let mut tables = self.0.borrow_mut();
        let (table, rows) = tables.get_mut(table).ok_or_else(|| no_table(table))?;
        let (key, vals) = table.key_and_vals(row)?;
        let (key, stored) = match rows.entry(key) {
            Entry::Vacant(free) => {
                free.insert(vals);
                return Ok(());
            }
            Entry::Occupied(same) if *same.get() == vals => return Ok(()),
            Entry::Occupied(other) => (other.key().clone(), other.get().clone()),
        };
        let table = table.clone();
        Err(two_contents(&tables, table, &key, [&stored, &vals]))
    }
}

/// Describes two rows by their key, their names and the columns in which they differ.
fn two_contents(
    tables: &Tables,
    table: Table,
    key: &[DataValue],
    rows: [&[DataValue]; 2],
) -> TransformError {
    let describe = |column: &String, value: &DataValue| {
        let text: String = match value {
            DataValue::Uuid(id) => id.0.to_string(),
            other => other.to_string().chars().take(200).collect(),
        };
        match name_of(tables, value) {
            Some(name) => format!("{column} {text} (`{name}`)"),
            None => format!("{column} {text}"),
        }
    };
    let content = |row: &[DataValue]| {
        let columns = table.vals.iter().enumerate();
        columns
            .filter(|(i, column)| *column == "name" || rows[0][*i] != rows[1][*i])
            .map(|(i, column)| describe(column, &row[i]))
            .join(", ")
    };
    let package = tables.get(CrateContextSchema::SCHEMA.relation);
    let package = package.and_then(|(_, crates)| name_of(tables, crates.keys().next()?.first()?));
    let keys = table.keys.iter().zip(key);
    TransformError::TwoContents {
        package: package.unwrap_or_default(),
        key: keys
            .map(|(column, value)| describe(column, value))
            .join(", "),
        contents: rows.map(content),
        table: table.name,
    }
}

/// The name of the item or package with this ID, if its row is there already.
fn name_of(tables: &Tables, id: &DataValue) -> Option<String> {
    tables.values().find_map(|(table, rows)| {
        let name = table.vals.iter().position(|column| column == "name")?;
        let vals = rows.get(std::slice::from_ref(id))?;
        vals[name].get_str().map(str::to_string)
    })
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
    let owned = Owned::read(&id_table, db, &replaced)?;

    for (table, new) in tables.into_values() {
        // The rows of one ID follow each other.
        for key in new.keys() {
            let id = first_id(key)?;
            if ids.last() != Some(&id) {
                ids.push(id);
            }
        }
        // Without an ID of these crates no table has a row of them. To ask each would take longer than to store a
        // small crate.
        let old = match owned.crates.is_empty() {
            true => Rows::new(),
            false => table.rows_of(db, &owned)?,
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
    let gone = owned.crates.keys().filter(|id| !ids.contains(id));
    change.removed.extend(gone);
    change.rows += id_table.push_changes(owned.into_rows(), new, &mut writes);

    Ok(CrateUpdate { change, writes })
}

/// The IDs of some crates, from `id_crate`: no other table says which crate an ID belongs to. They are held as long as
/// all tables are compared, so not as rows, which take several times the memory.
struct Owned {
    /// The crate of each ID.
    crates: HashMap<Uuid, Uuid>,
    /// How many IDs the database has, of all crates.
    all: usize,
}

impl Owned {
    fn read(
        id_table: &Table,
        db: &Db<MemStorage>,
        crates: &BTreeSet<Uuid>,
    ) -> Result<Self, TransformError> {
        let owner = id_table.keys.len() + id_table.val_index(IdCrateSchema::SCHEMA.namespace())?;
        let rows = id_table.read(db)?;
        let mut owned = Self {
            crates: HashMap::new(),
            all: rows.len(),
        };
        for row in rows {
            match &row[owner] {
                DataValue::Uuid(id) if crates.contains(&id.0) => {
                    owned.crates.insert(first_id(&row)?, id.0);
                }
                _ => {}
            }
        }
        Ok(owned)
    }

    fn into_rows(self) -> Rows {
        let value = |id| vec![DataValue::Uuid(UuidWrapper(id))];
        let rows = self.crates.into_iter();
        rows.map(|(id, owner)| (value(id), value(owner))).collect()
    }

    /// Whether to look each ID up in a table is faster than to read all of the table. Most IDs have no row in most
    /// tables, so it is for a small crate beside large ones only: 0.3 s against 1.3 s for `semver` beside `ash`, but
    /// 16 s against 1.5 s for `ash` beside `semver`. They cost the same when a crate has one ID in 28.
    fn is_small(&self) -> bool {
        self.crates.len() * 28 < self.all
    }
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
    let tables = crate_tables()?;
    let id_crate = IdCrateSchema::SCHEMA.relation;
    let id_table = tables.iter().find(|table| table.name == id_crate);
    let id_table = id_table.ok_or_else(|| no_table(id_crate))?;
    let owned = Owned::read(id_table, db, &BTreeSet::from([namespace]))?;
    tables
        .iter()
        .map(|table| {
            let rows = table.rows_of(db, &owned)?;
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
        Ok(self.split(self.read(db)?))
    }

    fn read(&self, db: &Db<MemStorage>) -> Result<Vec<Vec<DataValue>>, TransformError> {
        let columns = self.columns();
        let script = format!("?[{columns}] := *{} {{ {columns} @ 'NOW' }}", self.name);
        query(db, &script, BTreeMap::new())
    }

    /// The rows whose first key column is an ID of these crates.
    fn rows_of(&self, db: &Db<MemStorage>, owned: &Owned) -> Result<Rows, TransformError> {
        if owned.is_small() {
            return self.look_up(db, owned);
        }
        let mut rows = Vec::new();
        for row in self.read(db)? {
            if owned.crates.contains_key(&first_id(&row)?) {
                rows.push(row);
            }
        }
        Ok(self.split(rows))
    }

    fn look_up(&self, db: &Db<MemStorage>, owned: &Owned) -> Result<Rows, TransformError> {
        let (id, columns) = (&self.keys[0], self.columns());
        let script = format!(
            "wanted[{id}] <- $ids\n?[{columns}] := wanted[{id}], *{} {{ {columns} @ 'NOW' }}",
            self.name
        );
        let ids = owned.crates.keys();
        let ids = ids.map(|id| DataValue::List(vec![DataValue::Uuid(UuidWrapper(*id))]));
        let params = BTreeMap::from([("ids".to_string(), DataValue::List(ids.collect()))]);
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
        // Both are in the order of their keys, so one walk along them finds every difference.
        let rows = old
            .iter()
            .merge_join_by(&new, |(old, _), (new, _)| old.cmp(new))
            .filter_map(|pair| match pair {
                EitherOrBoth::Left(gone) => Some(("RETRACT", gone)),
                EitherOrBoth::Both((_, old), (_, new)) if old == new => None,
                EitherOrBoth::Right(new) | EitherOrBoth::Both(_, new) => Some(("ASSERT", new)),
            })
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

    /// A database with the link of `first`, which `mine` owns, and `others` links of another crate.
    fn linked(others: u128) -> (Db<MemStorage>, BTreeSet<Uuid>, Uuid) {
        let db = Db::new(MemStorage::default()).expect("a database");
        db.initialize().expect("a database");
        create_schema_all(&db).expect("the tables");
        let schema = IdCrateSchema::SCHEMA;
        let [mine, other, first] = [1, 2, 3].map(Uuid::from_u128);
        let value = |id: Uuid| DataValue::Uuid(UuidWrapper(id));
        let theirs = (0..others).map(|n| (Uuid::from_u128(100 + n), other));
        for (id, owner) in theirs.chain([(first, mine)]) {
            let owned = [(schema.id(), value(id)), (schema.namespace(), value(owner))];
            let owned = owned.map(|(column, value)| (column.to_string(), value));
            db.put_row(schema.relation, owned.into()).expect("an owner");
            let link = [
                ("source_id", value(id)),
                ("target_id", value(first)),
                ("relation_kind", "Contains".into()),
                ("source_kind", "Module".into()),
                ("target_kind", "Primary".into()),
            ];
            let link = link.map(|(column, value)| (column.to_string(), value));
            db.put_row("syntax_edge", link.into()).expect("a link");
        }
        (db, [mine].into(), first)
    }

    fn named(name: &str) -> &'static Table {
        let mut tables = crate_tables().expect("the tables").iter();
        tables.find(|table| table.name == name).expect("the table")
    }

    /// Until 2026-12-29 the rows of each table were joined with `id_crate` in Cozo. That was most of the time that it
    /// took to store a package again.
    #[test]
    fn the_owners_are_read_once_for_all_tables() {
        let id_crate = IdCrateSchema::SCHEMA.relation;
        for (others, small) in [(1, false), (100, true)] {
            let (db, mine, first) = linked(others);
            let owned = Owned::read(named(id_crate), &db, &mine).expect("the owners");
            assert!(owned.crates.keys().eq([&first]));
            assert_eq!(owned.is_small(), small);

            let script = format!("::remove {id_crate}");
            db.run_script(&script, BTreeMap::new(), ScriptMutability::Mutable)
                .expect("the owners are gone");
            let links = named("syntax_edge").rows_of(&db, &owned);
            let links = links.expect("the links are read without the owners");
            let sources: Vec<_> = links.keys().map(|key| first_id(key).unwrap()).collect();
            assert_eq!(sources, [first]);
        }
    }

    #[test]
    fn a_lookup_finds_the_rows_that_a_whole_read_finds() {
        let (db, mine, _) = linked(1);
        let owned = Owned::read(named("id_crate"), &db, &mine).expect("the owners");
        assert!(!owned.is_small());
        for table in crate_tables().expect("the tables") {
            let read = table.rows_of(&db, &owned).expect("read whole");
            assert_eq!(
                table.look_up(&db, &owned).expect("looked up"),
                read,
                "{}",
                table.name
            );
        }
    }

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

    #[test]
    fn a_type_with_two_contents_is_refused() {
        let rows = ParsedRows::new().expect("the tables of the schema");
        let id = DataValue::Uuid(UuidWrapper(Uuid::nil()));
        let row = |is_mutable: bool| {
            BTreeMap::from([
                ("type_id".to_string(), id.clone()),
                ("lifetime".to_string(), DataValue::Null),
                ("is_mutable".to_string(), DataValue::from(is_mutable)),
                ("references_type".to_string(), id.clone()),
            ])
        };
        let table = "reference_type";
        rows.put_row(table, row(false)).expect("a new row");
        rows.put_row(table, row(false)).expect("the same row again");
        let error = rows.put_row(table, row(true)).expect_err("another content");
        let error = error.to_string();
        assert!(
            error.contains(table) && error.contains("is_mutable"),
            "{error}"
        );
        assert!(!error.contains("lifetime"), "{error}");
    }

    #[test]
    fn two_items_with_one_key_are_named() {
        let rows = ParsedRows::new().expect("the tables of the schema");
        let [lamp, glow] = [1, 2].map(|id| DataValue::Uuid(UuidWrapper(Uuid::from_u128(id))));
        let text = |text: &str| DataValue::from(text);
        let put = |table: &str, row: &[(&str, DataValue)]| {
            let row = row
                .iter()
                .map(|(column, value)| (column.to_string(), value.clone()));
            rows.put_row(table, row.collect())
        };
        let context = CrateContextSchema::SCHEMA;
        let package = [
            (context.id(), lamp.clone()),
            (context.name(), text("lamp")),
            (context.version(), text("0.1.0")),
            (context.namespace(), lamp.clone()),
            (context.root_path(), text("/lamp")),
            (context.files(), DataValue::List(Vec::new())),
            (context.inputs_hash(), DataValue::Null),
        ];
        put(context.relation, &package).expect("the package");
        let put_variant = |name: &str| {
            let row = [
                ("id", glow.clone()),
                ("name", text(name)),
                ("owner_id", lamp.clone()),
                ("index", 0.into()),
                ("discriminant", DataValue::Null),
                ("cfgs", DataValue::Null),
            ];
            put("variant", &row)
        };
        put_variant("Near").expect("a new row");
        let error = put_variant("Far").expect_err("another content");
        assert_eq!(
            error.to_string(),
            "package `lamp`: two items have one key in the table `variant`, \
             id 00000000-0000-0000-0000-000000000002, owner_id 00000000-0000-0000-0000-000000000001 (`lamp`): \
             one with name \"Near\", the other with name \"Far\". \
             This is a fault in ploke; storing the package would lose one of them"
        );
    }
}
