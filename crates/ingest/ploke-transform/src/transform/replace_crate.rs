//! Puts a parsed crate in the place of what the database holds of it.
//!
//! The rows of the parse are collected in memory. Comparing them with the stored ones shows which are gone,
//! new or changed, so afterwards the rows of the crate are those a fresh database would have, whatever
//! changed in the source. [`CrateUpdate`] holds the differences until they are written, so that a caller can
//! add rows that must change with them. Everything is written in one transaction.

use std::cell::{Ref, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::OnceLock;

use cozo::{DataValue, Db, MemStorage, NamedRows, Num, ScriptMutability, UuidWrapper};
use itertools::Itertools;
use syn_parser::discovery::CrateContext;
use syn_parser::parser::UnreadFile;
use syn_parser::parser::nodes::UnreadItem;
use syn_parser::resolve::unresolved::outside::PackageSource;
use syn_parser::{SkippedTarget, UnparsedFile};
use uuid::Uuid;

use crate::error::TransformError;
use crate::schema::crate_node::{CrateContextSchema, CrateIds, WorkspaceMetadataSchema};
use crate::schema::data_format::DATA_FORMAT_TABLE;
use crate::schema::meta::Bm25MetaSchema;
use crate::schema::subnode_variants::FileModuleNodeSchema;
use crate::schema::{create_schema_all, list_stored_relations};

mod link;
use link::{LINK_TABLES, is_seen_by_others};
#[cfg(feature = "body_uses")]
pub use link::{Linked, NamedItems, items_named, outdated_types};
#[cfg(feature = "body_uses")]
pub(super) mod sign;
pub use link::{has_neighbours, link_packages, outside_links, stored_dependencies};

/// Tables that hold no rows of the graph: keyword search and the workspace write two of them, the schema
/// writes [`DATA_FORMAT_TABLE`], and [`StoredCrates`] is made from the fourth.
const OTHER_TABLES: [&str; 4] = [
    CrateIds::RELATION,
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
    /// See `CrateContext::unread_files`. Other crates of the workspace have the same.
    pub unread_files: Vec<UnreadFile>,
    /// Items that the parser cannot read. The table `unread_item` has them.
    pub unread_items: Vec<UnreadItem>,
    /// See `ParsedCodeGraph::unused_files`.
    pub unused_files: Vec<UnparsedFile>,
    /// The packages that types in its code can come from. [`link_packages`] stores what their signatures are. `None` if its code
    /// was not read now.
    #[cfg(feature = "body_uses")]
    pub typed_with: Option<BTreeSet<Uuid>>,
}

impl CrateChange {
    /// Adds a later change of the same crate.
    pub fn add(&mut self, later: Self) {
        self.rows += later.rows;
        self.crates.extend(later.crates);
        self.is_seen_by_others |= later.is_seen_by_others;
        self.removed.extend(later.removed);
        self.items.extend(later.items);
        self.files.extend(later.files);
        self.skipped_targets = later.skipped_targets;
        self.build_script_problem = later.build_script_problem;
        self.unread_files = later.unread_files;
        self.unread_items = later.unread_items;
        self.unused_files = later.unused_files;
        #[cfg(feature = "body_uses")]
        {
            self.typed_with = later.typed_with;
        }
    }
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
        change.rows += link_packages(db, std::slice::from_ref(&change), &BTreeSet::new())?;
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
    fn put_row<C: AsRef<str>>(
        &self,
        table: &str,
        row: impl IntoIterator<Item = (C, DataValue)>,
    ) -> Result<(), TransformError>;
}

/// Writes the row at once, which is slow, and in the place of an earlier one with the same key. A whole crate goes
/// through [`ParsedRows`].
impl PutRow for Db<MemStorage> {
    fn put_row<C: AsRef<str>>(
        &self,
        table: &str,
        row: impl IntoIterator<Item = (C, DataValue)>,
    ) -> Result<(), TransformError> {
        let row = row.into_iter();
        let row = row.map(|(column, value)| (column.as_ref().to_string(), value));
        let row: BTreeMap<_, _> = row.collect();
        let columns = row.keys().join(", ");
        let values = row.keys().map(|column| format!("${column}")).join(", ");
        let script = format!("?[{columns}, at] <- [[{values}, 'ASSERT']] :put {table}");
        self.run_script(&script, row, ScriptMutability::Mutable)?;
        Ok(())
    }
}

type Tables = BTreeMap<String, (Table, Sheet)>;

/// The rows of one parsed crate, in memory.
pub(super) struct ParsedRows<'d> {
    db: &'d Db<MemStorage>,
    /// The tables that can still get rows.
    open: RefCell<Tables>,
    /// What came out for the others.
    compared: RefCell<Option<Comparison>>,
    /// The names of the items in those, for errors.
    names: RefCell<HashMap<Uuid, DataValue>>,
    #[cfg(feature = "body_uses")]
    signatures: RefCell<sign::Signatures>,
}

/// The new rows of a table. A row is one allocation from here to the import: its keys, `at`, and its values.
#[derive(Default)]
struct Sheet {
    rows: Vec<Vec<DataValue>>,
    /// Whether the rows are in the order of their keys, and no key comes twice.
    is_settled: bool,
}

impl Sheet {
    /// Sorts the rows. The same row may have come twice, and stays once. Returns two that have one key and differ, since
    /// one of the two would be lost.
    fn settle(&mut self, keys: usize) -> Option<[Vec<DataValue>; 2]> {
        if self.is_settled {
            return None;
        }
        self.rows.sort_by(|a, b| a[..keys].cmp(&b[..keys]));
        let mut differ = None;
        self.rows.dedup_by(|row, before| {
            let is_same = row[..keys] == before[..keys];
            if is_same && row != before && differ.is_none() {
                differ = Some([before.clone(), row.clone()]);
            }
            is_same
        });
        self.is_settled = differ.is_none();
        differ
    }
}

impl<'d> ParsedRows<'d> {
    /// `db`: where the crate will be stored.
    pub(super) fn new(db: &'d Db<MemStorage>) -> Result<Self, TransformError> {
        let tables = crate_tables()?
            .iter()
            .map(|table| (table.name.clone(), (table.clone(), Sheet::default())));
        Ok(Self {
            db,
            open: RefCell::new(tables.collect()),
            compared: RefCell::default(),
            names: RefCell::default(),
            #[cfg(feature = "body_uses")]
            signatures: RefCell::default(),
        })
    }

    /// Compares tables that have all their rows with the stored ones, and drops every row that is stored already. So the
    /// rows of a large crate are not all held at once. The row of the crate has to be there. A row that is put into
    /// one of these tables later is an error.
    pub(super) fn complete<T: AsRef<str>>(&self, tables: &[T]) -> Result<(), TransformError> {
        let mut compared = self.compared.borrow_mut();
        let compared = match &mut *compared {
            Some(compared) => compared,
            none => {
                self.settle(CrateContextSchema::SCHEMA.relation)?;
                let (namespace, replaced) = replaced_crates(self.db, &self.open.borrow())?;
                none.insert(Comparison::new(self.db, namespace, replaced)?)
            }
        };
        for name in tables.iter().map(AsRef::as_ref) {
            self.settle(name)?;
            let table = self.open.borrow_mut().remove(name);
            let (table, sheet) = table.ok_or_else(|| no_table(name))?;
            if let (1, Ok(place)) = (table.keys.len(), table.place_of("name")) {
                let mut names = self.names.borrow_mut();
                for row in &sheet.rows {
                    names.insert(first_id(row)?, row[place].clone());
                }
            }
            #[cfg(feature = "body_uses")]
            self.signatures.borrow_mut().add(&table, &sheet.rows);
            compared.add(self.db, table, sheet.rows)?;
        }
        Ok(())
    }

    /// Puts the rows of a table in order. Two rows with one key are an error.
    fn settle(&self, table: &str) -> Result<(), TransformError> {
        let mut tables = self.open.borrow_mut();
        let (table, sheet) = tables.get_mut(table).ok_or_else(|| no_table(table))?;
        let Some(rows) = sheet.settle(table.keys.len()) else {
            return Ok(());
        };
        let table = table.clone();
        let names = Names {
            open: &tables,
            compared: &self.names.borrow(),
        };
        Err(two_contents(&names, table, &rows))
    }

    /// Some columns of all rows of a table, in the order of the keys. No row can be put before the iterator is dropped.
    pub(super) fn values<const N: usize>(
        &self,
        table: &str,
        columns: [&str; N],
    ) -> Result<impl Iterator<Item = [DataValue; N]>, TransformError> {
        self.settle(table)?;
        let tables = self.open.borrow();
        let (table, sheet) = tables.get(table).ok_or_else(|| no_table(table))?;
        let mut places = [0; N];
        for (place, column) in places.iter_mut().zip(columns) {
            *place = table.place_of(column)?;
        }
        let count = sheet.rows.len();
        let name = table.name.clone();
        let rows = Ref::map(tables, |tables| &tables[&name].1.rows);
        Ok((0..count).map(move |at| places.map(|place| rows[at][place].clone())))
    }
}

/// The same row may come twice. Another one with its key is an error, which [`Sheet::settle`] finds.
impl PutRow for ParsedRows<'_> {
    fn put_row<C: AsRef<str>>(
        &self,
        table: &str,
        row: impl IntoIterator<Item = (C, DataValue)>,
    ) -> Result<(), TransformError> {
        let mut tables = self.open.borrow_mut();
        let (table, sheet) = tables.get_mut(table).ok_or_else(|| no_table(table))?;
        sheet.rows.push(table.lay_out(row)?);
        sheet.is_settled = false;
        Ok(())
    }
}

/// Describes two rows by their key, their names and the columns in which they differ.
fn two_contents(names: &Names, table: Table, rows: &[Vec<DataValue>; 2]) -> TransformError {
    let key = &rows[0][..table.keys.len()];
    let rows = [&rows[0], &rows[1]].map(|row| table.vals_of(row));
    let describe = |column: &String, value: &DataValue| {
        let text: String = match value {
            DataValue::Uuid(id) => id.0.to_string(),
            other => other.to_string().chars().take(200).collect(),
        };
        match names.of(value) {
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
    let package = names.open.get(CrateContextSchema::SCHEMA.relation);
    let package = package.and_then(|(_, crates)| names.of(crates.rows.first()?.first()?));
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

/// See [`ParsedRows`].
struct Names<'a> {
    open: &'a Tables,
    compared: &'a HashMap<Uuid, DataValue>,
}

impl Names<'_> {
    /// The name of the item or package with this ID, if its row is there already.
    fn of(&self, id: &DataValue) -> Option<String> {
        let compared = |id| self.compared.get(&id)?.get_str().map(str::to_string);
        if let Some(name) = first_id(std::slice::from_ref(id)).ok().and_then(compared) {
            return Some(name);
        }
        let mut tables = self
            .open
            .values()
            .filter(|(table, _)| table.keys.len() == 1);
        tables.find_map(|(table, sheet)| {
            let name = table.place_of("name").ok()?;
            let row = sheet.rows.iter().find(|row| row[0] == *id)?;
            row[name].get_str().map(str::to_string)
        })
    }
}

fn no_table(name: &str) -> TransformError {
    let is_known = crate_tables().is_ok_and(|tables| tables.iter().any(|table| table.name == name));
    TransformError::SchemaValidation(match is_known {
        true => format!("the table `{name}` was compared before it had all its rows"),
        false => format!("no table `{name}` for parsed crates"),
    })
}

/// What has to be written to make the rows of one crate in `db` equal to those in `parsed`, which holds
/// only that crate.
pub(super) fn compare_crate(parsed: ParsedRows) -> Result<CrateUpdate, TransformError> {
    let left: Vec<_> = parsed.open.borrow().keys().cloned().collect();
    for table in &left {
        parsed.settle(table)?;
    }
    let is_link = |table: &String| LINK_TABLES.contains(&table.as_str());
    let (links, tables): (Vec<_>, Vec<_>) = left.into_iter().partition(is_link);
    parsed.complete(&tables)?;
    // The links are last: one stays for now if its source does.
    parsed.complete(&links)?;
    let compared = parsed.compared.into_inner();
    Ok(compared.expect("made for the first table").finish())
}

/// Removes every row of a crate.
pub fn remove_crate(db: &Db<MemStorage>, namespace: Uuid) -> Result<CrateChange, TransformError> {
    let parsed = ParsedRows::new(db)?;
    let comparison = Comparison::new(db, namespace, BTreeSet::from([namespace]))?;
    parsed.compared.replace(Some(comparison));
    compare_crate(parsed)?.write(db)
}

/// The differences of the tables that were compared.
struct Comparison {
    namespace: Uuid,
    /// The stored crates that this one takes the place of.
    replaced: BTreeSet<Uuid>,
    /// The stored lists that do not stay as they are.
    stored: StoredCrates,
    /// The lists in their place.
    lists: Rows,
    ids: Vec<Uuid>,
    /// IDs that a table no longer has. Another one can have them.
    gone: BTreeSet<Uuid>,
    change: CrateChange,
    writes: BTreeMap<String, NamedRows>,
}

impl Comparison {
    fn new(
        db: &Db<MemStorage>,
        namespace: Uuid,
        replaced: BTreeSet<Uuid>,
    ) -> Result<Self, TransformError> {
        StoredCrates::check(db, &replaced)?;
        Ok(Self {
            namespace,
            stored: StoredCrates::default(),
            lists: Rows::new(),
            ids: Vec::new(),
            gone: BTreeSet::new(),
            change: CrateChange {
                crates: replaced.iter().copied().chain([namespace]).collect(),
                ..CrateChange::default()
            },
            writes: BTreeMap::new(),
            replaced,
        })
    }

    /// Takes the new rows of a table, in the order of their keys.
    fn add(
        &mut self,
        db: &Db<MemStorage>,
        table: Table,
        mut new: Vec<Vec<DataValue>>,
    ) -> Result<(), TransformError> {
        let mut stored = StoredCrates::default();
        for namespace in &self.replaced {
            stored.add_lists(db, *namespace, &[&table.name])?;
        }
        let stored_ids = stored.ids_in.remove(table.name.as_str());
        let stored_ids = stored_ids.unwrap_or_default();
        if LINK_TABLES.contains(&table.name.as_str()) {
            self.ids.sort_unstable();
            self.ids.dedup();
            for row in table.read_in_order(db, &stored_ids) {
                let row = row?;
                if self.ids.binary_search(&first_id(&row)?).is_ok() {
                    new.push(table.with_time(row, "ASSERT"));
                }
            }
        }
        let mut ids: Vec<_> = new.iter().map(|row| first_id(row)).try_collect()?;
        ids.sort_unstable();
        ids.dedup();
        let gone = stored_ids.iter().copied();
        let gone = gone.filter(|id| ids.binary_search(id).is_err());
        self.gone.extend(gone);
        if !ids.is_empty() {
            let key = vec![uuid_value(self.namespace), table.name.as_str().into()];
            let list = ids.iter().copied().map(uuid_value).collect();
            let list = vec![DataValue::List(list)];
            if stored.lists.get(&key) == Some(&list) {
                stored.lists.remove(&key);
            } else {
                self.lists.insert(key, list);
            }
            self.ids.extend(ids);
        }
        self.stored.lists.append(&mut stored.lists);
        let hash = table.place_of("tracking_hash").ok();
        let is_files = table.name == FileModuleNodeSchema::SCHEMA.relation;
        let change = &mut self.change;
        let old = table.read_in_order(db, &stored_ids);
        let rows = table.changes(old, new, |before, after| {
            if let (Some(hash), Some(before), Some(after)) = (hash, before, after)
                // The stored row has no `at`.
                && before[hash - 1] != after[hash]
            {
                change.items.insert(first_id(after)?);
            }
            if is_files {
                note_file(&table, before, after, &mut change.files)?;
            }
            Ok(())
        })?;
        change.rows += rows.len();
        if !rows.is_empty() {
            let rows = NamedRows::new(table.headers(), rows);
            self.writes.insert(table.name, rows);
        }
        Ok(())
    }

    fn finish(self) -> CrateUpdate {
        let Self {
            stored,
            lists,
            mut ids,
            mut gone,
            mut change,
            mut writes,
            ..
        } = self;
        ids.sort_unstable();
        gone.retain(|id| ids.binary_search(id).is_err());
        change.removed = gone;
        change.rows += stored.push_changes(lists, &mut writes);
        change.is_seen_by_others = is_seen_by_others(&writes);
        CrateUpdate { change, writes }
    }
}

fn uuid_value(id: Uuid) -> DataValue {
    DataValue::Uuid(UuidWrapper(id))
}

/// Which IDs some stored crates have, and in which tables.
#[derive(Default)]
struct StoredCrates {
    /// The rows of [`CrateIds`].
    lists: Rows,
    ids_in: BTreeMap<&'static str, BTreeSet<Uuid>>,
}

impl StoredCrates {
    const KEYS: [&'static str; 2] = ["namespace", "relation"];
    const VALS: [&'static str; 1] = ["ids"];

    fn read(db: &Db<MemStorage>, crates: &BTreeSet<Uuid>) -> Result<Self, TransformError> {
        Self::check(db, crates)?;
        let tables = crate_tables()?.iter().map(|table| table.name.as_str());
        let tables = tables.collect_vec();
        let mut stored = Self::default();
        for namespace in crates {
            stored.add_lists(db, *namespace, &tables)?;
        }
        Ok(stored)
    }

    /// A crate that is not stored has no IDs. One that is stored without a list is an error: its rows would stay forever.
    fn check(db: &Db<MemStorage>, crates: &BTreeSet<Uuid>) -> Result<(), TransformError> {
        let script = format!(
            "wanted[namespace] <- $ids\n\
             ?[namespace, relation] := wanted[namespace], *{} {{ namespace, relation }}",
            CrateIds::RELATION
        );
        let mut found = BTreeSet::new();
        for row in query(db, &script, ids_param(crates))? {
            found.insert(first_id(&row)?);
            known_table(&row)?;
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
        Ok(())
    }

    /// Takes a row of [`CrateIds`].
    fn add_list(&mut self, mut row: Vec<DataValue>) -> Result<(), TransformError> {
        let ids_here = self.ids_in.entry(known_table(&row)?).or_default();
        for id in row[2].get_slice().ok_or_else(|| unexpected_list(&row))? {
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
        let mut found = Self::default();
        found.add_lists(db, namespace, tables)?;
        Ok(found)
    }

    fn add_lists(
        &mut self,
        db: &Db<MemStorage>,
        namespace: Uuid,
        tables: &[&str],
    ) -> Result<(), TransformError> {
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
        for row in query(db, &script, keys)? {
            self.add_list(row)?;
        }
        Ok(())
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

/// The table that a row of [`CrateIds`] is about.
fn known_table(row: &[DataValue]) -> Result<&'static str, TransformError> {
    let name = row[1].get_str().ok_or_else(|| unexpected_list(row))?;
    let mut known = crate_tables()?.iter().map(|table| table.name.as_str());
    let table = known.find(|known| *known == name);
    table.ok_or_else(|| no_table(name))
}

fn unexpected_list(row: &[DataValue]) -> TransformError {
    let name = CrateIds::RELATION;
    TransformError::Database(format!("unexpected row in `{name}`: {row:?}"))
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
    tables: &Tables,
) -> Result<(Uuid, BTreeSet<Uuid>), TransformError> {
    let context = CrateContextSchema::SCHEMA.relation;
    let (table, crates) = tables.get(context).ok_or_else(|| no_table(context))?;
    let root = |vals: &[DataValue]| {
        let text = table.text(vals, CrateContextSchema::SCHEMA.root_path())?;
        Ok::<_, TransformError>(PathBuf::from(text))
    };
    let [row] = &crates.rows[..] else {
        let found = crates.rows.len();
        return Err(TransformError::Transformation(format!(
            "expected one parsed crate, found {found}"
        )));
    };
    let (key, vals) = (&row[..table.keys.len()], table.vals_of(row));
    let new_root = root(vals)?;
    let mut replaced = BTreeSet::new();
    for (stored_key, stored) in table.all_rows(db)? {
        let stored_root = root(&stored)?;
        if stored_root != new_root {
            if stored_key != key {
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

/// Adds a file whose row changed to `files`, unless its text is the same.
fn note_file(
    table: &Table,
    before: Option<&[DataValue]>,
    after: Option<&[DataValue]>,
    files: &mut BTreeMap<Uuid, PathBuf>,
) -> Result<(), TransformError> {
    let hash = table.val_index(FileModuleNodeSchema::SCHEMA.file_hash())?;
    let before = before.map(|row| (row, &row[table.keys.len()..]));
    let after = after.map(|row| (row, table.vals_of(row)));
    if let (Some((_, old)), Some((_, new))) = (before, after)
        && old[hash] == new[hash]
    {
        return Ok(());
    }
    let path = |vals| table.text(vals, FileModuleNodeSchema::SCHEMA.file_path());
    match (before, after) {
        (_, Some((row, vals))) => drop(files.insert(first_id(row)?, path(vals)?.into())),
        // A new row with the same ID says where the file is now.
        (Some((row, vals)), None) => {
            files.entry(first_id(row)?).or_insert(path(vals)?.into());
        }
        (None, None) => {}
    }
    Ok(())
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
        Ok(self.split(self.read_starting_with(db, ids_param(ids))?))
    }

    /// The same rows in the order of their keys, each in one piece, its values after its keys. Only some are read at a
    /// time, because Cozo has each row of a result twice.
    fn read_in_order(
        &self,
        db: &Db<MemStorage>,
        ids: &BTreeSet<Uuid>,
    ) -> impl Iterator<Item = Result<Vec<DataValue>, TransformError>> {
        const IDS_AT_ONCE: usize = 2000;
        // Cozo has another order of IDs than `Uuid`.
        let mut ids = ids.iter().copied().map(uuid_value).sorted_unstable();
        let mut rows = Vec::new().into_iter();
        std::iter::from_fn(move || {
            while rows.len() == 0 && ids.len() > 0 {
                let some = ids.by_ref().take(IDS_AT_ONCE);
                let some = some.map(|id| DataValue::List(vec![id])).collect();
                let some = BTreeMap::from([("ids".to_string(), DataValue::List(some))]);
                match self.read_starting_with(db, some) {
                    Ok(found) => rows = found.into_iter(),
                    Err(error) => return Some(Err(error)),
                }
            }
            rows.next().map(Ok)
        })
    }

    /// `ids`: see [`ids_param`].
    fn read_starting_with(
        &self,
        db: &Db<MemStorage>,
        ids: BTreeMap<String, DataValue>,
    ) -> Result<Vec<Vec<DataValue>>, TransformError> {
        let columns = self.columns();
        let script = format!(
            "wanted[{id}] <- $ids\n?[{columns}] := wanted[{id}], *{name} {{ {columns} @ 'NOW' }}",
            id = self.keys[0],
            name = self.name,
        );
        let mut rows = query(db, &script, ids)?;
        let keys = self.keys.len();
        rows.sort_by(|a, b| a[..keys].cmp(&b[..keys]));
        Ok(rows)
    }

    fn split(&self, rows: Vec<Vec<DataValue>>) -> Rows {
        rows.into_iter()
            .map(|mut key| {
                let vals = key.split_off(self.keys.len());
                (key, vals)
            })
            .collect()
    }

    /// Puts the values of a new row in the order of [`Table::headers`]. The types are checked here because Cozo would
    /// find a wrong one only when the whole crate is written, and not name the column.
    fn lay_out<C: AsRef<str>>(
        &self,
        row: impl IntoIterator<Item = (C, DataValue)>,
    ) -> Result<Vec<DataValue>, TransformError> {
        let invalid = |text: String| Err(TransformError::SchemaValidation(text));
        // No column has the type of `Bot`, so it marks the values that are missing.
        let mut cells = vec![DataValue::Bot; self.types.len() + 1];
        cells[self.keys.len()] = "ASSERT".into();
        for (column, value) in row {
            let column = column.as_ref();
            let cell = &mut cells[self.place_of(column)?];
            if *cell != DataValue::Bot {
                return invalid(format!("`{}.{column}` is given twice", self.name));
            }
            *cell = value;
        }
        let columns = self.keys.iter().chain(&self.vals).zip(&self.types);
        let places = (0..cells.len()).filter(|place| *place != self.keys.len());
        for (place, (column, column_type)) in places.zip(columns) {
            let cell = &cells[place];
            if !has_type(cell, column_type) {
                let found = Some(cell).filter(|cell| **cell != DataValue::Bot);
                return invalid(format!(
                    "`{}.{column}` must be `{column_type}`, found {found:?}",
                    self.name
                ));
            }
        }
        Ok(cells)
    }

    /// The columns of a new row.
    fn headers(&self) -> Vec<String> {
        let at = std::iter::once("at".to_string());
        let keys = self.keys.iter().cloned();
        keys.chain(at).chain(self.vals.iter().cloned()).collect()
    }

    /// Where a column is in a new row.
    fn place_of(&self, column: &str) -> Result<usize, TransformError> {
        match self.keys.iter().position(|key| key == column) {
            Some(place) => Ok(place),
            None => Ok(self.keys.len() + 1 + self.val_index(column)?),
        }
    }

    /// The values of a new row, without its keys.
    fn vals_of<'r>(&self, row: &'r [DataValue]) -> &'r [DataValue] {
        &row[self.keys.len() + 1..]
    }

    /// Makes a new row of a stored one. `at` is `ASSERT` or `RETRACT`.
    fn with_time(&self, mut stored: Vec<DataValue>, at: &str) -> Vec<DataValue> {
        stored.insert(self.keys.len(), at.into());
        stored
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

    /// The rows that turn `old` into `new`, both in the order of their keys. Calls `note` with each row that is gone, new or
    /// changed: how it is stored, and how it is now.
    fn changes(
        &self,
        old: impl Iterator<Item = Result<Vec<DataValue>, TransformError>>,
        new: Vec<Vec<DataValue>>,
        mut note: impl FnMut(Option<&[DataValue]>, Option<&[DataValue]>) -> Result<(), TransformError>,
    ) -> Result<Vec<Vec<DataValue>>, TransformError> {
        let keys = self.keys.len();
        let mut old = old.peekable();
        let mut gone = Vec::new();
        let mut rows = Vec::new();
        for row in new {
            // An error is taken too, and returned.
            let is_later = |before: &Result<Vec<DataValue>, _>| {
                before
                    .as_ref()
                    .is_ok_and(|before| before[..keys] > row[..keys])
            };
            let mut before = None;
            while before.is_none()
                && let Some(next) = old.next_if(|before| !is_later(before)).transpose()?
            {
                match next[..keys] == row[..keys] {
                    true => before = Some(next),
                    false => gone.push(next),
                }
            }
            let is_same = before
                .as_ref()
                .is_some_and(|before| before[keys..] == *self.vals_of(&row));
            if !is_same {
                note(before.as_deref(), Some(&row))?;
                rows.push(row);
            }
        }
        for before in gone.into_iter().map(Ok).chain(old) {
            let before = before?;
            note(Some(&before), None)?;
            rows.push(self.with_time(before, "RETRACT"));
        }
        Ok(rows)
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
            Some((item, len)) if !len.ends_with([']', ')']) => (item, Some(len)),
            _ => (list, None),
        };
        return matches!(value, DataValue::List(values)
            if len.is_none_or(|len| len == values.len().to_string())
                && values.iter().all(|value| has_type(value, item)));
    }
    let tuple = column_type
        .strip_prefix('(')
        .and_then(|tuple| tuple.strip_suffix(')'));
    if let Some(tuple) = tuple {
        let mut depth = 0;
        let types = tuple.split(|c| {
            depth += i32::from("([".contains(c)) - i32::from(")]".contains(c));
            c == ',' && depth == 0
        });
        let types: Vec<_> = types.collect();
        return matches!(value, DataValue::List(values)
            if values.len() == types.len()
                && values.iter().zip(types).all(|(value, of)| has_type(value, of)));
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
    fn tuples_have_the_type_of_each_part() {
        let list = |values: Vec<DataValue>| DataValue::List(values);
        let places = |place: Vec<DataValue>| list(vec![list(place)]);
        let row = |name: DataValue, place| list(vec![list(vec![name, places(place)])]);
        let of = "[(String,[[Int;2]])]";
        let place = || vec![1.into(), 2.into()];
        assert!(has_type(&row("a".into(), place()), of));
        assert!(!has_type(&row(1.into(), place()), of));
        assert!(!has_type(&row("a".into(), vec![1.into()]), of));
        assert!(!has_type(&list(vec![list(vec!["a".into()])]), of));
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
        let db = Db::new(MemStorage::default()).expect("a database");
        let rows = ParsedRows::new(&db).expect("the tables of the schema");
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
        let db = Db::new(MemStorage::default()).expect("a database");
        let rows = ParsedRows::new(&db).expect("the tables of the schema");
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
        rows.settle(table).expect("one row");
        rows.put_row(table, row(true)).expect("another content");
        let error = rows.settle(table).expect_err("two contents");
        let error = error.to_string();
        assert!(
            error.contains(table) && error.contains("is_mutable"),
            "{error}"
        );
        assert!(!error.contains("lifetime"), "{error}");
    }

    #[test]
    fn only_rows_that_differ_are_written() {
        let tables = crate_tables().expect("the tables of the schema");
        let table = tables.iter().find(|table| table.name == "reference_type");
        let table = table.expect("a table with one key and three values");
        let id = |id: u128| uuid_value(Uuid::from_u128(id));
        let stored =
            |key, is_mutable: bool| vec![id(key), DataValue::Null, is_mutable.into(), id(9)];
        let new = |key, is_mutable| table.with_time(stored(key, is_mutable), "ASSERT");

        let old = vec![
            stored(1, false),
            stored(2, false),
            stored(3, false),
            stored(5, true),
        ];
        let now = vec![new(2, false), new(3, true), new(4, false)];
        let mut noted = Vec::new();
        let old = old.into_iter().map(Ok);
        let rows = table.changes(old, now, |before, after| {
            let key = first_id(before.or(after).expect("a row"))?;
            noted.push((key.as_u128(), before.is_some(), after.is_some()));
            Ok(())
        });
        let gone = |key, is_mutable| table.with_time(stored(key, is_mutable), "RETRACT");
        let expected = vec![new(3, true), new(4, false), gone(1, false), gone(5, true)];
        assert_eq!(rows.expect("changes"), expected);
        let expected = [
            (3, true, true),
            (4, false, true),
            (1, true, false),
            (5, true, false),
        ];
        assert_eq!(noted, expected);
        assert_eq!(table.headers()[..2], ["type_id", "at"]);
    }

    fn database() -> Db<MemStorage> {
        let db = Db::new(MemStorage::default()).expect("a database");
        db.initialize().expect("an empty database");
        create_schema_all(&db).expect("the tables of the schema");
        db
    }

    fn put_package(rows: &ParsedRows, id: &DataValue) {
        let context = CrateContextSchema::SCHEMA;
        let package = [
            (context.id(), id.clone()),
            (context.name(), "lamp".into()),
            (context.version(), "0.1.0".into()),
            (context.namespace(), id.clone()),
            (context.root_path(), "/lamp".into()),
            (context.files(), DataValue::List(Vec::new())),
            (context.inputs_hash(), DataValue::Null),
        ];
        rows.put_row(context.relation, package)
            .expect("the package");
    }

    #[test]
    fn a_row_after_the_comparison_is_refused() {
        let db = database();
        let rows = ParsedRows::new(&db).expect("the tables of the schema");
        let id = uuid_value(Uuid::from_u128(1));
        put_package(&rows, &id);
        let link = [("module_id", id.clone()), ("path", "lamp".into())];
        rows.complete(&["module_at"]).expect("no rows so far");
        let error = rows.put_row("module_at", link).expect_err("too late");
        let expected = "the table `module_at` was compared before it had all its rows";
        assert!(error.to_string().contains(expected), "{error}");
        rows.complete(&["module_at"]).expect_err("only once");
    }

    #[test]
    fn stored_rows_come_in_the_order_of_new_ones() {
        let db = database();
        let tables = crate_tables().expect("the tables of the schema");
        let table = tables.iter().find(|table| table.name == "reference_type");
        let table = table.expect("a table with one key and three values");
        // More than are read at once, and with bits where Cozo and `Uuid` compare differently.
        let ids: BTreeSet<_> = (1..=4500_u128)
            .map(|id| Uuid::from_u128(id << 96 | (4500 - id) << 64))
            .collect();
        let row = |id: &Uuid| {
            let id = uuid_value(*id);
            vec![id.clone(), DataValue::Null, false.into(), id]
        };
        let mut new = ids.iter().map(|id| table.with_time(row(id), "ASSERT"));
        let new = Sheet {
            rows: new.by_ref().collect(),
            is_settled: false,
        };
        let rows = NamedRows::new(table.headers(), new.rows.clone());
        db.import_relations(BTreeMap::from([(table.name.clone(), rows)]))
            .expect("rows that fit");

        let mut sorted = new;
        assert!(sorted.settle(1).is_none());
        let stored: Vec<_> = table
            .read_in_order(&db, &ids)
            .try_collect()
            .expect("the stored rows");
        let expected = sorted
            .rows
            .iter()
            .map(|row| [&row[..1], &row[2..]].concat());
        assert!(stored.iter().cloned().eq(expected));
        let stored = stored.into_iter().map(Ok);
        let changes = table.changes(stored, sorted.rows, |_, _| panic!("a change"));
        assert_eq!(changes.expect("no error"), Vec::<Vec<DataValue>>::new());
    }

    #[test]
    fn two_items_with_one_key_are_named() {
        let db = database();
        let [lamp, glow, package] = [1, 2, 3].map(|id| uuid_value(Uuid::from_u128(id)));
        let text = |text: &str| DataValue::from(text);
        let rows = ParsedRows::new(&db).expect("the tables of the schema");
        put_package(&rows, &package);
        let put = |table: &str, row: &[(&str, DataValue)]| rows.put_row(table, row.iter().cloned());
        // The table of the owner is compared before the one with the fault.
        let tables = crate_tables().expect("the tables of the schema");
        let owners = tables.iter().find(|table| table.name == "enum");
        let owners = owners.expect("the table of enums");
        let columns = owners.keys.iter().chain(&owners.vals).zip(&owners.types);
        let owner = columns.map(|(column, column_type)| {
            let value = match column_type.as_str() {
                "Uuid" => lamp.clone(),
                "String" => text("lamp"),
                "Bool" => false.into(),
                "Int" => 0.into(),
                "Bytes" => DataValue::Bytes(Vec::new()),
                "[Int; 2]" | "[Int;2]" => DataValue::List(vec![0.into(), 0.into()]),
                "[Uuid]" => DataValue::List(Vec::new()),
                _ => DataValue::Null,
            };
            (column.as_str(), value)
        });
        put("enum", &owner.collect_vec()).expect("the owner");
        rows.complete(&["enum"]).expect("nothing is stored yet");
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
        put_variant("Far").expect("another content");
        let error = rows.settle("variant").expect_err("two contents");
        assert_eq!(
            error.to_string(),
            "package `lamp`: two items have one key in the table `variant`, \
             id 00000000-0000-0000-0000-000000000002, owner_id 00000000-0000-0000-0000-000000000001 (`lamp`): \
             one with name \"Near\", the other with name \"Far\". \
             This is a fault in ploke; storing the package would lose one of them"
        );
    }
}
