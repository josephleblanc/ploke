//! Puts a parsed crate in the place of what the database holds of it.
//!
//! The parse is first written to an empty database. Comparing the two shows which rows are gone, new
//! or changed, so afterwards the rows of the crate are those a fresh database would have, whatever
//! changed in the source. Everything is written in one transaction.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use cozo::{DataValue, Db, MemStorage, NamedRows, ScriptMutability, UuidWrapper};
use itertools::Itertools;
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
}

/// An empty database with every table.
pub(super) fn empty_database() -> Result<Db<MemStorage>, TransformError> {
    let db = Db::new(MemStorage::default())?;
    db.initialize()?;
    create_schema_all(&db)?;
    Ok(db)
}

/// Makes the rows of one crate in `db` equal to those in `parsed`, which holds only that crate.
pub(super) fn replace_crate(
    db: &Db<MemStorage>,
    parsed: &Db<MemStorage>,
) -> Result<CrateChange, TransformError> {
    let namespace = check_same_root(db, parsed)?;
    write_differences(db, parsed, namespace)
}

/// Removes every row of a crate.
pub fn remove_crate(db: &Db<MemStorage>, namespace: Uuid) -> Result<CrateChange, TransformError> {
    write_differences(db, &empty_database()?, namespace)
}

fn write_differences(
    db: &Db<MemStorage>,
    parsed: &Db<MemStorage>,
    namespace: Uuid,
) -> Result<CrateChange, TransformError> {
    let mut change = CrateChange::default();
    let mut ids = BTreeSet::new();
    let mut writes = BTreeMap::new();

    for table in crate_tables(parsed)? {
        if table.name == IdCrateSchema::SCHEMA.relation {
            continue;
        }
        let new = table.all_rows(parsed)?;
        for key in new.keys() {
            ids.insert(first_id(key)?);
        }
        let old = table.crate_rows(db, namespace)?;
        if table.name == FileModuleNodeSchema::SCHEMA.relation {
            change.files = changed_files(&table, &old, &new)?;
        }
        change.rows += table.push_changes(old, new, &mut writes);
    }

    let table = Table::describe(parsed, IdCrateSchema::SCHEMA.relation.to_string())?;
    let owner = DataValue::Uuid(UuidWrapper(namespace));
    let new = ids
        .iter()
        .map(|id| (vec![DataValue::Uuid(UuidWrapper(*id))], vec![owner.clone()]))
        .collect();
    let old = table.crate_rows(db, namespace)?;
    for key in old.keys() {
        let id = first_id(key)?;
        if !ids.contains(&id) {
            change.removed.insert(id);
        }
    }
    change.rows += table.push_changes(old, new, &mut writes);

    db.import_relations(writes)?;
    Ok(change)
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
    crate_tables(&empty_database()?)?
        .into_iter()
        .map(|table| {
            let rows = table.crate_rows(db, namespace)?;
            Ok(CrateRows {
                rows: rows
                    .into_iter()
                    .map(|(key, vals)| [key, vals].concat())
                    .collect(),
                table: table.name,
                keys: table.keys,
                vals: table.vals,
            })
        })
        .collect()
}

/// Every table that holds rows of parsed crates. `db` must hold no other tables than the schema's.
fn crate_tables(db: &Db<MemStorage>) -> Result<Vec<Table>, TransformError> {
    list_stored_relations(db)?
        .into_iter()
        .filter(|name| !OTHER_TABLES.contains(&name.as_str()))
        .map(|name| Table::describe(db, name))
        .collect()
}

/// Returns the namespace of the parsed crate, unless `db` holds a crate of that name from another
/// folder. The two would have the same namespace, so storing one would remove the other.
fn check_same_root(db: &Db<MemStorage>, parsed: &Db<MemStorage>) -> Result<Uuid, TransformError> {
    let table = Table::describe(parsed, CrateContextSchema::SCHEMA.relation.to_string())?;
    let root = |vals: &Vec<DataValue>| table.text(vals, CrateContextSchema::SCHEMA.root_path());
    let crates = table.all_rows(parsed)?;
    let (key, vals) = crates.iter().exactly_one().map_err(|found| {
        TransformError::Transformation(format!("expected one parsed crate, found {}", found.len()))
    })?;
    if let Some(stored) = table.all_rows(db)?.get(key)
        && root(stored)? != root(vals)?
    {
        return Err(TransformError::CrateInTwoPlaces {
            name: table.text(vals, CrateContextSchema::SCHEMA.name())?,
            stored: root(stored)?.into(),
            parsed: root(vals)?.into(),
        });
    }
    first_id(key)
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

struct Table {
    name: String,
    keys: Vec<String>,
    vals: Vec<String>,
}

impl Table {
    fn describe(db: &Db<MemStorage>, name: String) -> Result<Self, TransformError> {
        let columns = query(db, &format!("::columns {name}"), BTreeMap::new())?;
        let (mut keys, mut vals) = (Vec::new(), Vec::new());
        for column in columns {
            let (Some(column_name), Some(is_key)) = (column[0].get_str(), column[1].get_bool())
            else {
                return Err(TransformError::Database(format!(
                    "unexpected column description in `{name}`: {column:?}"
                )));
            };
            match (column_name, is_key) {
                ("at", true) => {}
                (key, true) => keys.push(key.to_string()),
                (val, false) => vals.push(val.to_string()),
            }
        }
        Ok(Self { name, keys, vals })
    }

    fn columns(&self) -> String {
        self.keys.iter().chain(&self.vals).join(", ")
    }

    fn all_rows(&self, db: &Db<MemStorage>) -> Result<Rows, TransformError> {
        let columns = self.columns();
        let script = format!("?[{columns}] := *{} {{ {columns} @ 'NOW' }}", self.name);
        Ok(self.split(query(db, &script, BTreeMap::new())?))
    }

    /// The rows whose first key column is an ID of the crate. Reads the table once: a lookup for each ID
    /// is much slower, as most IDs have no row in most tables.
    fn crate_rows(&self, db: &Db<MemStorage>, namespace: Uuid) -> Result<Rows, TransformError> {
        let columns = self.columns();
        let script = format!(
            "owned[id] := *{ids} {{ id, namespace @ 'NOW' }}, namespace = $namespace\n\
             ?[{columns}] := *{name} {{ {columns} @ 'NOW' }}, owned[{id}]",
            ids = IdCrateSchema::SCHEMA.relation,
            id = self.keys[0],
            name = self.name,
        );
        let namespace = DataValue::Uuid(UuidWrapper(namespace));
        let params = BTreeMap::from([("namespace".to_string(), namespace)]);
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
