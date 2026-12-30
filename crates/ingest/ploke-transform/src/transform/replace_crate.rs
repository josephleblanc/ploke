//! Puts a parsed crate in the place of what the database holds of it.
//!
//! The rows of the parse are collected in memory. Comparing them with the stored ones shows which are gone,
//! new or changed, so afterwards the rows of the crate are those a fresh database would have, whatever
//! changed in the source. [`CrateUpdate`] holds the differences until they are written, so that a caller can
//! add rows that must change with them. Everything is written in one transaction.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use std::path::PathBuf;
use std::sync::OnceLock;

use cozo::{DataValue, Db, MemStorage, NamedRows, Num, ScriptMutability, UuidWrapper};
use itertools::Itertools;
use syn_parser::SkippedTarget;
use syn_parser::parser::nodes::UnreadItem;
use uuid::Uuid;

use crate::error::TransformError;
use crate::schema::crate_node::{CrateContextSchema, CrateIds, WorkspaceMetadataSchema};
use crate::schema::data_format::DATA_FORMAT_TABLE;
use crate::schema::meta::Bm25MetaSchema;
use crate::schema::packages::OutsideUserSchema;
use crate::schema::subnode_variants::FileModuleNodeSchema;
use crate::schema::{create_schema_all, list_stored_relations};

mod link;
pub use link::link_packages;
use link::{LINK_TABLES, LinkUsers, is_seen_by_others};

/// Tables that hold no rows of the graph: keyword search and the workspace write two of them, the schema
/// writes [`DATA_FORMAT_TABLE`], and [`StoredCrates`] is made from the fourth.
/// The other one has the links between packages in the other direction, see [`LinkUsers`].
const OTHER_TABLES: [&str; 5] = [
    CrateIds::RELATION,
    OutsideUserSchema::SCHEMA.relation,
    Bm25MetaSchema::SCHEMA.relation,
    WorkspaceMetadataSchema::SCHEMA.relation,
    DATA_FORMAT_TABLE,
];

/// What changed when a crate was stored.
#[derive(Debug, Default)]
pub struct CrateChange {
    /// Rows written or retracted.
    pub rows: usize,
    /// The namespaces that were written: that of the crate, and of what was stored from its folder under another name.
    pub crates: BTreeSet<Uuid>,
    /// Whether the change can matter for names that lead here from other crates.
    pub is_seen_by_others: bool,
    /// IDs the crate no longer has.
    pub removed: BTreeSet<Uuid>,
    /// Items whose text changed, by their `tracking_hash`. A macro can change them in files that did not change.
    pub items: BTreeSet<Uuid>,
    /// Files that were added, changed or removed, by the ID of their module.
    pub files: BTreeMap<Uuid, PathBuf>,
    /// Tests, examples and benches that could not be read. Their items are not stored.
    pub skipped_targets: Vec<SkippedTarget>,
    /// See `ParsedCodeGraph::build_script_problem`.
    pub build_script_problem: Option<String>,
    /// Items that the parser cannot read. The table `unread_item` has them.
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

    /// Writes the rows of the crate, and then brings the links between packages up to date.
    pub fn write(self, db: &Db<MemStorage>) -> Result<CrateChange, TransformError> {
        let mut change = self.write_unlinked(db)?;
        change.rows += link_packages(db, std::slice::from_ref(&change))?;
        Ok(change)
    }

    /// For several crates at once: [`link_packages`] has to follow when all are written.
    pub fn write_unlinked(self, db: &Db<MemStorage>) -> Result<CrateChange, TransformError> {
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

    /// Some columns of all rows of a table, in the order of the keys.
    pub(super) fn values<const N: usize>(
        &self,
        table: &str,
        columns: [&str; N],
    ) -> Result<Vec<[DataValue; N]>, TransformError> {
        let tables = self.0.borrow();
        let (table, rows) = tables.get(table).ok_or_else(|| no_table(table))?;
        let mut places = [0; N];
        for (place, column) in places.iter_mut().zip(columns) {
            let key = table.keys.iter().position(|key| key == column);
            *place = match key {
                Some(key) => key,
                None => table.keys.len() + table.val_index(column)?,
            };
        }
        let value = |key: &[DataValue], vals: &[DataValue], place: usize| {
            let value = key.get(place).or_else(|| vals.get(place - key.len()));
            value.expect("a row has every column").clone()
        };
        let rows = rows.iter();
        let rows = rows.map(|(key, vals)| places.map(|place| value(key, vals, place)));
        Ok(rows.collect())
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
    let mut change = CrateChange {
        crates: replaced.iter().copied().chain([namespace]).collect(),
        ..CrateChange::default()
    };
    let mut writes = BTreeMap::new();

    let stored = StoredCrates::read(db, &replaced)?;
    let mut ids = BTreeSet::new();
    let mut lists = Rows::new();
    let tables = parsed.0.into_inner().into_values();
    let is_link = |table: &Table| LINK_TABLES.contains(&table.name.as_str());
    let (links, tables): (Vec<_>, Vec<_>) = tables.partition(|(table, _)| is_link(table));
    let mut link_users = LinkUsers::default();
    // The links are last: one stays for now if its source does.
    for (table, mut new) in tables.into_iter().chain(links) {
        if is_link(&table) {
            for (key, vals) in stored.rows(db, &table)? {
                if ids.contains(&first_id(&key)?) {
                    new.insert(key, vals);
                }
            }
        }
        let ids_here: BTreeSet<_> = new.keys().map(|key| first_id(key)).try_collect()?;
        if !ids_here.is_empty() {
            let key = vec![uuid_value(namespace), table.name.as_str().into()];
            let list = ids_here.iter().copied().map(uuid_value).collect();
            lists.insert(key, vec![DataValue::List(list)]);
            ids.extend(ids_here);
        }
        let old = stored.rows(db, &table)?;
        if is_link(&table) {
            link_users.add(&table, &old, &new)?;
        }
        if table.name == FileModuleNodeSchema::SCHEMA.relation {
            change.files = changed_files(&table, &old, &new)?;
        }
        change.items.extend(table.changed_items(&old, &new)?);
        change.rows += table.push_changes(old, new, &mut writes);
    }
    let stored_ids = stored.ids_in.values().flatten();
    change.removed = stored_ids.filter(|id| !ids.contains(id)).copied().collect();
    change.rows += stored.push_changes(lists, &mut writes);
    change.rows += link_users.push_changes(&mut writes);
    change.is_seen_by_others = is_seen_by_others(&writes);

    Ok(CrateUpdate { change, writes })
}

fn uuid_value(id: Uuid) -> DataValue {
    DataValue::Uuid(UuidWrapper(id))
}

/// Which IDs some stored crates have, and in which tables.
struct StoredCrates {
    /// The rows of [`CrateIds`].
    lists: Rows,
    ids_in: BTreeMap<&'static str, BTreeSet<Uuid>>,
}

impl StoredCrates {
    const KEYS: [&'static str; 2] = ["namespace", "relation"];
    const VALS: [&'static str; 1] = ["ids"];

    /// A crate that is not stored has no IDs. One that is stored without a list is an error: its rows would stay forever.
    fn read(db: &Db<MemStorage>, crates: &BTreeSet<Uuid>) -> Result<Self, TransformError> {
        let script = format!(
            "wanted[namespace] <- $ids\n\
             ?[namespace, relation, ids] := wanted[namespace], *{} {{ namespace, relation, ids }}",
            CrateIds::RELATION
        );
        let mut stored = Self {
            lists: Rows::new(),
            ids_in: BTreeMap::new(),
        };
        let mut found = BTreeSet::new();
        for row in query(db, &script, ids_param(crates))? {
            found.insert(first_id(&row)?);
            stored.add_list(row)?;
        }
        let without_list: BTreeSet<_> = crates.difference(&found).copied().collect();
        let name = CrateContextSchema::SCHEMA.relation;
        let mut tables = crate_tables()?.iter();
        let context = tables.find(|table| table.name == name);
        let context = context.ok_or_else(|| no_table(name))?;
        if let Some((_, crate_row)) = context
            .rows_starting_with(db, &without_list)?
            .first_key_value()
        {
            let name = context.text(crate_row, CrateContextSchema::SCHEMA.name())?;
            return Err(TransformError::Database(format!(
                "the stored crate `{name}` has no list of its items; index it into a new database"
            )));
        }
        Ok(stored)
    }

    /// Takes a row of [`CrateIds`].
    fn add_list(&mut self, mut row: Vec<DataValue>) -> Result<(), TransformError> {
        let (Some(name), Some(ids)) = (row[1].get_str(), row[2].get_slice()) else {
            return Err(TransformError::Database(format!(
                "unexpected row in `{}`: {row:?}",
                CrateIds::RELATION
            )));
        };
        let mut known = crate_tables()?.iter().map(|table| table.name.as_str());
        let table = known.find(|known| *known == name);
        let ids_here = self.ids_in.entry(table.ok_or_else(|| no_table(name))?);
        let ids_here = ids_here.or_default();
        for id in ids {
            ids_here.insert(first_id(std::slice::from_ref(id))?);
        }
        let vals = row.split_off(Self::KEYS.len());
        self.lists.insert(row, vals);
        Ok(())
    }

    /// The same for some tables only, where a crate need not have rows.
    fn read_tables(
        db: &Db<MemStorage>,
        namespace: Uuid,
        tables: &[&str],
    ) -> Result<Self, TransformError> {
        let script = format!(
            "wanted[namespace, relation] <- $keys\n\
             ?[namespace, relation, ids] := wanted[namespace, relation], *{} {{ namespace, relation, ids }}",
            CrateIds::RELATION
        );
        let keys = tables.iter().map(|table| {
            let key = vec![uuid_value(namespace), DataValue::from(*table)];
            DataValue::List(key)
        });
        let keys = BTreeMap::from([("keys".to_string(), DataValue::List(keys.collect()))]);
        let mut found = Self {
            lists: Rows::new(),
            ids_in: BTreeMap::new(),
        };
        for row in query(db, &script, keys)? {
            found.add_list(row)?;
        }
        Ok(found)
    }

    fn rows(&self, db: &Db<MemStorage>, table: &Table) -> Result<Rows, TransformError> {
        match self.ids_in.get(table.name.as_str()) {
            Some(ids) => table.rows_starting_with(db, ids),
            None => Ok(Rows::new()),
        }
    }

    /// Adds what turns the stored lists into `new` to `writes`, and returns how many rows that are.
    fn push_changes(self, new: Rows, writes: &mut BTreeMap<String, NamedRows>) -> usize {
        let gone = self.lists.keys().filter(|key| !new.contains_key(*key));
        let gone = gone.cloned().collect_vec();
        let written = new.into_iter();
        let written = written.filter(|(key, ids)| self.lists.get(key) != Some(ids));
        let written = written.map(|(key, ids)| [key, ids].concat()).collect_vec();
        let count = gone.len() + written.len();
        let keys = Self::KEYS.map(str::to_string).to_vec();
        let columns = [keys.clone(), Self::VALS.map(str::to_string).to_vec()].concat();
        // Cozo removes the rows that are given under the name with a `-`
        let removed = format!("-{}", CrateIds::RELATION);
        for (name, columns, rows) in [
            (removed, keys, gone),
            (CrateIds::RELATION.to_string(), columns, written),
        ] {
            if !rows.is_empty() {
                writes.insert(name, NamedRows::new(columns, rows));
            }
        }
        count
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
    let stored = StoredCrates::read(db, &BTreeSet::from([namespace]))?;
    let joined = |rows: Rows| rows.into_iter().map(|(key, vals)| [key, vals].concat());
    let mut tables = Vec::new();
    for table in crate_tables()? {
        tables.push(CrateRows {
            rows: joined(stored.rows(db, table)?).collect(),
            table: table.name.clone(),
            keys: table.keys.clone(),
            vals: table.vals.clone(),
        });
    }
    tables.push(CrateRows {
        rows: joined(stored.lists).collect(),
        table: CrateIds::RELATION.to_string(),
        keys: StoredCrates::KEYS.map(str::to_string).to_vec(),
        vals: StoredCrates::VALS.map(str::to_string).to_vec(),
    });
    Ok(tables)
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

/// The namespace of the parsed crate, and those of the stored crates it takes the place of: itself, if it is
/// stored, and what was stored from the same folder before the package was renamed.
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
    let mut replaced = BTreeSet::new();
    for (stored_key, stored) in table.all_rows(db)? {
        let stored_root = root(&stored)?;
        if stored_root != new_root {
            if stored_key != *key {
                continue;
            }
            if stored_root.join("Cargo.toml").exists() {
                return Err(TransformError::CrateInTwoPlaces {
                    name: table.text(vals, CrateContextSchema::SCHEMA.name())?,
                    stored: stored_root,
                    parsed: new_root,
                });
            }
        }
        replaced.insert(first_id(&stored_key)?);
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

    /// The rows whose first key column is one of the IDs, looked up by that key. `wanted` has to come first in the rule:
    /// the other way round Cozo copies the whole table.
    fn rows_starting_with(
        &self,
        db: &Db<MemStorage>,
        ids: &BTreeSet<Uuid>,
    ) -> Result<Rows, TransformError> {
        if ids.is_empty() {
            return Ok(Rows::new());
        }
        let columns = self.columns();
        let script = format!(
            "wanted[{id}] <- $ids\n?[{columns}] := wanted[{id}], *{name} {{ {columns} @ 'NOW' }}",
            id = self.keys[0],
            name = self.name,
        );
        Ok(self.split(query(db, &script, ids_param(ids))?))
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

    /// A list of names, or `None` for null.
    fn names(
        &self,
        vals: &[DataValue],
        column: &str,
    ) -> Result<Option<Vec<String>>, TransformError> {
        let value = &vals[self.val_index(column)?];
        if *value == DataValue::Null {
            return Ok(None);
        }
        let names = value.get_slice().map(|names| {
            let names = names.iter().map(|name| Some(name.get_str()?.to_string()));
            names.collect::<Option<Vec<_>>>()
        });
        let names = names.flatten().ok_or_else(|| {
            TransformError::Database(format!(
                "`{}.{column}` is not a list of names: {value:?}",
                self.name
            ))
        })?;
        Ok(Some(names))
    }

    fn text(&self, vals: &[DataValue], column: &str) -> Result<String, TransformError> {
        let value = &vals[self.val_index(column)?];
        value.get_str().map(str::to_string).ok_or_else(|| {
            TransformError::Database(format!("`{}.{column}` is not text: {value:?}", self.name))
        })
    }

    /// The items that `old` has too, with another `tracking_hash`.
    fn changed_items(&self, old: &Rows, new: &Rows) -> Result<BTreeSet<Uuid>, TransformError> {
        let Some(hash) = self
            .vals
            .iter()
            .position(|column| column == "tracking_hash")
        else {
            return Ok(BTreeSet::new());
        };
        let changed = new.iter().filter(|(key, vals)| {
            let before = old.get(*key);
            before.is_some_and(|before| before[hash] != vals[hash])
        });
        changed.map(|(key, _)| first_id(key)).collect()
    }

    /// Adds the rows that turn `old` into `new` to `writes`, and returns how many there are.
    fn push_changes(
        &self,
        old: Rows,
        new: Rows,
        writes: &mut BTreeMap<String, NamedRows>,
    ) -> usize {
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
        // In `[Int;4]` as the item of a list, the `;` belongs to the item
        let (item, len) = match list.rsplit_once(';') {
            Some((item, len)) if !len.ends_with(']') => (item, Some(len)),
            _ => (list, None),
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

/// `$ids` for a rule `wanted[id] <- $ids`.
fn ids_param(ids: &BTreeSet<Uuid>) -> BTreeMap<String, DataValue> {
    let rows = ids.iter().map(|id| DataValue::List(vec![uuid_value(*id)]));
    BTreeMap::from([("ids".to_string(), DataValue::List(rows.collect()))])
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
                ("docstring", DataValue::Null),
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
