use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::{ops::Deref, panic::Location};

use crate::NodeType;
use crate::QueryResult;
use crate::bm25_index::{DocMeta, TOKENIZER_VERSION};
use crate::error::DbError;
use crate::get_by_id::NodePaths;
use crate::helpers::assoc_owner;
use crate::item_docs::{all_docs, docs_of};
use crate::item_text::{items_of_type, items_with_texts, place_in_file};
use crate::multi_embedding::db_ext::{
    ABOVE_WANTED_RULES, COMPUTE_ONCE, EmbeddingExt, METHOD_NODE_ANCESTOR_RULE,
    MODULES_IN_FILES_RULES, PendingItem, VectorOfText,
};
use crate::multi_embedding::hnsw_ext::HnswExt;
use crate::multi_embedding::schema::{EmbeddingSetExt as _, EmbeddingVector};
use crate::multi_embedding::vector_index::{VectorIndex, is_index_table};
use crate::observability::OWN_TABLES;
use crate::result::get_pos;
use cozo::{DataValue, Db, MemStorage, NamedRows, ScriptMutability, UuidWrapper, Vector};
use itertools::Itertools;
use lazy_static::lazy_static;
use ploke_core::{EmbeddingData, FileData, ItemText, MadeItem, TrackingHash, file_hash::FileHash};
use ploke_error::Error as PlokeError;
use ploke_transform::error::TransformError;
use ploke_transform::schema::crate_node::{CrateIds, WorkspaceMetadataSchema};
use ploke_transform::schema::data_format::{DATA_FORMAT, DATA_FORMAT_TABLE};
use ploke_transform::schema::meta::Bm25MetaSchema;
use ploke_transform::transform::{CrateChange, link_packages, remove_crate, rows_of_crate};
use serde::{Deserialize, Serialize};
use syn_parser::parser::nodes::{AnyNodeId, ToCozoUuid};
use tracing::{debug, info, instrument, trace, warn};
use uuid::Uuid;

// cfg items

use ploke_core::embeddings::{
    EmbRelName, EmbeddingDType, EmbeddingModelId, EmbeddingProviderSlug, EmbeddingSet,
    EmbeddingShape,
};

pub(crate) const TRACKING_HASH_TARGET: &str = "tracking-hash";

lazy_static! {
    static ref DEFAULT_EMBEDDING_SET: EmbeddingSet = EmbeddingSet::new(
        EmbeddingProviderSlug::new_from_str("local"),
        EmbeddingModelId::new_from_str("sentence-transformers/all-MiniLM-L6-v2"),
        EmbeddingShape::new_dims_default(384)
    );
}

// end cfg items

pub const HNSW_SUFFIX: &str = ":hnsw_idx";
pub const ACTIVE_EMBEDDING_SET_REL: &str = "active_embedding_set";

/// The paths in the columns `file_path`, `canon_path` and `name` of each row.
fn node_paths(result: &QueryResult) -> Result<Vec<NodePaths>, DbError> {
    let canon_column = get_pos(&result.headers, "canon_path")?;
    result
        .row_refs()
        .map(|row| {
            let module = row.data_value(canon_column)?;
            let module = module.get_slice().ok_or_else(|| {
                DbError::Cozo(format!(
                    "Expected canon_path to be a list, found {module:?}"
                ))
            })?;
            let module = module.iter().filter_map(|part| part.get_str()).join("::");
            Ok(NodePaths {
                file: row.get("file_path")?,
                canon: format!("{module}::{}", row.get::<String>("name")?),
            })
        })
        .collect()
}

/// Reason an embedding set was chosen during restore.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoredEmbeddingSet {
    /// Chosen because metadata recorded it as the active set when the backup was taken.
    FromMetadata,
    /// Chosen because it was the first populated set discovered in the restored DB.
    FirstPopulated,
}

/// Main database connection and query interface
// TODO:refactor:database improve state handling for active_embedding_set
// JL, 2025-12-06
// - [ ] Change the active_embedding_set to an option, and when we add ways to remove embeddings,
// ensure the active_embedding_set is changed to None.
// - [ ] Add an error type for when an embedding set is not found
// - [ ] Add convenience methods to map the option onto an error when we expect the
// active_embedding_set to be Some but find None, so we can ergonomically handle unwraps.
#[derive(Debug)]
pub struct Database {
    db: Db<MemStorage>,
    pub active_embedding_set: Arc<RwLock<EmbeddingSet>>,
}

#[derive(Debug, Clone, Copy)]
pub struct QueryContext {
    pub name: &'static str,
    pub script: &'static str,
}

impl QueryContext {
    pub const fn new(name: &'static str, script: &'static str) -> Self {
        Self { name, script }
    }
}

#[derive(Deserialize)]
struct CrateRow {
    name: String,
    id: String, // the UUID already arrives as a string
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrateContextRow {
    pub id: Uuid,
    pub name: String,
    pub namespace: Uuid,
    pub root_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamespaceInventory {
    pub crate_context: CrateContextRow,
    pub file_module_owner_ids: BTreeSet<Uuid>,
    pub descendant_ids: BTreeSet<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamespaceRemovalResult {
    pub removed_namespace: Uuid,
    pub removed_crate_name: String,
    pub removed_root_path: String,
    pub removed_descendant_ids: BTreeSet<Uuid>,
    pub removed_file_module_owner_ids: BTreeSet<Uuid>,
    pub removed_workspace_member: bool,
    pub hnsw_invalidated: bool,
    pub bm25_invalidated: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RelationExportRows {
    pub relation: String,
    pub key_fields: Vec<String>,
    pub val_fields: Vec<String>,
    pub rows: Vec<Vec<DataValue>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NamespaceExportArtifact {
    pub namespace: Uuid,
    pub crate_context: CrateContextRow,
    pub file_module_owner_ids: BTreeSet<Uuid>,
    pub descendant_ids: BTreeSet<Uuid>,
    pub workspace_members: Vec<String>,
    pub relation_exports: Vec<RelationExportRows>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamespaceImportConflictReport {
    pub duplicate_namespace: Option<Uuid>,
    pub duplicate_crate_name: Option<String>,
    pub duplicate_root_path: Option<String>,
    pub workspace_root_mismatch: Option<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamespaceImportResult {
    pub imported_namespace: Uuid,
    pub imported_crate_name: String,
    pub imported_root_path: String,
    pub imported_descendant_ids: BTreeSet<Uuid>,
    pub imported_file_module_owner_ids: BTreeSet<Uuid>,
    pub workspace_member_added: bool,
    pub hnsw_invalidated: bool,
    pub bm25_invalidated: bool,
}

#[derive(Debug)]
pub enum NamespaceImportError {
    Conflict(NamespaceImportConflictReport),
    Db(DbError),
}

impl From<DbError> for NamespaceImportError {
    fn from(value: DbError) -> Self {
        Self::Db(value)
    }
}

impl std::ops::Deref for Database {
    type Target = Db<MemStorage>;

    fn deref(&self) -> &Self::Target {
        &self.db
    }
}

pub trait ImmutQuery {
    fn raw_query(&self, query: &str) -> Result<NamedRows, DbError>;
}

impl ImmutQuery for Database {
    fn raw_query(&self, query: &str) -> Result<NamedRows, DbError> {
        self.run_script(query, BTreeMap::new(), cozo::ScriptMutability::Immutable)
            .map_err(DbError::from)
    }
}

/// The current row of `workspace_metadata` for one workspace, by column.
struct WorkspaceRow(BTreeMap<String, DataValue>);

impl WorkspaceRow {
    const MEMBERS: &'static str = "members";
    const LEFT_OUT: &'static str = "left_out";

    fn columns() -> Vec<String> {
        let schema = &WorkspaceMetadataSchema::SCHEMA;
        let columns = schema.keys().chain(schema.vals());
        columns.map(|column| column.to_string()).collect()
    }

    fn from_values(values: Vec<DataValue>) -> Self {
        Self(Self::columns().into_iter().zip(values).collect())
    }

    /// The rows as a table to export or write.
    fn table(rows: Vec<Self>) -> RelationExportRows {
        let schema = &WorkspaceMetadataSchema::SCHEMA;
        let rows = rows.into_iter().map(|Self(mut row)| {
            let columns = Self::columns().into_iter();
            columns.filter_map(|column| row.remove(&column)).collect()
        });
        RelationExportRows {
            relation: schema.relation.to_string(),
            key_fields: schema.keys().map(|column| column.to_string()).collect(),
            val_fields: schema.vals().map(|column| column.to_string()).collect(),
            rows: rows.collect(),
        }
    }

    fn root(&self) -> Result<String, DbError> {
        to_string(&self.0["root_path"])
    }

    fn roots_in(&self, column: &str) -> Result<BTreeSet<String>, DbError> {
        Ok(to_string_list(&self.0[column])?.into_iter().collect())
    }

    /// Puts the crate among the loaded members or among those left out, and takes it from the other list.
    fn move_to(&mut self, column: &'static str, crate_root: &str) -> Result<(), DbError> {
        for list in [Self::MEMBERS, Self::LEFT_OUT] {
            let mut roots = self.roots_in(list)?;
            match list == column {
                true => roots.insert(crate_root.to_string()),
                false => roots.remove(crate_root),
            };
            let roots = roots.into_iter().map(DataValue::from).collect();
            self.0.insert(list.to_string(), DataValue::List(roots));
        }
        Ok(())
    }
}

/// The tables of a database, without indices and the tables that belong to them.
fn table_names<S>(db: &Db<S>) -> Result<BTreeSet<String>, DbError>
where
    S: for<'s> cozo::Storage<'s>,
{
    let immutable = ScriptMutability::Immutable;
    let found = db.run_script("::relations", BTreeMap::new(), immutable)?;
    let names = found.rows.iter().map(|row| to_string(&row[0]));
    names
        .filter_ok(|name| !name.contains(':') && !is_index_table(name))
        .collect()
}

/// Opens a saved database. Cozo panics or makes a new file if this is no whole SQLite database, so that is checked first.
fn open_saved(path: &Path) -> Result<Db<cozo::SqliteStorage>, DbError> {
    let damaged = |reason: String| DbError::BackupDamaged {
        path: path.to_path_buf(),
        reason,
    };
    let mut header = [0; 100];
    let mut file = std::fs::File::open(path).map_err(|error| damaged(error.to_string()))?;
    std::io::Read::read_exact(&mut file, &mut header)
        .map_err(|_| damaged("it is too short".to_string()))?;
    if !header.starts_with(b"SQLite format 3\0") {
        return Err(damaged("it is no SQLite database".to_string()));
    }
    let page = match u16::from_be_bytes([header[16], header[17]]) {
        1 => 65536,
        size => u64::from(size),
    };
    let pages = u32::from_be_bytes([header[28], header[29], header[30], header[31]]);
    let expected = page * u64::from(pages);
    let found = file
        .metadata()
        .map_err(|error| damaged(error.to_string()))?;
    if found.len() != expected {
        return Err(damaged(format!(
            "it has {} bytes in place of {expected}",
            found.len()
        )));
    }
    Ok(cozo::new_cozo_sqlite(path)?)
}

/// A row for each column: name, whether it is in the key, place, type, whether it has a default.
fn columns_of<S>(db: &Db<S>, table: &str) -> Result<Vec<Vec<DataValue>>, DbError>
where
    S: for<'s> cozo::Storage<'s>,
{
    let script = format!("::columns {table}");
    let immutable = ScriptMutability::Immutable;
    Ok(db.run_script(&script, BTreeMap::new(), immutable)?.rows)
}

/// Whether this is a table for the vectors of an embedding set, by its name and its columns. The row of the set in
/// `embedding_set` does not tell: a vector index makes the table without it.
fn holds_vectors<S>(db: &Db<S>, table: &str) -> Result<bool, DbError>
where
    S: for<'s> cozo::Storage<'s>,
{
    let name = table.strip_prefix("emb_");
    let Some((_, dims)) = name.and_then(|name| name.rsplit_once('_')) else {
        return Ok(false);
    };
    let vector = format!("<F32;{dims}>");
    let expected = [
        ("node_id", true, "Uuid"),
        ("at", true, "Validity"),
        ("vector", false, vector.as_str()),
        ("embedding_set_id", false, "Int"),
    ];
    let columns = columns_of(db, table)?;
    Ok(columns.len() == expected.len()
        && columns.iter().zip(expected).all(|(column, expected)| {
            let (name, is_key, kind) = expected;
            column[0] == DataValue::from(name)
                && column[1] == DataValue::from(is_key)
                && column[3] == DataValue::from(kind)
        }))
}

/// Creates a table with these columns, as [`columns_of`] gives them.
fn create_table(
    db: &Db<MemStorage>,
    table: &str,
    columns: &[Vec<DataValue>],
) -> Result<(), DbError> {
    let mut parts = [Vec::new(), Vec::new()];
    for column in columns {
        let is_value = column[1] != DataValue::from(true);
        let column = format!("{}: {}", to_string(&column[0])?, to_string(&column[3])?);
        parts[usize::from(is_value)].push(column);
    }
    let [keys, values] = parts.map(|part| part.join(", "));
    let script = format!(":create {table} {{ {keys} => {values} }}");
    db.run_script(&script, BTreeMap::new(), ScriptMutability::Mutable)?;
    if columns_of(db, table)? != columns {
        // Cozo tells that a column has a default, and not which.
        return Err(DbError::Cozo(format!("cannot copy the columns of {table}")));
    }
    Ok(())
}

/// The number of what the rows of a database mean, if it has one.
fn format_of<S>(db: &Db<S>) -> Result<Option<i64>, DbError>
where
    S: for<'s> cozo::Storage<'s>,
{
    if !table_names(db)?.contains(DATA_FORMAT_TABLE) {
        return Ok(None);
    }
    let script = format!("?[format] := *{DATA_FORMAT_TABLE} {{ format @ 'NOW' }}");
    let found = db.run_script(&script, BTreeMap::new(), ScriptMutability::Immutable)?;
    match &found.rows[..] {
        [] => Ok(None),
        [row] => Ok(row[0].get_int()),
        rows => Err(DbError::Cozo(format!(
            "{} data formats in one database",
            rows.len()
        ))),
    }
}

/// Removes the vector indices and the tables that belong to them.
fn remove_indices<S>(db: &Db<S>) -> Result<(), DbError>
where
    S: for<'s> cozo::Storage<'s>,
{
    let mutable = ScriptMutability::Mutable;
    let found = db.run_script("::relations", BTreeMap::new(), mutable)?;
    let names = found.rows.iter().map(|row| to_string(&row[0]));
    let names = names.collect::<Result<Vec<_>, _>>()?;
    for index in names.iter().filter(|name| name.ends_with(HNSW_SUFFIX)) {
        db.run_script(&format!("::hnsw drop {index}"), BTreeMap::new(), mutable)?;
    }
    remove_tables(db, names.into_iter().filter(|name| is_index_table(name)))
}

fn remove_tables<S>(db: &Db<S>, tables: impl IntoIterator<Item = String>) -> Result<(), DbError>
where
    S: for<'s> cozo::Storage<'s>,
{
    let tables = tables.into_iter().join(", ");
    if !tables.is_empty() {
        let script = format!("::remove {tables}");
        db.run_script(&script, BTreeMap::new(), ScriptMutability::Mutable)?;
    }
    Ok(())
}

fn transform_failed(error: TransformError) -> DbError {
    DbError::QueryExecution(error.to_string())
}

/// Safely converts a Cozo DataValue to a Uuid.
pub fn to_uuid(val: &DataValue) -> Result<uuid::Uuid, DbError> {
    if let DataValue::Uuid(UuidWrapper(uuid)) = val {
        Ok(*uuid)
    } else {
        Err(DbError::Cozo(format!("Expected Uuid, found {:?}", val)))
    }
}

pub fn to_vector(val: &DataValue, embedding_set: &EmbeddingSet) -> Result<Vec<f64>, DbError> {
    let dims = embedding_set.dims();
    if let DataValue::Vec(Vector::F32(v)) = val {
        let real_v: Vec<f64> = v.into_iter().map(|i| *i as f64).collect_vec();
        Ok(real_v)
    } else {
        panic!();
    }
}

/// Safely converts a Cozo DataValue to a String.
pub fn to_string(val: &DataValue) -> Result<String, DbError> {
    if let DataValue::Str(s) = val {
        Ok(s.to_string())
    } else {
        Err(DbError::Cozo(format!("Expected String, found {:?}", val)))
    }
}

pub fn to_string_list(val: &DataValue) -> Result<Vec<String>, DbError> {
    if let DataValue::List(items) = val {
        items.iter().map(to_string).collect()
    } else {
        Err(DbError::Cozo(format!("Expected [String], found {:?}", val)))
    }
}

/// Safely converts a Cozo DataValue to a usize.
pub fn to_usize(val: &DataValue) -> Result<usize, DbError> {
    if let DataValue::Num(cozo::Num::Int(n)) = val {
        // Cozo stores numbers that can be i64, u64, or f64. Safest to try as i64 for span.
        usize::try_from(*n).map_err(|e| {
            DbError::Cozo(format!(
                "Could not convert Num::Int to i64 for usize: {:?}, original error {}",
                n, e
            ))
        })
    } else {
        Err(DbError::Cozo(format!("Expected Number, found {:?}", val)))
    }
}

/// Safely converts a Cozo DataValue to a usize.
pub fn to_u64(val: &DataValue) -> Result<u64, DbError> {
    if let DataValue::Num(cozo::Num::Int(n)) = val {
        // Cozo stores numbers that can be i64, u64, or f64. Safest to try as i64 for span.
        u64::try_from(*n).map_err(|e| {
            DbError::Cozo(format!(
                "Could not convert Num::Int to i64 for usize: {:?}, original error {}",
                n, e
            ))
        })
    } else {
        Err(DbError::Cozo(format!("Expected Number, found {:?}", val)))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TypedEmbedData {
    /// The items whose text is in a file.
    pub v: Vec<EmbeddingData>,
    /// The items that macro calls made.
    #[serde(default)]
    pub made: Vec<MadeItem>,
    /// The last item in the order of the query, where the next page starts.
    #[serde(default)]
    pub last_id: Option<Uuid>,
    pub ty: NodeType,
}

impl TypedEmbedData {
    pub fn len(&self) -> usize {
        self.v.len() + self.made.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn into_items(self) -> impl Iterator<Item = ItemText> {
        let made = self.made.into_iter().map(ItemText::Made);
        self.v.into_iter().map(ItemText::InFile).chain(made)
    }
}

#[derive(Debug, Clone)]
pub struct FileInfo {
    module_name: String,
    module_id: Uuid,
    crate_name: String,
    namespace: Uuid,
    file_path: String,
}

impl Database {
    /// IDs as the query parameter `$ids`.
    pub(crate) fn ids_param(ids: &BTreeSet<Uuid>) -> BTreeMap<String, DataValue> {
        let rows = ids
            .iter()
            .map(|id| DataValue::List(vec![DataValue::Uuid(UuidWrapper(*id))]))
            .collect();
        BTreeMap::from([("ids".to_string(), DataValue::List(rows))])
    }

    /// The tables that hold rows derived from items for search, with their columns: every table of
    /// embeddings and the keyword search data. The first key column is the item.
    fn search_tables(&self) -> Result<Vec<RelationExportRows>, DbError> {
        let columns = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
        let bm25 = &Bm25MetaSchema::SCHEMA;
        let keywords = RelationExportRows {
            relation: bm25.relation.to_string(),
            key_fields: columns(&bm25.keys().copied().collect::<Vec<_>>()),
            val_fields: columns(&bm25.vals().copied().collect::<Vec<_>>()),
            rows: Vec::new(),
        };
        let vectors = self.list_embedding_vector_relations()?;
        let vectors = vectors.into_iter().map(|relation| RelationExportRows {
            relation,
            key_fields: columns(&["node_id", "embedding_set_id"]),
            val_fields: columns(&["vector"]),
            rows: Vec::new(),
        });
        Ok(vectors.chain([keywords]).collect())
    }

    fn search_rows_of(&self, ids: &BTreeSet<Uuid>) -> Result<Vec<RelationExportRows>, DbError> {
        let mut tables = self.search_tables()?;
        for table in &mut tables {
            let columns = table.key_fields.iter().chain(&table.val_fields).join(", ");
            let script = format!(
                "target[id] <- $ids\n?[{columns}] := target[{}], *{} {{ {columns} @ 'NOW' }}",
                table.key_fields[0], table.relation
            );
            let found = self.run_script(&script, Self::ids_param(ids), ScriptMutability::Immutable);
            table.rows = found.map_err(DbError::from)?.rows;
        }
        Ok(tables)
    }

    /// The rows to write to remove what search derived from these items.
    pub(crate) fn retracted_search_rows(
        &self,
        ids: &BTreeSet<Uuid>,
    ) -> Result<BTreeMap<String, NamedRows>, DbError> {
        Ok(Self::rows_to_write(&self.search_rows_of(ids)?, "RETRACT"))
    }

    /// Takes items whose vectors are retracted out of the vector index of each model, where they would take the
    /// places of current ones. The tables of embeddings keep the vectors as history.
    pub(crate) fn leave_index(&self, items: &BTreeSet<Uuid>) -> Result<(), DbError> {
        if items.is_empty() {
            return Ok(());
        }
        for table in self.list_embedding_vector_relations()? {
            VectorIndex::of(self, &table).leave(items)?;
        }
        Ok(())
    }

    /// Writes rows of several tables in one transaction.
    fn write_rows(&self, tables: &[RelationExportRows]) -> Result<(), DbError> {
        self.import_relations(Self::rows_to_write(tables, "ASSERT"))
            .map_err(DbError::from)
    }

    /// `at` is `ASSERT` or `RETRACT`.
    fn rows_to_write(tables: &[RelationExportRows], at: &str) -> BTreeMap<String, NamedRows> {
        tables
            .iter()
            .filter(|table| !table.rows.is_empty())
            .map(|table| {
                let columns = table.key_fields.iter().chain(&table.val_fields).cloned();
                let headers = columns.chain(["at".to_string()]).collect();
                let rows = table.rows.iter();
                let rows =
                    rows.map(|row| row.iter().cloned().chain([DataValue::from(at)]).collect());
                (
                    table.relation.clone(),
                    NamedRows::new(headers, rows.collect()),
                )
            })
            .collect()
    }

    fn workspace_rows(&self) -> Result<Vec<WorkspaceRow>, DbError> {
        let columns = WorkspaceRow::columns().join(", ");
        let table = WorkspaceMetadataSchema::SCHEMA.relation;
        let found = self.raw_query(&format!("?[{columns}] := *{table} {{ {columns} @ 'NOW' }}"))?;
        Ok(found
            .rows
            .into_iter()
            .map(WorkspaceRow::from_values)
            .collect())
    }

    /// The row of the open workspace. More than one is an error; only [`Self::keep_only_workspace`] may meet several.
    fn only_workspace_row(&self) -> Result<Option<WorkspaceRow>, DbError> {
        let mut rows = self.workspace_rows()?;
        if rows.len() > 1 {
            return Err(DbError::QueryExecution(format!(
                "expected at most one workspace_metadata row, found {}",
                rows.len()
            )));
        }
        Ok(rows.pop())
    }

    /// `at` is `ASSERT` or `RETRACT`.
    fn put_workspace_row(&self, row: WorkspaceRow, at: &str) -> Result<(), DbError> {
        let table = WorkspaceRow::table(vec![row]);
        self.import_relations(Self::rows_to_write(&[table], at))
            .map_err(DbError::from)
    }

    /// The members of this workspace that were unloaded, or `None` if no workspace with this root is stored.
    pub fn members_left_out(&self, workspace_root: &Path) -> Result<Option<Vec<PathBuf>>, DbError> {
        for row in self.workspace_rows()? {
            if Path::new(&row.root()?) == workspace_root {
                let left_out = row.roots_in(WorkspaceRow::LEFT_OUT)?;
                return Ok(Some(left_out.into_iter().map(PathBuf::from).collect()));
            }
        }
        Ok(None)
    }

    /// The row of the workspace that has this crate loaded, as it is when this crate is loaded alone. Without one, nobody
    /// could tell where the crate belongs, so that is an error.
    fn collect_workspace_metadata_rows_for_root(
        &self,
        exported_root_path: &str,
    ) -> Result<(Vec<String>, RelationExportRows), DbError> {
        for mut row in self.workspace_rows()? {
            let members = row.roots_in(WorkspaceRow::MEMBERS)?;
            if members.contains(exported_root_path) {
                for other in members.iter().filter(|root| *root != exported_root_path) {
                    row.move_to(WorkspaceRow::LEFT_OUT, other)?;
                }
                let exported = vec![exported_root_path.to_string()];
                return Ok((exported, WorkspaceRow::table(vec![row])));
            }
        }
        Err(DbError::PackageWithoutWorkspace(
            exported_root_path.to_string(),
        ))
    }

    fn collect_active_embedding_set_rows_for_crate_name(
        &self,
        crate_name: &str,
    ) -> Result<RelationExportRows, DbError> {
        let rels = self
            .iter_relations()
            .map_err(|e| DbError::Cozo(e.to_string()))?;
        if !rels.into_iter().any(|r| r == ACTIVE_EMBEDDING_SET_REL) {
            return Ok(RelationExportRows {
                relation: ACTIVE_EMBEDDING_SET_REL.to_string(),
                key_fields: vec!["crate_name".to_string()],
                val_fields: vec![
                    "embedding_set_id".to_string(),
                    "provider".to_string(),
                    "model".to_string(),
                    "dims".to_string(),
                    "embedding_dtype".to_string(),
                    "rel_name".to_string(),
                ],
                rows: Vec::new(),
            });
        }

        let script = format!(
            r#"
?[crate_name, embedding_set_id, provider, model, dims, embedding_dtype, rel_name] :=
    *{rel} {{ crate_name, embedding_set_id, provider, model, dims, embedding_dtype, rel_name @ 'NOW' }},
    crate_name = "{crate_name}"
"#,
            rel = ACTIVE_EMBEDDING_SET_REL
        );
        Ok(RelationExportRows {
            relation: ACTIVE_EMBEDDING_SET_REL.to_string(),
            key_fields: vec!["crate_name".to_string()],
            val_fields: vec![
                "embedding_set_id".to_string(),
                "provider".to_string(),
                "model".to_string(),
                "dims".to_string(),
                "embedding_dtype".to_string(),
                "rel_name".to_string(),
            ],
            rows: self.raw_query(&script)?.rows,
        })
    }

    fn collect_embedding_set_rows_for_rel_names(
        &self,
        rel_names: &BTreeSet<String>,
    ) -> Result<RelationExportRows, DbError> {
        if rel_names.is_empty() {
            return Ok(RelationExportRows {
                relation: EmbeddingSet::RELATION_NAME.to_string(),
                key_fields: vec!["id".to_string()],
                val_fields: vec![
                    "provider".to_string(),
                    "model".to_string(),
                    "dims".to_string(),
                    "embedding_dtype".to_string(),
                    "rel_name".to_string(),
                ],
                rows: Vec::new(),
            });
        }

        let rel_checks = rel_names
            .iter()
            .map(|rel_name| format!("rel_name = \"{rel_name}\""))
            .join(" or ");
        let script = format!(
            r#"
?[id, provider, model, dims, embedding_dtype, rel_name] :=
    *{relation} {{ id, provider, model, dims, embedding_dtype, rel_name @ 'NOW' }},
    ({rel_checks})
"#,
            relation = EmbeddingSet::RELATION_NAME
        );
        Ok(RelationExportRows {
            relation: EmbeddingSet::RELATION_NAME.to_string(),
            key_fields: vec!["id".to_string()],
            val_fields: vec![
                "provider".to_string(),
                "model".to_string(),
                "dims".to_string(),
                "embedding_dtype".to_string(),
                "rel_name".to_string(),
            ],
            rows: self.raw_query(&script)?.rows,
        })
    }

    fn relation_export<'a>(
        artifact: &'a NamespaceExportArtifact,
        relation: &str,
    ) -> Result<&'a RelationExportRows, DbError> {
        artifact
            .relation_exports
            .iter()
            .find(|rows| rows.relation == relation)
            .ok_or_else(|| {
                DbError::QueryExecution(format!(
                    "namespace export missing required relation snapshot: {relation}"
                ))
            })
    }

    fn validate_namespace_import_conflicts(
        &self,
        artifact: &NamespaceExportArtifact,
    ) -> Result<(), NamespaceImportError> {
        let crate_rows = self
            .list_crate_context_rows()
            .map_err(NamespaceImportError::from)?;
        let duplicate_namespace = crate_rows
            .iter()
            .find(|row| row.namespace == artifact.namespace)
            .map(|row| row.namespace);
        let duplicate_crate_name = crate_rows
            .iter()
            .find(|row| row.name == artifact.crate_context.name)
            .map(|row| row.name.clone());
        let duplicate_root_path = crate_rows
            .iter()
            .find(|row| row.root_path == artifact.crate_context.root_path)
            .map(|row| row.root_path.clone());

        let imported = Self::relation_export(artifact, "workspace_metadata")
            .map_err(NamespaceImportError::from)?;
        let imported = imported.rows.first().cloned();
        let workspace_root_mismatch = match imported.map(WorkspaceRow::from_values) {
            Some(imported) => {
                let imported = imported.root().map_err(NamespaceImportError::from)?;
                let existing = self.workspace_rows().map_err(NamespaceImportError::from)?;
                let existing = existing.iter().map(WorkspaceRow::root);
                let existing = existing.collect::<Result<Vec<_>, _>>();
                let existing = existing.map_err(NamespaceImportError::from)?;
                match existing.first() {
                    Some(other) if !existing.contains(&imported) => Some((other.clone(), imported)),
                    _ => None,
                }
            }
            None => None,
        };

        if duplicate_namespace.is_some()
            || duplicate_crate_name.is_some()
            || duplicate_root_path.is_some()
            || workspace_root_mismatch.is_some()
        {
            return Err(NamespaceImportError::Conflict(
                NamespaceImportConflictReport {
                    duplicate_namespace,
                    duplicate_crate_name,
                    duplicate_root_path,
                    workspace_root_mismatch,
                },
            ));
        }

        Ok(())
    }

    fn merge_workspace_metadata_from_export(
        &self,
        artifact: &NamespaceExportArtifact,
    ) -> Result<bool, DbError> {
        let workspace_export = Self::relation_export(artifact, "workspace_metadata")?;
        let Some(exported) = workspace_export.rows.first() else {
            return Ok(false);
        };
        let exported = WorkspaceRow::from_values(exported.clone());
        let Some(mut row) = self.only_workspace_row()? else {
            self.put_workspace_row(exported, "ASSERT")?;
            return Ok(true);
        };
        let members = exported.roots_in(WorkspaceRow::MEMBERS)?;
        if members.is_empty() {
            return Err(DbError::QueryExecution(
                "exported workspace metadata had no member".into(),
            ));
        }
        for member in members {
            row.move_to(WorkspaceRow::MEMBERS, &member)?;
        }
        self.put_workspace_row(row, "ASSERT")?;
        Ok(true)
    }

    fn list_embedding_vector_relations(&self) -> Result<Vec<String>, DbError> {
        let rels = self
            .iter_relations()
            .map_err(|e| DbError::Cozo(e.to_string()))?;
        if !rels.into_iter().any(|r| r == "embedding_set") {
            return Ok(Vec::new());
        }

        let rels = self.raw_query("?[rel_name] := *embedding_set { rel_name }")?;
        rels.rows
            .into_iter()
            .map(|row| {
                row.first()
                    .ok_or_else(|| DbError::QueryExecution("missing embedding_set.rel_name".into()))
                    .and_then(to_string)
            })
            .collect()
    }

    fn retract_active_embedding_set_meta_for_crate_name(
        &self,
        crate_name: &str,
    ) -> Result<(), DbError> {
        let rels = self
            .iter_relations()
            .map_err(|e| DbError::Cozo(e.to_string()))?;
        if !rels.into_iter().any(|r| r == ACTIVE_EMBEDDING_SET_REL) {
            return Ok(());
        }

        let script = format!(
            r#"
?[crate_name, embedding_set_id, provider, model, dims, embedding_dtype, rel_name, at] :=
    *{rel} {{ crate_name, embedding_set_id, provider, model, dims, embedding_dtype, rel_name }},
    crate_name = "{crate_name}",
    at = 'RETRACT'

:put {rel} {{ crate_name, at => embedding_set_id, provider, model, dims, embedding_dtype, rel_name }}
"#,
            rel = ACTIVE_EMBEDDING_SET_REL
        );
        self.run_script(&script, BTreeMap::new(), cozo::ScriptMutability::Mutable)
            .map(|_| ())
            .map_err(DbError::from)
    }

    fn invalidate_active_hnsw_index(&self) -> Result<bool, DbError> {
        let active_set = self.with_active_set(|set| set.clone())?;
        if !self.is_hnsw_index_registered(&active_set)? {
            return Ok(false);
        }

        VectorIndex::of(self, active_set.rel_name.as_ref()).remove()?;
        Ok(true)
    }

    fn update_workspace_metadata_after_namespace_removal(
        &self,
        removed_root_path: &str,
    ) -> Result<bool, DbError> {
        let Some(mut row) = self.only_workspace_row()? else {
            return Ok(false);
        };
        let members = row.roots_in(WorkspaceRow::MEMBERS)?;
        if !members.contains(removed_root_path) {
            return Ok(false);
        }
        if members.len() == 1 {
            self.put_workspace_row(row, "RETRACT")?;
        } else {
            row.move_to(WorkspaceRow::LEFT_OUT, removed_root_path)?;
            self.put_workspace_row(row, "ASSERT")?;
        }
        Ok(true)
    }

    /// Read-only access via closure (keeps lock scope tiny).
    pub fn with_active_set<R>(&self, f: impl FnOnce(&EmbeddingSet) -> R) -> Result<R, DbError> {
        let guard = self
            .active_embedding_set
            .read()
            .map_err(|_| DbError::ActiveSetPoisoned)?;
        Ok(f(&*guard))
    }

    pub fn active_model_id(&self) -> Result<EmbeddingModelId, DbError> {
        self.with_active_set(|s| s.model.clone())
    }

    /// Mutate via closure (single write lock, tiny scope).
    pub fn update_active_set<R>(
        &self,
        f: impl FnOnce(&mut EmbeddingSet) -> R,
    ) -> Result<R, DbError> {
        let mut guard = self
            .active_embedding_set
            .write()
            .map_err(|_| DbError::ActiveSetPoisoned)?;
        Ok(f(&mut *guard))
    }

    /// Common convenience: replace the whole set.
    pub fn set_active_set(&self, new_set: EmbeddingSet) -> Result<(), DbError> {
        self.update_active_set(|slot| *slot = new_set).map(|_| ())
    }

    pub fn rel_names_with_tracking_hash<'a>(&'a self) -> Result<Vec<String>, DbError> {
        fn filter_is_th(db: &Database, rel_name: &str) -> Result<bool, DbError> {
            let script_th_col = format!("::columns {rel_name}");
            let is_th = db
                .raw_query(&script_th_col)
                .inspect(|qr| tracing::debug!(target: TRACKING_HASH_TARGET, relation_name = %rel_name, dbg_string = %qr.debug_string_all()))?
                .rows
                .into_iter()
                .flat_map(|r| r.into_iter())
                .any(|cell| cell.get_str() == Some("tracking_hash"));
            Ok(is_th)
        }

        let script_rels = "::relations";
        let v: Vec<String> = self
            .raw_query(script_rels)
            .inspect(|qr| tracing::debug!(target: TRACKING_HASH_TARGET, dbg_string = %qr.debug_string_all()))?
            .iter_col("name")
            .ok_or(DbError::NotFound)?
            .map(to_string)
            .filter_ok(|maybe_name| {
                let x = filter_is_th(self, maybe_name.as_str());
                x == Ok(true)
            })
            .try_collect()?;
        tracing::debug!(target: TRACKING_HASH_TARGET, rels_with_th = %format_args!("{v:#?}"));
        Ok(v)
    }

    pub fn get_anynode_th(&self, node_id: Uuid) -> Option<Uuid> {
        fn to_script(script_rhs: &str, vec_rel: &str, node_id: Uuid) {
            let script = format!(
                r#"?[tracking_hash] := ({script_rhs}),
                *{vec_rel} {{ node_id @ 'NOW' }},
                node_id = to_uuid("{node_id}")"#
            );
        }
        // let active_embedding_set = self.active_embedding_set.lock();
        let vec_rel: EmbRelName = self
            .with_active_set(EmbeddingSet::vector_relation_name)
            .ok()?;
        let mut debug_rel_rhs: Vec<(String, String)> = Vec::new();
        let rels_with_th_rhs = self
            .rel_names_with_tracking_hash()
            .inspect(|rel_names| tracing::debug!(target: TRACKING_HASH_TARGET,  relation_names_with_th = ?rel_names ))
            .ok()?
            .iter_mut()
            .map(|node_rel| {
                (
                    node_rel.clone(),
                    format!(r#"*{node_rel} {{ id: node_id, tracking_hash @ 'NOW' }}"#),
                )
            })
            .inspect(|(node_rel, script)| {
                tracing::debug!(target: TRACKING_HASH_TARGET,  script_adding_or_statement = %script, %node_rel);
                debug_rel_rhs.push((node_rel.clone(), script.clone()));
            })
            .map(|(_node_rel, script)| script)
            .join(" or ");

        let rels_with_th = self.rel_names_with_tracking_hash().ok()?;
        for (node_rel, script_rhs) in debug_rel_rhs {
            let script_cols = format!("::columns {node_rel}");
            let cols = self
                .raw_query(&script_cols)
                .inspect(|qr| {
                    tracing::debug!(target: TRACKING_HASH_TARGET,
                        relation_name = %node_rel,
                        dbg_string = %qr.debug_string_all()
                    )
                })
                .ok()?;

            let script = format!(
                r#"?[tracking_hash] := ({script_rhs}),
                node_id == to_uuid("{node_id}")"#
            );
            let script_result = self
                .raw_query(&script)
                .inspect(|th_expected| tracing::debug!(target: "tracking-hash", maybe_th_row = ?th_expected))
                .ok()?;
        }
        let script = format!(
            r#"?[tracking_hash] := ({rels_with_th_rhs}),
            node_id = to_uuid("{node_id}")"#
        );
        tracing::debug!(target: TRACKING_HASH_TARGET, script_find_tracking_hashes = %script);
        let node_info = self;
        let query_result = self
            .raw_query(&script)
            .inspect(|qr| tracing::debug!(target: TRACKING_HASH_TARGET, dbg_string = %qr.debug_string_all()))
            .inspect_err(|e| tracing::error!("{e:?}"))
            .ok()?;
        let tracking_hash_uuid: &DataValue = query_result.iter_col("tracking_hash")?.next()?;
        to_uuid(tracking_hash_uuid).ok()
    }

    const ANCESTOR_RULES: &str = r#"
    parent_of[child, parent] := *syntax_edge{source_id: parent, target_id: child, relation_kind: "Contains"}

    ancestor[desc, asc] := parent_of[desc, asc]
    ancestor[desc, asc] := parent_of[desc, intermediate], ancestor[intermediate, asc]
    is_root_module[id] := *module{id}, *file_mod {owner_id: id}
    "#;

    /// Get the embedding data from the canonical path of a given node, find the node in the
    /// database and return the `EmbeddingData` so the snippet for the node can be found from a
    /// file read.
    /// Returns the database error or the embedding data for the item.
    pub fn get_node_from_canon(
        &self,
        canonical_path: &[&str],
    ) -> Result<EmbeddingData, PlokeError> {
        todo!()
    }

    /// Create new database connection
    pub fn new(db: Db<MemStorage>) -> Self {
        Self::new_with_active_set(db, Arc::new(RwLock::new(DEFAULT_EMBEDDING_SET.clone())))
    }

    pub fn new_with_active_set(db: Db<MemStorage>, active_set: Arc<RwLock<EmbeddingSet>>) -> Self {
        crate::type_graph::fixed_rules::register_ploke_fixed_rules(&db)
            .expect("register ploke fixed rules");
        Self {
            db,
            active_embedding_set: active_set,
        }
    }

    pub fn new_init() -> Result<Self, PlokeError> {
        let db = Db::new(MemStorage::default()).map_err(|e| DbError::Cozo(e.to_string()))?;
        db.initialize().map_err(|e| DbError::Cozo(e.to_string()))?;
        Ok(Self::new_with_active_set(
            db,
            Arc::new(RwLock::new(DEFAULT_EMBEDDING_SET.clone())),
        ))
    }

    pub fn init_with_schema() -> Result<Self, PlokeError> {
        let db = Db::new(MemStorage::default()).map_err(|e| DbError::Cozo(e.to_string()))?;
        db.initialize().map_err(|e| DbError::Cozo(e.to_string()))?;

        // Create the schema
        ploke_transform::schema::create_schema_all(&db)?;

        Ok(Self::new_with_active_set(
            db,
            Arc::new(RwLock::new(DEFAULT_EMBEDDING_SET.clone())),
        ))
    }

    /// Restore `compilation_unit*` relations after a backup import when the snapshot predates them.
    pub fn ensure_compilation_unit_relations(&self) -> Result<(), PlokeError> {
        ploke_transform::schema::ensure_compilation_unit_relations(&self.db)?;
        Ok(())
    }

    /// Current-schema relation names for [`cozo::Db::import_from_backup`] when the `.sqlite`
    /// snapshot may omit `compilation_unit*` tables. Call
    /// [`Self::ensure_compilation_unit_relations`] after import.
    ///
    /// Every table of the schema is named, also one that this database lacks, so that its import fails.
    pub fn prior_rels_for_current_schema_backup_import(&self) -> Result<Vec<String>, PlokeError> {
        let mut names = Self::init_with_schema()?.relations_vec()?;
        names.extend(self.relations_vec()?);
        Ok(names
            .into_iter()
            .filter(|r| !r.starts_with("compilation_unit") && !is_index_table(r))
            .unique()
            .collect())
    }

    // Gets all the file data in the same namespace as the crate name given as argument.
    // This is useful when you want to compare which files have changed since the database was
    // last updated.
    //
    // The query is essentially starting with the given crate name and then:
    //
    // 1. from crate name get crate contex
    //     - WARN: Assumes that the crate names are unique.
    //     - TODO: Add a test that checks what happens when we have two items with the same crate
    //         name. my guess is that this query will return all files in both namespaces, but it
    //         will be possible to distinguish between the two items by namespace.
    //
    // 2. use the crate namespace to find file-mod node.
    //
    // The hash is of the file's bytes, so a change that moves positions without changing tokens (a new
    // comment, `cargo fmt`) is noticed.
    pub fn get_crate_files(&self, crate_name: &str) -> Result<Vec<FileData>, PlokeError> {
        let script = format!(
            "{} \"{}\"",
            r#"?[id, file_hash, namespace, file_path] := 
    *file_mod { file_path, file_hash, namespace, owner_id: id @ 'NOW' },
    *crate_context { name: crate_name, namespace @ 'NOW' },
    crate_name = "#,
            crate_name
        );
        let ret = self.raw_query(&script)?;
        tracing::info!("get_crate_files output: {:#?}", ret);
        ret.try_into_file_data()
    }

    // pub fn retract_embedded_files(
    //     &self,
    //     file_mod: Uuid,
    //     ty: NodeType,
    // ) -> Result<QueryResult, PlokeError> {
    //     let rel_name = ty.relation_str();
    //     let keys = ty.keys().join(", ");
    //     let vals = ty.vals().join(", ");
    //     debug!(%rel_name, %keys, %vals);
    //     let embedding_set = &self.active_embedding_set;
    //     let set_id = embedding_set.hash_id;
    //     let vector_set_name = embedding_set.vector_relation_name();
    //     let script = format!(
    //         "parent_of[child, parent] := *syntax_edge{{
    //             source_id: parent,
    //             target_id: child,
    //             relation_kind: \"Contains\"
    //         }}
    //
    //         ancestor[desc, asc] := parent_of[desc, asc]
    //         ancestor[desc, asc] := parent_of[desc, intermediate], ancestor[intermediate, asc]
    //
    //         to_retract[{keys}, at, {vals}] := *{rel_name} {{ {keys}, {vals}  @ 'NOW'}},
    //             *file_mod {{ owner_id: file_mod }},
    //             ancestor[id, file_mod],
    //             file_mod = \"{file_mod}\",
    //             set_id = {set_id},
    //             not *{vector_set_name} {{ node_id: id, embedding_set_id: set_id @ 'NOW' }},
    //             at = 'RETRACT'
    //
    //         ?[{keys}, at, {vals}] := to_retract[{keys}, at, {vals}]
    //             :put {rel_name} {{ {keys}, at => {vals} }}
    //             :returning
    //         "
    //     );
    //
    //     self.raw_query_mut(&script)
    //         .inspect_err(|_| {
    //             tracing::error!("using script:\n {}", script);
    //         })
    //         .map_err(PlokeError::from)
    // }

    pub fn retract_embedded_files(
        &self,
        file_mod: Uuid,
        ty: NodeType,
    ) -> Result<QueryResult, PlokeError> {
        let ty_rel_name = ty.relation_str();
        let keys = ty.keys().join(", ");
        let vals = ty.vals().join(", ");
        trace!(%ty_rel_name, %keys, %vals);
        let set_id = self.with_active_set(|set| set.hash_id().into_inner() as i64)?;
        let vector_set_name = self.with_active_set(|set| set.vector_relation_name())?;
        let vector_fields = EmbeddingVector::script_fields();
        let _script_old = format!(
            "
            {{
            parent_of[child, parent] := *syntax_edge{{
                source_id: parent, 
                target_id: child, 
                relation_kind: \"Contains\"
            }}

            ancestor[desc, asc] := parent_of[desc, asc]
            ancestor[desc, asc] := parent_of[desc, intermediate], ancestor[intermediate, asc]

            embedded_vec[node_id, embedding_set_id, vector] := *{vector_set_name} {{ 
                    node_id, 
                    embedding_set_id, 
                    vector @ 'NOW' 
                }},
                embedding_set_id == {set_id}

            to_retract[{vector_fields}] := *{ty_rel_name} {{ id: node_id  @ 'NOW'}},
                *file_mod {{ owner_id: file_mod }},
                ancestor[node_id, file_mod],
                file_mod = \"{file_mod}\",
                embedded_vec[node_id, embedding_set_id, vector],
                at = 'RETRACT'

            ?[{vector_fields}] := to_retract[{vector_fields}]
                :put {vector_set_name} {{ {vector_fields} }}
                :returning
            }}
            "
        );
        let script = format!(
            "
            {{
            parent_of[child, parent] := *syntax_edge{{
                source_id: parent, 
                target_id: child, 
                relation_kind: \"Contains\"
            }}
            {METHOD_NODE_ANCESTOR_RULE}

            ancestor[desc, asc] := parent_of[desc, asc]
            ancestor[desc, asc] := parent_of[desc, intermediate], ancestor[intermediate, asc]

            has_file_ancestor[node_id, mod_id] := *{ty_rel_name} {{id: node_id @ 'NOW'}},
                *file_mod {{ owner_id: mod_id }},
                *module {{ id: mod_id}},
                ancestor[node_id, mod_id]

            embedded_vec[node_id, embedding_set_id, vector, at] := *{vector_set_name} {{ 
                    node_id, 
                    embedding_set_id, 
                    vector @ 'NOW'
                }},
                embedding_set_id == to_int({set_id}),
                has_file_ancestor[node_id, mod_id],
                mod_id = to_uuid(\"{file_mod}\"),
                at = 'RETRACT'

            ?[{vector_fields}] := embedded_vec[node_id, embedding_set_id, vector, at]
            :put {vector_set_name}
            }}
            "
        );
        // info!(retract_embedded_files = %script);

        self.raw_query_mut(&script)
            .inspect_err(|_| {
                tracing::error!("using script:\n {}", script);
            })
            .map_err(PlokeError::from)
    }

    /// Clears all user-defined relations from the database.
    ///
    /// This method removes all relations that were created by the application,
    /// excluding system relations that contain ":". It's useful for resetting
    /// the database state during testing or when reprocessing data.
    ///
    /// # Examples
    ///
    /// ```
    /// # tokio::runtime::Runtime::new().unwrap().block_on(async {
    ///
    /// use ploke_db::Database;
    /// use cozo::ScriptMutability;
    ///
    /// // Initialize database with schema
    /// let db = Database::init_with_schema().unwrap();
    ///
    /// // Get initial relations
    /// let initial_relations = db.run_script("::relations", Default::default(), ScriptMutability::Immutable).unwrap();
    /// let initial_count = initial_relations.rows.len();
    /// assert!(initial_count > 0, "Should have some relations after schema creation");
    ///
    /// // Clear all user relations
    /// db.clear_relations().await.unwrap();
    ///
    /// // Verify no user relations remain
    /// let remaining_relations = db.run_script("::relations", Default::default(), ScriptMutability::Immutable).unwrap();
    /// let user_relations: Vec<_> = remaining_relations.rows
    ///     .into_iter()
    ///     .filter(|row| {
    ///         if let cozo::DataValue::Str(name) = &row[0] {
    ///             !name.starts_with("::")
    ///         } else {
    ///             false
    ///         }
    ///     })
    ///     .collect();
    ///
    /// assert_eq!(user_relations.len(), 0, "Should have no user relations after clearing");
    /// # })
    /// ```
    /// - JL, Reviewed and edited Jul 30, 2025
    pub async fn clear_relations(&self) -> Result<(), PlokeError> {
        let rels = self
            .db
            .run_script(
                "::relations",
                BTreeMap::new(),
                cozo::ScriptMutability::Mutable,
            )
            .map_err(DbError::from)?
            .rows
            .into_iter()
            .map(|r| r[0].to_string())
            .filter(|n| !n.contains(":"))
            .join(", "); // keep only user relations

        let mut script = String::from("::remove ");
        script.extend(rels.split("\""));
        self.db
            .run_script(&script, BTreeMap::new(), cozo::ScriptMutability::Mutable)
            .map_err(DbError::from)?;
        Ok(())
    }

    /// Clears all HNSW indices from the database.
    ///
    /// This method removes all HNSW (Hierarchical Navigable Small World) indices that were created
    /// for embedding similarity search. These indices have names ending with ":hnsw_idx", e.g.
    /// `functions:hnsw_idx` and are separate from regular database relations. Unlike regular
    /// relations which can be removed with "::remove", indices must be dropped using the "::index
    /// drop" command.
    ///
    /// The choice of naming for the HNSW indices as "hnsw_idx" is arbitrary, and could have been
    /// named "whatever_noxd", but is named "hnsw_idx" for consistency
    ///
    /// This is useful when you need to reset the embedding indices, such as during testing or
    /// when rebuilding indices with new parameters.
    ///
    /// It is also used when clearing all relations in the database in preparation for a database
    /// restore from backup, as cozo requires the database must be empty before a restore.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// # tokio::runtime::Runtime::new().unwrap().block_on(async {
    ///     use ploke_db::Database;
    ///     use cozo::ScriptMutability;
    ///     
    ///     // Initialize database with schema
    ///     let mut db = Database::init_with_schema().expect("Could not init database with schema");
    ///     
    ///     // Create some HNSW indices for testing
    ///     // WARN: This doesn't actually work because we don't have anything to index yet, we
    ///     // need a better test that uses a lazily loaded database that already contains embeddings.
    ///     db.index_embeddings(ploke_db::NodeType::Function, 384).await
    ///         .expect("Error indexing embeddings");
    ///     
    ///     // Count initial relations (including indices)
    ///     let initial_relations = db.run_script("::relations", Default::default(), ScriptMutability::Immutable).unwrap();
    ///     let hnsw_indices: Vec<_> = initial_relations.rows
    ///         .into_iter()
    ///         .filter(|row| {
    ///             if let cozo::DataValue::Str(name) = &row[0] {
    ///                 name.ends_with(":hnsw_idx")
    ///             } else {
    ///                 false
    ///             }
    ///         })
    ///         .collect();
    ///     
    ///     // Should have some HNSW indices after creating them
    ///     assert!(hnsw_indices.len() > 0, "Should have HNSW indices after creation");
    ///     
    ///     // Clear all HNSW indices
    ///     db.clear_hnsw_idx().await.expect("Error clearing hnsw indicies from database");
    ///     
    ///     // Verify no HNSW indices remain
    ///     let remaining_relations = db.run_script("::relations", Default::default(), ScriptMutability::Immutable).unwrap();
    ///     let remaining_hnsw: Vec<_> = remaining_relations.rows
    ///         .into_iter()
    ///         .filter(|row| {
    ///             if let cozo::DataValue::Str(name) = &row[0] {
    ///                 name.ends_with(":hnsw_idx")
    ///             } else {
    ///                 false
    ///             }
    ///         })
    ///         .collect();
    ///     
    ///     assert_eq!(remaining_hnsw.len(), 0, "Should have no HNSW indices after clearing");
    /// # })
    /// ```
    /// - JL, Reviewed and edited Jul 30, 2025
    pub async fn clear_hnsw_idx(&self) -> Result<(), PlokeError> {
        Ok(remove_indices(&self.db)?)
    }

    /// Counts the total number of relations in the database.
    ///
    /// This method returns the count of all relations in the database, including
    /// both system relations (containing ":") and user-defined relations.
    ///
    /// # Examples
    ///
    /// ```
    /// # tokio::runtime::Runtime::new().unwrap().block_on(async {
    /// use ploke_db::Database;
    /// use cozo::ScriptMutability;
    ///
    /// // Initialize database with schema
    /// let db = Database::init_with_schema().unwrap();
    ///
    /// // Count initial relations
    /// let initial_count = db.count_relations().await.unwrap();
    /// assert!(initial_count > 0, "Should have some relations after schema creation");
    ///
    /// // Verify count matches ::relations output
    /// let relations_result = db.run_script("::relations", Default::default(), ScriptMutability::Immutable).unwrap();
    /// assert_eq!(initial_count, relations_result.rows.len());
    /// # })
    /// ```
    /// - JL, Reviewed and edited Jul 30, 2025
    pub async fn count_relations(&self) -> Result<usize, PlokeError> {
        let rel_count = self
            .db
            .run_script_read_only("::relations", BTreeMap::new())
            .map_err(DbError::from)?
            .rows
            .len();
        Ok(rel_count)
    }
    // NOTE: the goal of the following todo items is to be able to provide quick and easy calls to
    // the database to present more simple and increasingly granular information to the user. We
    // want it to be easy and intuitive to explore the data of their code.
    // - For example, we might show something simple like, "X relations created in the code graph",
    // where the "X" is in bold with a colored background, and maybe pulses or something, or
    // otherwise invites the user to click on it (maybe have a grey-text "click me" pointing to the
    // text or something that is only included once or until the user clicks on it for the first
    // time).
    // - When the user clicks on the number of relations created, it drops down (running the query
    // in the background) with each of the relations and the numbers for each.
    //  - A similar similar color/text style is used on each of these, numbers, and when they click
    //  on those... you get the idea. Think Matrioshka
    //
    // TODO: Add a way to count the number of hnsw indices loaded.

    // TODO: Add a way to return the number of items in a given relation.

    // TODO: Add a way to see the last time a relation was changed (given that we implement time
    // travel)

    // TODO: Add a way to return all the members of a given relation.

    /// Execute a raw CozoScript query
    pub fn raw_query(&self, script: &str) -> Result<QueryResult, DbError> {
        let result = self
            .db
            .run_script(
                script,
                std::collections::BTreeMap::new(),
                cozo::ScriptMutability::Immutable,
            )
            .map_err(|e| DbError::Cozo(e.to_string()))?;
        Ok(QueryResult::from(result))
    }

    /// Execute a raw CozoScript query at a specific historical timestamp.
    ///
    /// Historical queries must opt in by using `@ 'NOW'` validity markers in the
    /// same places a present-time query would. This helper rewrites those markers
    /// to `@ <timestamp_micros>` and rejects scripts that do not contain any such
    /// marker, so callers do not silently fall back to present-time semantics.
    ///
    /// The timestamp should be in microseconds since the UNIX epoch.
    ///
    /// # Example
    /// ```rust,ignore
    /// let ts = db.current_validity_micros()?;
    /// // ... insert more data ...
    /// // Query state at the original timestamp
    /// let result = db.raw_query_at_timestamp(
    ///     "?[name] := *nodes{ name, id @ 'NOW' }",
    ///     ts
    /// )?;
    /// ```
    pub fn raw_query_at_timestamp(
        &self,
        script: &str,
        timestamp_micros: i64,
    ) -> Result<QueryResult, DbError> {
        const VALIDITY_NOW_MARKER: &str = "@ 'NOW'";

        if !script.contains(VALIDITY_NOW_MARKER) {
            return Err(DbError::QueryConstruction(
                "historical query requires at least one `@ 'NOW'` validity marker".into(),
            ));
        }

        // Cozo requires the validity timestamp to be a compile-time constant,
        // so the explicit historical path rewrites the standard NOW markers.
        let modified_script =
            script.replace(VALIDITY_NOW_MARKER, &format!("@ {}", timestamp_micros));

        let result = self
            .db
            .run_script(
                &modified_script,
                std::collections::BTreeMap::new(),
                cozo::ScriptMutability::Immutable,
            )
            .map_err(|e| DbError::Cozo(e.to_string()))?;
        Ok(QueryResult::from(result))
    }

    /// Execute a CozoScript query and preserve the Rust callsite + logical query name on errors.
    #[track_caller]
    pub fn raw_query_with_context(&self, ctx: QueryContext) -> Result<QueryResult, DbError> {
        let caller = Location::caller();
        let result = self.db.run_script(
            ctx.script,
            BTreeMap::new(),
            cozo::ScriptMutability::Immutable,
        );

        match result {
            Ok(rows) => Ok(QueryResult::from(rows)),
            Err(err) => Err(DbError::cozo_with_callsite(
                ctx.name,
                err.to_string(),
                caller,
            )),
        }
    }

    pub fn raw_query_mut(&self, script: &str) -> Result<QueryResult, DbError> {
        let result = self
            .db
            .run_script(
                script,
                std::collections::BTreeMap::new(),
                cozo::ScriptMutability::Mutable,
            )
            .map_err(|e| DbError::Cozo(e.to_string()))?;
        Ok(QueryResult::from(result))
    }

    /// Execute immutable CozoScript with named parameters.
    pub fn raw_query_params(
        &self,
        script: &str,
        params: BTreeMap<String, cozo::DataValue>,
    ) -> Result<QueryResult, DbError> {
        let result = self
            .db
            .run_script(script, params, cozo::ScriptMutability::Immutable)
            .map_err(|e| DbError::Cozo(e.to_string()))?;
        Ok(QueryResult::from(result))
    }

    /// Execute mutable CozoScript with named parameters.
    pub fn raw_query_mut_params(
        &self,
        script: &str,
        params: BTreeMap<String, cozo::DataValue>,
    ) -> Result<QueryResult, DbError> {
        let result = self
            .db
            .run_script(script, params, cozo::ScriptMutability::Mutable)
            .map_err(|e| DbError::Cozo(e.to_string()))?;
        Ok(QueryResult::from(result))
    }

    /// Write a Cozo backup of the current database to `path`, without vector indices: they are made from the embeddings.
    ///
    /// Cozo can only write all tables, and SQLite keeps the space of removed ones. So a database with an index is written
    /// to a file beside `path` first, and copied from there without the index.
    pub fn write_backup_to_path(&self, path: impl AsRef<std::path::Path>) -> Result<(), DbError> {
        let path = path.as_ref();
        let names = self
            .relations_vec()
            .map_err(|e| DbError::Cozo(e.to_string()))?;
        if !names
            .iter()
            .any(|name| name.contains(':') || is_index_table(name))
        {
            return Ok(self.db.backup_db(path)?);
        }
        let mut whole = path.as_os_str().to_owned();
        whole.push(format!(".{}", Uuid::new_v4()));
        let copy = || -> Result<(), DbError> {
            self.db.backup_db(&whole)?;
            let saved = cozo::new_cozo_sqlite(&whole)?;
            remove_indices(&saved)?;
            Ok(saved.backup_db(path)?)
        };
        let copied = copy();
        let removed = std::fs::remove_file(&whole);
        copied?;
        removed.map_err(|error| DbError::Cozo(format!("{}: {error}", Path::new(&whole).display())))
    }

    /// Ensure the relation used to persist the active embedding set for a crate exists.
    fn ensure_active_embedding_relation(&self) -> Result<(), DbError> {
        let rels = self
            .iter_relations()
            .map_err(|e| DbError::Cozo(e.to_string()))?;

        if rels.into_iter().any(|r| r == ACTIVE_EMBEDDING_SET_REL) {
            return Ok(());
        }

        let script = format!(
            ":create {rel} {{
    crate_name: String,
    at: Validity
    =>
    embedding_set_id: String,
    provider: String,
    model: String,
    dims: Int,
    embedding_dtype: String,
    rel_name: String
}}",
            rel = ACTIVE_EMBEDDING_SET_REL
        );

        self.db
            .run_script(&script, BTreeMap::new(), cozo::ScriptMutability::Mutable)
            .map(|_| ())
            .map_err(DbError::from)
    }

    /// Persist the current active embedding set for a crate name so it survives backup/restore.
    pub fn put_active_embedding_set_meta(
        &self,
        crate_name: &str,
        embedding_set: &EmbeddingSet,
    ) -> Result<(), DbError> {
        self.ensure_active_embedding_relation()?;
        // Tables keep history: the same row again would be one more. A row that cannot be read is written anew.
        if matches!(self.get_active_embedding_set_meta(crate_name), Ok(Some(now)) if now == *embedding_set)
        {
            return Ok(());
        }

        let mut params = BTreeMap::new();
        params.insert("crate_name".to_string(), cozo::DataValue::from(crate_name));
        params.insert(
            "embedding_set_id".to_string(),
            cozo::DataValue::from(format!("{}", embedding_set.hash_id().into_inner())),
        );
        params.insert(
            "provider".to_string(),
            cozo::DataValue::from(embedding_set.provider().as_ref()),
        );
        params.insert(
            "model".to_string(),
            cozo::DataValue::from(embedding_set.model().as_ref()),
        );
        params.insert(
            "dims".to_string(),
            cozo::DataValue::from(embedding_set.shape.dimension as i64),
        );
        params.insert(
            "embedding_dtype".to_string(),
            cozo::DataValue::from(embedding_set.shape.dtype_tag()),
        );
        params.insert(
            "rel_name".to_string(),
            cozo::DataValue::from(embedding_set.rel_name().as_ref()),
        );

        let script = format!(
            r#"
?[crate_name, embedding_set_id, provider, model, dims, embedding_dtype, rel_name, at] <- [[
    $crate_name,
    $embedding_set_id,
    $provider,
    $model,
    $dims,
    $embedding_dtype,
    $rel_name,
    'ASSERT'
]]

:put {rel} {{
    crate_name,
    embedding_set_id,
    provider,
    model,
    dims,
    embedding_dtype,
    rel_name,
    at
}}"#,
            rel = ACTIVE_EMBEDDING_SET_REL
        );

        self.db
            .run_script(&script, params, cozo::ScriptMutability::Mutable)
            .map(|_| ())
            .map_err(DbError::from)
    }

    fn parse_embedding_dtype(tag: &str) -> Result<EmbeddingDType, DbError> {
        match tag {
            "f32" | "F32" => Ok(EmbeddingDType::F32),
            "f64" | "F64" => Ok(EmbeddingDType::F64),
            other => Err(DbError::Cozo(format!(
                "Unknown embedding dtype tag: {other}"
            ))),
        }
    }

    /// Read the persisted active embedding set for a crate name, if present.
    pub fn get_active_embedding_set_meta(
        &self,
        crate_name: &str,
    ) -> Result<Option<EmbeddingSet>, DbError> {
        let rels = self
            .iter_relations()
            .map_err(|e| DbError::Cozo(e.to_string()))?;

        if !rels.into_iter().any(|r| r == ACTIVE_EMBEDDING_SET_REL) {
            return Ok(None);
        }

        let script = format!(
            r#"?[embedding_set_id, provider, model, dims, embedding_dtype, rel_name] :=
    *{rel} {{
        crate_name,
        embedding_set_id,
        provider,
        model,
        dims,
        embedding_dtype,
        rel_name
        @ 'NOW'
    }},
    crate_name = "{crate_name}"
"#,
            rel = ACTIVE_EMBEDDING_SET_REL,
            crate_name = crate_name
        );

        let rows = self
            .db
            .run_script(&script, BTreeMap::new(), cozo::ScriptMutability::Immutable)
            .map_err(DbError::from)?
            .rows;

        let Some(row) = rows.first() else {
            return Ok(None);
        };

        let embedding_set_id_str = to_string(&row[0])?;
        let embedding_set_id = embedding_set_id_str.parse::<u64>().map_err(|e| {
            DbError::Cozo(format!(
                "Could not parse embedding_set_id '{embedding_set_id_str}' as u64: {e}"
            ))
        })?;
        let provider = to_string(&row[1])?;
        let model = to_string(&row[2])?;
        let dims = to_u64(&row[3])?;
        let dtype_tag = to_string(&row[4])?;
        let _rel_name = to_string(&row[5])?;

        let dtype = Self::parse_embedding_dtype(&dtype_tag)?;
        let shape = EmbeddingShape::new(dims as u32, dtype);
        let provider_slug = EmbeddingProviderSlug::new_from_str(&provider);
        let model_id = EmbeddingModelId::new_from_str(&model);

        let reconstructed = EmbeddingSet::new(provider_slug, model_id, shape);

        // Verify the stored hash matches what we reconstruct to avoid silent divergence.
        if reconstructed.hash_id().into_inner() != embedding_set_id {
            return Err(DbError::Cozo(format!(
                "Embedding set id mismatch for crate {crate_name}: stored {embedding_set_id}, computed {}",
                reconstructed.hash_id().into_inner()
            )));
        }

        Ok(Some(reconstructed))
    }

    /// Restore the active embedding set after a backup import by preferring metadata, falling back
    /// to the first populated embedding set.
    pub fn restore_embedding_set(
        &self,
        crate_name: &str,
    ) -> Result<Option<(EmbeddingSet, RestoredEmbeddingSet)>, DbError> {
        // Ensure embedding/vector relations are registered for all known sets after a restore. This
        // makes population checks resilient if the restored DB was missing relation registration.
        let sets = self.list_embedding_sets()?;
        for set in &sets {
            // Ignore errors here so a single bad set does not prevent attempting others.
            if let Err(e) = self.ensure_embedding_set_relation() {
                tracing::warn!(
                    "Failed to ensure embedding_set relation before restore for {:?}: {}",
                    set.rel_name(),
                    e
                );
            }
            if let Err(e) = self.ensure_vector_embedding_relation(set) {
                tracing::warn!(
                    "Failed to ensure vector relation before restore for {:?}: {}",
                    set.rel_name(),
                    e
                );
            }
        }

        if let Some(from_meta) = self.get_active_embedding_set_meta(crate_name)? {
            self.set_active_set(from_meta.clone())?;
            return Ok(Some((from_meta, RestoredEmbeddingSet::FromMetadata)));
        }

        for set in sets {
            match self.count_embeddings_for_set(&set) {
                Ok(count) if count > 0 => {
                    self.set_active_set(set.clone())?;
                    return Ok(Some((set, RestoredEmbeddingSet::FirstPopulated)));
                }
                Ok(_) => continue,
                Err(e) => {
                    tracing::error!(
                        "Error counting embeddings for set {:?} during restore: {}",
                        set,
                        e
                    );
                    continue;
                }
            }
        }

        Ok(None)
    }

    /// Copies rows of `relations` from a saved database into this one.
    ///
    /// Cozo copies the stored bytes without comparing columns, so rows saved under another layout
    /// would be misread. This refuses them instead, and hides the unchecked method of the inner
    /// `Db`. It also refuses rows of another [`DATA_FORMAT`], whose columns are the same and whose
    /// values mean something else.
    pub fn import_from_backup(
        &self,
        backup: impl AsRef<Path>,
        relations: &[String],
    ) -> Result<(), DbError> {
        let backup = backup.as_ref();
        let saved = open_saved(backup)?;
        let format = format_of(&saved)?;
        if format != Some(DATA_FORMAT) {
            return Err(DbError::BackupFormat {
                path: backup.to_path_buf(),
                saved: format,
            });
        }
        let stored = table_names(&saved)?;
        // Names with a colon are indices, which Cozo rejects itself.
        for relation in relations.iter().filter(|name| !name.contains(':')) {
            if !stored.contains(relation) {
                return Err(DbError::BackupLacksTable {
                    path: backup.to_path_buf(),
                    relation: relation.clone(),
                });
            }
            if columns_of(&saved, relation)? != columns_of(&self.db, relation)? {
                return Err(DbError::BackupLayout {
                    path: backup.to_path_buf(),
                    relation: relation.clone(),
                });
            }
        }
        self.db.import_from_backup(backup, relations)?;
        Ok(())
    }

    /// Import a backup in two passes so embedding-set metadata is read first, allowing per-set
    /// vector relations to be created before vector rows are imported.
    pub fn import_backup_with_embeddings(&self, backup: &Path) -> Result<(), DbError> {
        self.copy_backup(backup).map(|_| ())
    }

    /// Opens a saved database as one of its own. The file is only read.
    ///
    /// It has to hold every table of the schema in the current layout. Those of tool calls and the like come along as they
    /// are. A table that ploke does not know is an error.
    pub fn open_backup(backup: &Path) -> Result<Self, PlokeError> {
        // Cozo panics when it meets a torn page or value. All that it was filling is dropped then.
        std::panic::catch_unwind(|| Self::read_backup(backup)).unwrap_or_else(|panic| {
            let text = panic.downcast_ref::<String>().map(String::as_str);
            let text = text.or_else(|| panic.downcast_ref::<&str>().copied());
            Err(DbError::BackupPanicked {
                path: backup.to_path_buf(),
                panic: text.unwrap_or("a panic without a text").to_string(),
            }
            .into())
        })
    }

    fn read_backup(backup: &Path) -> Result<Self, PlokeError> {
        let db = Self::init_with_schema()?;
        let imported = db.copy_backup(backup)?;
        let saved = open_saved(backup)?;
        let mut others = table_names(&saved)?;
        others.retain(|name| !imported.contains(name));
        let present = table_names(&db)?;
        let mut unknown = Vec::new();
        for name in others.difference(&present) {
            if !OWN_TABLES.contains(&name.as_str()) && !holds_vectors(&saved, name)? {
                unknown.push(name.clone());
            }
        }
        if !unknown.is_empty() {
            return Err(DbError::BackupUnknownTables {
                path: backup.to_path_buf(),
                tables: unknown,
            }
            .into());
        }
        for name in others.difference(&present) {
            create_table(&db, name, &columns_of(&saved, name)?)?;
        }
        db.import_from_backup(backup, &others.into_iter().collect::<Vec<_>>())?;
        Ok(db)
    }

    /// Removes the crates that are not members of this workspace, with their vectors, and gives their names.
    ///
    /// The database holds one open workspace, and search goes through all of it. Rows of the past stay, as with any
    /// other removal.
    pub async fn keep_only_workspace(
        &self,
        root: &Path,
        members: &[PathBuf],
    ) -> Result<Vec<String>, DbError> {
        // Before the crates, since none is removed while there are several workspaces.
        for row in self.workspace_rows()? {
            if Path::new(&row.root()?) != root {
                self.put_workspace_row(row, "RETRACT")?;
            }
        }
        let mut removed = Vec::new();
        for row in self.list_crate_context_rows()? {
            if !members.iter().any(|member| *member == *row.root_path) {
                self.remove_namespace(row.namespace).await?;
                removed.push(row.name);
            }
        }
        Ok(removed)
    }

    /// Replaces every table by those of `loaded`. Vector indices go with the old tables.
    ///
    /// The new tables are first filled under other names. One transaction then renames the old and the new ones, so
    /// a reader sees all of one database or all of the other, and an error leaves this database as it was.
    pub async fn replace_tables(&self, loaded: &Database) -> Result<(), PlokeError> {
        let incoming = table_names(loaded)?;
        let filled = incoming.iter().try_for_each(|name| {
            let copy = format!("incoming_{name}");
            create_table(self, &copy, &columns_of(loaded, name)?)?;
            let rows = loaded.export_relations([name].into_iter())?.into_values();
            self.import_relations(rows.map(|rows| (copy.clone(), rows)).collect())?;
            Ok::<_, DbError>(())
        });
        let swapped = match filled {
            Ok(()) => self.swap_tables(&incoming).await,
            Err(error) => Err(error.into()),
        };
        if swapped.is_err() {
            let mut left = table_names(self)?;
            left.retain(|name| {
                let name = name.strip_prefix("incoming_");
                name.is_some_and(|name| incoming.contains(name))
            });
            remove_tables(self, left)?;
        }
        swapped
    }

    /// Gives every `incoming_` table its name, and removes the tables that this database had.
    async fn swap_tables(&self, incoming: &BTreeSet<String>) -> Result<(), PlokeError> {
        let mut outgoing = table_names(self)?;
        outgoing.retain(|name| {
            let name = name.strip_prefix("incoming_");
            !name.is_some_and(|name| incoming.contains(name))
        });
        // An index keeps the name of its table when that is renamed, and then can neither be used nor removed.
        let indexed = self.indexed_sets()?;
        self.clear_hnsw_idx().await?;
        let away = outgoing
            .iter()
            .map(|name| format!("{name} -> outgoing_{name}"));
        let back = incoming
            .iter()
            .map(|name| format!("incoming_{name} -> {name}"));
        let script = format!("::rename {}", away.chain(back).join(", "));
        if let Err(error) = self.raw_query_mut(&script) {
            for set in &indexed {
                self.create_embedding_index(set)?;
            }
            return Err(error.into());
        }
        remove_tables(self, outgoing.iter().map(|name| format!("outgoing_{name}")))?;
        Ok(())
    }

    /// The embedding sets that have a vector index.
    fn indexed_sets(&self) -> Result<Vec<EmbeddingSet>, PlokeError> {
        if !table_names(self)?.contains(EmbeddingSet::RELATION_NAME) {
            return Ok(Vec::new());
        }
        let mut indexed = Vec::new();
        for set in self.list_embedding_sets()? {
            if self.is_hnsw_index_registered(&set)? {
                indexed.push(set);
            }
        }
        Ok(indexed)
    }

    /// Gives the names of the tables whose rows it copied.
    fn copy_backup(&self, backup: &Path) -> Result<HashSet<String>, DbError> {
        // Ensure base relations exist in the fresh DB.
        self.ensure_embedding_set_relation()
            .map_err(|e| DbError::Cozo(e.to_string()))?;
        let _ = self
            .ensure_active_embedding_relation()
            .map_err(|e| DbError::Cozo(e.to_string()));

        // Pass 1: import embedding_set (and active metadata if present) to discover sets.
        let first_pass: Vec<String> = vec![EmbeddingSet::RELATION_NAME.to_string()];

        self.import_from_backup(backup, &first_pass)?;

        let sets = self.list_embedding_sets()?;

        // Attempt to import active_embedding_set metadata if present in the backup; ignore missing
        // relation errors for legacy backups.
        match self.import_from_backup(backup, &[ACTIVE_EMBEDDING_SET_REL.to_string()]) {
            Err(DbError::BackupLacksTable { .. }) => {
                warn!(
                    "active_embedding_set relation not found in backup; continuing without metadata"
                );
            }
            imported => imported?,
        }

        // Create per-set relations so vector rows can import.
        for set in &sets {
            if let Err(e) = self.ensure_embedding_relation(set) {
                warn!(
                    "Failed to ensure embedding relation for set {:?} before import: {}",
                    set.rel_name(),
                    e
                );
            }
            if let Err(e) = self.ensure_vector_embedding_relation(set) {
                warn!(
                    "Failed to ensure vector relation for set {:?} before import: {}",
                    set.rel_name(),
                    e
                );
            }
        }

        let mut relations = self
            .prior_rels_for_current_schema_backup_import()
            .map_err(|e| DbError::Cozo(e.to_string()))?;
        relations.retain(|r| r != ACTIVE_EMBEDDING_SET_REL);
        for set in &sets {
            relations.push(set.rel_name().as_ref().to_string());
        }

        // Deduplicate to avoid duplicate import entries.
        let mut uniq = HashSet::new();
        relations.retain(|r| uniq.insert(r.clone()));

        self.import_from_backup(backup, &relations)?;

        self.ensure_compilation_unit_relations()
            .map_err(|e| DbError::Cozo(e.to_string()))?;

        uniq.insert(ACTIVE_EMBEDDING_SET_REL.to_string());
        Ok(uniq)
    }

    /// List all embedding sets registered in the database.
    pub fn list_embedding_sets(&self) -> Result<Vec<EmbeddingSet>, DbError> {
        let script = format!(
            "?[id, provider, model, dims, embedding_dtype, rel_name] := *{} {{ id, provider, model, dims, embedding_dtype, rel_name @ 'NOW' }}",
            EmbeddingSet::RELATION_NAME
        );

        let rows = self
            .db
            .run_script(&script, BTreeMap::new(), cozo::ScriptMutability::Immutable)
            .map_err(DbError::from)?
            .rows;

        let mut sets = Vec::new();
        for row in rows {
            let provider = to_string(&row[1])?;
            let model = to_string(&row[2])?;
            let dims = to_u64(&row[3])?;
            let dtype_tag = to_string(&row[4])?;
            let dtype = Self::parse_embedding_dtype(&dtype_tag)?;
            let shape = EmbeddingShape::new(dims as u32, dtype);
            let provider_slug = EmbeddingProviderSlug::new_from_str(&provider);
            let model_id = EmbeddingModelId::new_from_str(&model);
            sets.push(EmbeddingSet::new(provider_slug, model_id, shape));
        }

        Ok(sets)
    }

    pub async fn mock_get_nodes_for_embedding(&self) -> Result<Vec<EmbeddingData>, DbError> {
        // TODO: The CozoScript query needs to be validated and might require adjustments
        // based on the final schema. For now, we'll return mock data.
        let mock_nodes = vec![
            // Example node. In a real scenario, this would come from the database.
            // EmbeddingData {
            //     id: Uuid::new_v4(),
            //     path: PathBuf::from("/path/to/your/file.rs"),
            //     content_hash: 123456789,
            //     start_byte: 100,
            //     end_byte: 500,
            // },
        ];
        Ok(mock_nodes)
    }
    pub async fn create_new_backup_default(path: impl AsRef<Path>) -> Result<Database, PlokeError> {
        let new_db = cozo::new_cozo_mem().map_err(DbError::from)?;
        new_db.restore_backup(&path).map_err(DbError::from)?;
        // Cozo does not read the number of the last table itself, and would then put a new table on the rows of an old one.
        new_db.initialize().map_err(DbError::from)?;
        crate::type_graph::fixed_rules::register_ploke_fixed_rules(&new_db)
            .map_err(DbError::from)?;
        Ok(Self {
            db: new_db,
            active_embedding_set: Arc::new(RwLock::new(DEFAULT_EMBEDDING_SET.clone())),
        })
    }
    pub async fn create_new_backup(
        active_embedding_set: EmbeddingSet,
        path: impl AsRef<Path>,
    ) -> Result<Database, PlokeError> {
        let new_db = cozo::new_cozo_mem().map_err(DbError::from)?;
        new_db.restore_backup(&path).map_err(DbError::from)?;
        crate::type_graph::fixed_rules::register_ploke_fixed_rules(&new_db)
            .map_err(DbError::from)?;
        Ok(Self {
            db: new_db,
            active_embedding_set: Arc::new(RwLock::new(active_embedding_set)),
        })
    }

    pub fn iter_relations(&self) -> Result<impl IntoIterator<Item = String>, PlokeError> {
        let output = self.raw_query("::relations")?;
        Ok(output.rows.into_iter().filter_map(|r| {
            r.first()
                .into_iter()
                .filter_map(|c| c.get_str().iter().map(|s| s.to_string()).next())
                .next()
        }))
    }
    pub fn relations_vec(&self) -> Result<Vec<String>, PlokeError> {
        let vector = Vec::from_iter(self.iter_relations()?);
        Ok(vector)
    }

    /// Whether a search by type can find something. [`Self::type_link_gap`] says why not.
    pub fn has_typed_type_graph_relations(&self) -> Result<bool, DbError> {
        Ok(self.type_link_gap()?.is_none())
    }

    pub fn relations_vec_no_hnsw(&self) -> Result<Vec<String>, PlokeError> {
        let filtered_rels = self
            .iter_relations()?
            .into_iter()
            .filter(|s| s.ends_with(HNSW_SUFFIX));
        let vector = Vec::from_iter(filtered_rels);
        Ok(vector)
    }
    pub fn get_crate_name_id(&self, crate_name: &str) -> Result<String, DbError> {
        use serde_json::Value;

        let rows = self.raw_query("?[name, id] := *crate_context {id, name}")?;

        // Unwrap row 0
        let row = rows.rows.first().expect("no rows returned");

        // Pull the two columns out as strings
        let name = match &row[0] {
            DataValue::Str(s) => s.clone(),
            _ => panic!("Invariant Violated: name is not a string"),
        };

        let id = match &row[1] {
            DataValue::Uuid(UuidWrapper(uuid)) => uuid.to_string(), // fallback
            _ => panic!("Invariant Violated: id is not a Uuid"),
        };

        // Build the filename
        let name_id = format!("{}_{}", name, id);
        Ok(name_id)
    }

    pub fn list_crate_context_rows(&self) -> Result<Vec<CrateContextRow>, DbError> {
        let rows = self.raw_query(
            "?[id, name, namespace, root_path] := *crate_context { id, name, namespace, root_path @ 'NOW' }",
        )?;

        rows.rows
            .into_iter()
            .map(|row| {
                let id = row
                    .first()
                    .ok_or_else(|| DbError::QueryExecution("missing crate_context.id".into()))
                    .and_then(to_uuid)?;
                let name = row
                    .get(1)
                    .ok_or_else(|| DbError::QueryExecution("missing crate_context.name".into()))
                    .and_then(to_string)?;
                let namespace = row
                    .get(2)
                    .ok_or_else(|| {
                        DbError::QueryExecution("missing crate_context.namespace".into())
                    })
                    .and_then(to_uuid)?;
                let root_path = row
                    .get(3)
                    .ok_or_else(|| {
                        DbError::QueryExecution("missing crate_context.root_path".into())
                    })
                    .and_then(to_string)?;

                Ok(CrateContextRow {
                    id,
                    name,
                    namespace,
                    root_path,
                })
            })
            .collect()
    }

    /// Count all nodes belonging to a crate namespace.
    ///
    /// This counts all descendant nodes (via syntax_edge containment) starting from
    /// the file_mod roots for the given namespace.
    pub fn count_nodes_for_namespace(&self, namespace: Uuid) -> Result<usize, DbError> {
        let namespace_lit = namespace.to_string();
        let count_rows = self.raw_query(&format!(
            r#"
root[id] := *file_mod {{ owner_id: id, namespace @ 'NOW' }}, namespace = to_uuid("{namespace_lit}")
parent_of[child, parent] := *syntax_edge {{ source_id: parent, target_id: child, relation_kind: "Contains" @ 'NOW' }}
desc[id] := root[id]
desc[id] := parent_of[id, parent], desc[parent]
?[count(id)] := desc[id]
"#
        ))?;

        if count_rows.rows.is_empty() {
            return Ok(0);
        }

        let count = count_rows.rows[0]
            .first()
            .and_then(|v| v.get_int())
            .ok_or_else(|| DbError::QueryExecution("failed to get node count".into()))?;

        Ok(count as usize)
    }

    /// Count nodes that have embeddings for the given namespace.
    ///
    /// This uses the active embedding set to count how many nodes in the namespace
    /// have embeddings stored in the current active embedding relation.
    pub fn count_embedded_for_namespace(&self, namespace: Uuid) -> Result<usize, DbError> {
        let namespace_lit = namespace.to_string();
        let embedding_rel = self.with_active_set(|set| set.rel_name().to_string())?;

        let count_rows = self.raw_query(&format!(
            r#"
root[id] := *file_mod {{ owner_id: id, namespace @ 'NOW' }}, namespace = to_uuid("{namespace_lit}")
parent_of[child, parent] := *syntax_edge {{ source_id: parent, target_id: child, relation_kind: "Contains" @ 'NOW' }}
desc[id] := root[id]
desc[id] := parent_of[id, parent], desc[parent]
embedded_node[id] := desc[id], *{embedding_rel} {{ node_id: id @ 'NOW' }}
?[count(id)] := embedded_node[id]
"#
        ))?;

        if count_rows.rows.is_empty() {
            return Ok(0);
        }

        let count = count_rows.rows[0]
            .first()
            .and_then(|v| v.get_int())
            .ok_or_else(|| DbError::QueryExecution("failed to get embedded node count".into()))?;

        Ok(count as usize)
    }

    pub fn collect_namespace_inventory(
        &self,
        namespace: Uuid,
    ) -> Result<NamespaceInventory, DbError> {
        let namespace_lit = namespace.to_string();
        let context_rows = self.raw_query(&format!(
            r#"?[id, name, namespace, root_path] :=
*crate_context {{ id, name, namespace, root_path @ 'NOW' }},
namespace = to_uuid("{namespace_lit}")"#
        ))?;

        if context_rows.rows.is_empty() {
            return Err(DbError::NotFound);
        }
        if context_rows.rows.len() > 1 {
            return Err(DbError::QueryExecution(format!(
                "expected exactly one crate_context row for namespace {namespace}, found {}",
                context_rows.rows.len()
            )));
        }

        let row = &context_rows.rows[0];
        let crate_context = CrateContextRow {
            id: row
                .first()
                .ok_or_else(|| DbError::QueryExecution("missing crate_context.id".into()))
                .and_then(to_uuid)?,
            name: row
                .get(1)
                .ok_or_else(|| DbError::QueryExecution("missing crate_context.name".into()))
                .and_then(to_string)?,
            namespace: row
                .get(2)
                .ok_or_else(|| DbError::QueryExecution("missing crate_context.namespace".into()))
                .and_then(to_uuid)?,
            root_path: row
                .get(3)
                .ok_or_else(|| DbError::QueryExecution("missing crate_context.root_path".into()))
                .and_then(to_string)?,
        };

        let root_rows = self.raw_query(&format!(
            r#"?[owner_id] := *file_mod {{ owner_id, namespace @ 'NOW' }}, namespace = to_uuid("{namespace_lit}")"#
        ))?;
        let file_module_owner_ids = root_rows
            .rows
            .iter()
            .map(|row| {
                row.first()
                    .ok_or_else(|| DbError::QueryExecution("missing file_mod.owner_id".into()))
                    .and_then(to_uuid)
            })
            .collect::<Result<BTreeSet<_>, _>>()?;

        let descendant_rows = self.raw_query(&format!(
            r#"
root[id] := *file_mod {{ owner_id: id, namespace @ 'NOW' }}, namespace = to_uuid("{namespace_lit}")
parent_of[child, parent] := *syntax_edge {{ source_id: parent, target_id: child, relation_kind: "Contains" @ 'NOW' }}
desc[id] := root[id]
desc[id] := parent_of[id, parent], desc[parent]
?[id] := desc[id]
"#
        ))?;
        let descendant_ids = descendant_rows
            .rows
            .iter()
            .map(|row| {
                row.first()
                    .ok_or_else(|| DbError::QueryExecution("missing descendant id".into()))
                    .and_then(to_uuid)
            })
            .collect::<Result<BTreeSet<_>, _>>()?;

        Ok(NamespaceInventory {
            crate_context,
            file_module_owner_ids,
            descendant_ids,
        })
    }

    pub async fn remove_namespace(
        &self,
        namespace: Uuid,
    ) -> Result<NamespaceRemovalResult, DbError> {
        let inventory = self.collect_namespace_inventory(namespace)?;
        let removed_root_path = inventory.crate_context.root_path.clone();
        let removed_crate_name = inventory.crate_context.name.clone();

        let change = remove_crate(self, namespace).map_err(transform_failed)?;
        self.import_relations(self.retracted_search_rows(&change.removed)?)
            .map_err(DbError::from)?;
        self.retract_active_embedding_set_meta_for_crate_name(&removed_crate_name)?;
        let removed_workspace_member =
            self.update_workspace_metadata_after_namespace_removal(&removed_root_path)?;

        let hnsw_invalidated = self.invalidate_active_hnsw_index()?;
        // The indices of other models are still there
        self.leave_index(&change.removed)?;

        Ok(NamespaceRemovalResult {
            removed_namespace: inventory.crate_context.namespace,
            removed_crate_name,
            removed_root_path,
            removed_descendant_ids: inventory.descendant_ids,
            removed_file_module_owner_ids: inventory.file_module_owner_ids,
            removed_workspace_member,
            hnsw_invalidated,
            bm25_invalidated: true,
        })
    }

    pub fn export_namespace(&self, namespace: Uuid) -> Result<NamespaceExportArtifact, DbError> {
        let inventory = self.collect_namespace_inventory(namespace)?;
        let mut relation_exports = rows_of_crate(self, namespace)
            .map_err(transform_failed)?
            .into_iter()
            .map(|table| RelationExportRows {
                relation: table.table,
                key_fields: table.keys,
                val_fields: table.vals,
                rows: table.rows,
            })
            .collect_vec();
        let owned = relation_exports
            .iter()
            .find(|export| export.relation == CrateIds::RELATION)
            .into_iter()
            .flat_map(|export| &export.rows)
            .flat_map(|row| {
                row[2]
                    .get_slice()
                    .expect("Cozo checks the type of the column")
            })
            .map(to_uuid)
            .collect::<Result<BTreeSet<_>, _>>()?;
        let search_exports = self.search_rows_of(&owned)?;
        let mut exported_embedding_rel_names = search_exports
            .iter()
            .filter(|export| !export.rows.is_empty())
            .map(|export| export.relation.clone())
            .collect::<BTreeSet<_>>();
        relation_exports.extend(search_exports);

        let active_embedding_meta =
            self.collect_active_embedding_set_rows_for_crate_name(&inventory.crate_context.name)?;
        if let Some(rel_name) = active_embedding_meta
            .rows
            .first()
            .and_then(|row| row.get(6))
            .and_then(|value| value.get_str())
        {
            exported_embedding_rel_names.insert(rel_name.to_string());
        }
        relation_exports.push(active_embedding_meta);
        relation_exports
            .push(self.collect_embedding_set_rows_for_rel_names(&exported_embedding_rel_names)?);

        let (workspace_members, workspace_export) =
            self.collect_workspace_metadata_rows_for_root(&inventory.crate_context.root_path)?;
        relation_exports.push(workspace_export);

        Ok(NamespaceExportArtifact {
            namespace: inventory.crate_context.namespace,
            crate_context: inventory.crate_context,
            file_module_owner_ids: inventory.file_module_owner_ids,
            descendant_ids: inventory.descendant_ids,
            workspace_members,
            relation_exports,
        })
    }

    pub async fn import_namespace(
        &self,
        artifact: &NamespaceExportArtifact,
    ) -> Result<NamespaceImportResult, NamespaceImportError> {
        self.validate_namespace_import_conflicts(artifact)?;

        let embedding_set_export = Self::relation_export(artifact, EmbeddingSet::RELATION_NAME)
            .map_err(NamespaceImportError::from)?;
        self.write_rows(std::slice::from_ref(embedding_set_export))
            .map_err(NamespaceImportError::from)?;

        for row in &embedding_set_export.rows {
            let provider = to_string(&row[1]).map_err(NamespaceImportError::from)?;
            let model = to_string(&row[2]).map_err(NamespaceImportError::from)?;
            let dims = to_u64(&row[3]).map_err(NamespaceImportError::from)?;
            let dtype = Self::parse_embedding_dtype(
                &to_string(&row[4]).map_err(NamespaceImportError::from)?,
            )
            .map_err(NamespaceImportError::from)?;
            let set = EmbeddingSet::new(
                EmbeddingProviderSlug::new_from_str(&provider),
                EmbeddingModelId::new_from_str(&model),
                EmbeddingShape::new(dims as u32, dtype),
            );
            self.ensure_embedding_relation(&set)
                .map_err(NamespaceImportError::from)?;
            self.ensure_vector_embedding_relation(&set)
                .map_err(NamespaceImportError::from)?;
        }

        let active_embedding_export = Self::relation_export(artifact, ACTIVE_EMBEDDING_SET_REL)
            .map_err(NamespaceImportError::from)?;
        self.ensure_active_embedding_relation()
            .map_err(NamespaceImportError::from)?;
        self.write_rows(std::slice::from_ref(active_embedding_export))
            .map_err(NamespaceImportError::from)?;

        self.merge_workspace_metadata_from_export(artifact)
            .map_err(NamespaceImportError::from)?;
        let written_above = [
            EmbeddingSet::RELATION_NAME,
            ACTIVE_EMBEDDING_SET_REL,
            WorkspaceMetadataSchema::SCHEMA.relation,
        ];
        let exports = artifact.relation_exports.iter();
        let exports = exports.filter(|export| !written_above.contains(&export.relation.as_str()));
        self.write_rows(&exports.cloned().collect_vec())
            .map_err(NamespaceImportError::from)?;
        // The imported links say where its names led in the other database, and crates that are here can name it.
        let imported = CrateChange {
            crates: BTreeSet::from([artifact.namespace]),
            is_seen_by_others: true,
            ..CrateChange::default()
        };
        link_packages(self, &[imported], &BTreeSet::new())
            .map_err(transform_failed)
            .map_err(NamespaceImportError::from)?;

        let hnsw_invalidated = self
            .invalidate_active_hnsw_index()
            .map_err(NamespaceImportError::from)?;
        // The indices of other models lack the new vectors too
        for table in self
            .list_embedding_vector_relations()
            .map_err(NamespaceImportError::from)?
        {
            VectorIndex::of(self, &table)
                .remove()
                .map_err(NamespaceImportError::from)?;
        }

        Ok(NamespaceImportResult {
            imported_namespace: artifact.namespace,
            imported_crate_name: artifact.crate_context.name.clone(),
            imported_root_path: artifact.crate_context.root_path.clone(),
            imported_descendant_ids: artifact.descendant_ids.clone(),
            imported_file_module_owner_ids: artifact.file_module_owner_ids.clone(),
            workspace_member_added: !artifact.workspace_members.is_empty(),
            hnsw_invalidated,
            bm25_invalidated: !Self::relation_export(artifact, "bm25_doc_meta")
                .map_err(NamespaceImportError::from)?
                .rows
                .is_empty(),
        })
    }
    pub fn get_mod_info(&self, mod_id: Uuid) -> Result<QueryResult, PlokeError> {
        let ty = NodeType::Module;
        let rel = ty.relation_str();
        let keys: String = ty.keys().filter(|s| *s != "id").join(", ");
        let vals: String = ty.vals().join(", ");
        let script = format!(
            "?[file_path, {keys}, {vals}] := *file_mod{{owner_id: id, file_path, @ 'NOW' }},
                        *module{{ {keys}, {vals} @ 'NOW' }},
                        is_embedding_null = is_null(embedding)
        "
        );
        let res = self.raw_query(&script)?;
        Ok(res)
    }

    pub async fn index_embeddings(
        &mut self,
        node_type: NodeType,
        dim: usize,
    ) -> Result<(), DbError> {
        // TODO: This is so dirty.
        // I know there is a better way to do this with cozo using the BTreeMap approach.
        // Figure it out.
        let dim_string = dim.to_string();
        let embedding_query: [&str; 8] = [
            r#"::hnsw create"#,
            node_type.relation_str(),
            r#":embedding_idx { "#,
            dim_string.as_str(),
            r#": "#,
            r#"fields: [embedding"#,
            // embedding
            r#"],
        distance: Cosine,
        filter: !is_null(embedding
        "#,
            // embedding
            r#"
        )
}
"#,
        ];
        let query_string = embedding_query.concat();
        self.run_script(
            query_string.as_str(),
            BTreeMap::new(),
            cozo::ScriptMutability::Mutable,
        )
        .map_err(|e| DbError::Cozo(e.to_string()))?;

        Ok(())
    }

    pub fn update_embeddings_batch(
        &self,
        updates: Vec<(uuid::Uuid, Vec<f32>)>,
    ) -> Result<(), DbError> {
        if updates.is_empty() {
            return Ok(());
        }
        // Use multi-embedding path; active_embedding_set is validated at Database construction.
        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let active_embedding_set = self.with_active_set(|set| set.clone())?;
        self.deref().update_embeddings_batch(
            updates
                .into_iter()
                .map(|(id, v)| (id, v.into_iter().map(f32::into).collect::<Vec<f64>>()))
                .collect(),
            &active_embedding_set,
        )
    }

    /// Validate that an embedding vector is non-empty
    // #[cfg( not(feature = "multi_embedding") )]
    fn validate_embedding_vec(embedding: &[f32]) -> Result<(), DbError> {
        if embedding.is_empty() {
            Err(DbError::QueryExecution(
                "Embedding vector must not be empty".into(),
            ))
        } else {
            Ok(())
        }
    }

    /// Fetches all primary nodes that do not yet have an embedding.
    ///
    /// This query retrieves the necessary information to fetch the node's content
    /// and later associate the generated embedding with the correct node.
    pub fn get_unembedded_node_data(
        &self,
        limit: usize,
        cursor: usize,
    ) -> Result<Vec<TypedEmbedData>, PlokeError> {
        // ANCHOR: get_unembedded_node_data_primary_nodes
        let mut unembedded_data = Vec::new();
        let mut count = 0;

        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let active_embedding_set = self.with_active_set(|set| set.clone())?;
        // TODO: Awkward. Improve this.
        for t in NodeType::primary_and_assoc_nodes() {
            let nodes_of_type = self.deref().get_unembed_rel(
                t,
                limit.saturating_sub(count),
                cursor,
                active_embedding_set.clone(),
            )?;
            count += nodes_of_type.len();
            tracing::info!("=== {count} ===");
            unembedded_data.push(nodes_of_type);
        }
        Ok(unembedded_data)
        // ANCHOR_END: get_unembedded_node_data_primary_nodes
    }

    /// Fetches all primary nodes that already have an embedding.
    pub fn get_embedded_node_data(
        &self,
        limit: usize,
        cursor: usize,
    ) -> Result<Vec<TypedEmbedData>, PlokeError> {
        let mut unembedded_data = Vec::new();
        let mut count = 0;
        // TODO: Awkward. Improve this.
        for t in NodeType::primary_and_assoc_nodes() {
            let nodes_of_type = self.get_embed_rel(t, limit.saturating_sub(count), cursor)?;
            count += nodes_of_type.len();
            tracing::info!("=== {count} ===");
            unembedded_data.push(nodes_of_type);
        }
        Ok(unembedded_data)
    }

    // TODO: finish integrating get_file_data into the batch embedding process.
    // Most likely this will involve repalcing the Vec<EmbeddingData> with a hashmap.
    pub fn get_file_data(&self) -> Result<Vec<FileData>, PlokeError> {
        let script = r#"
            ?[id, file_hash, namespace, file_path] := 
                *file_mod { owner_id: id, file_hash, namespace, file_path @ 'NOW' },
                *crate_context { namespace @ 'NOW' }
        "#;

        let named_rows = self
            .db
            .run_script(script, BTreeMap::new(), cozo::ScriptMutability::Immutable)
            .map_err(|e| DbError::Cozo(e.to_string()))?;
        let query_result = QueryResult::from(named_rows);
        query_result.try_into_file_data()
    }

    pub fn count_unembedded_files(&self) -> Result<usize, DbError> {
        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let embedding_set = self.with_active_set(|set| set.clone())?;
        self.deref().count_unembedded_files(&embedding_set)
    }

    /// Retrieves ordered embedding data for a list of target nodes.
    ///
    /// This method fetches the embedding data for a specific set of nodes identified by their UUIDs,
    /// returning the results in the same order as the input IDs. It includes file path, namespace,
    /// and other metadata needed for code understanding.
    ///
    /// # Arguments
    ///
    /// * `nodes` - A vector of UUIDs representing the nodes to retrieve
    ///
    /// # Returns
    ///
    /// A result containing a vector of `EmbeddingData` structs in the same order as the input UUIDs,
    /// or an error if the query fails.
    /// This is useful for retrieving the `EmbeddingData` required to retrieve code snippets from
    /// files after finding the Ids via a search method (dense embedding search, bm25 search)
    // TODO:migrate-multi-embed-full
    // Update callsites to use new API without relying on wrapper function
    pub fn get_nodes_ordered(&self, nodes: Vec<Uuid>) -> Result<Vec<EmbeddingData>, PlokeError> {
        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let active_embedding_set = self.with_active_set(|set| set.clone())?;
        self.deref()
            .get_nodes_ordered_for_set(nodes, &active_embedding_set)
    }

    /// The vectors that these items have now in the active set. Items without one are left out.
    pub fn current_vectors(
        &self,
        items: &BTreeSet<Uuid>,
    ) -> Result<HashMap<Uuid, Vec<f32>>, DbError> {
        if items.is_empty() {
            return Ok(HashMap::new());
        }
        let set = self.with_active_set(|set| set.clone())?;
        let script = format!(
            "wanted[node_id] <- $ids
             ?[node_id, vector] := wanted[node_id], *{}{{ node_id, vector @ 'NOW' }}",
            set.rel_name
        );
        let found =
            self.run_script(&script, Self::ids_param(items), ScriptMutability::Immutable)?;
        let of_row = |row: &Vec<DataValue>| match &row[1] {
            DataValue::Vec(Vector::F32(parts)) => Ok((to_uuid(&row[0])?, parts.to_vec())),
            other => Err(DbError::QueryExecution(format!(
                "expected a vector of `F32`, found {other:?}"
            ))),
        };
        found.rows.iter().map(of_row).collect()
    }

    /// Retrieves ordered node metadata suitable for snippet reads without requiring embeddings.
    ///
    /// Search backends already return node ids. Dense search proves those ids through the active
    /// embedding index, but sparse BM25 can produce valid ids before any embedding relation has
    /// been populated. Snippet assembly needs file paths and spans for those ids regardless of
    /// which retrieval backend found them.
    pub fn get_snippet_nodes_ordered(
        &self,
        nodes: Vec<Uuid>,
    ) -> Result<Vec<EmbeddingData>, PlokeError> {
        let items = self.get_item_texts_ordered(nodes)?.into_iter();
        Ok(items.map(place_in_file).collect::<Result<_, _>>()?)
    }

    /// Like [`Self::get_snippet_nodes_ordered`], and for an item that a macro made its text.
    pub fn get_item_texts_ordered(&self, nodes: Vec<Uuid>) -> Result<Vec<ItemText>, PlokeError> {
        self.found_in_modules(nodes)
            .map(|nodes| nodes.into_iter().map(|(node, _paths)| node).collect())
    }

    /// Retrieves what is needed to read the text of all that word search covers: the code of every item, and the docs
    /// of files and impls.
    pub fn get_all_snippet_nodes(&self) -> Result<Vec<ItemText>, PlokeError> {
        let mut items = items_with_texts(self, &self.all_items()?)?;
        items.extend(all_docs(self)?.into_iter().map(ItemText::Docs));
        Ok(items)
    }

    /// The row of every item whose code search covers, as [`items_with_texts`] takes it.
    pub(crate) fn all_items(&self) -> Result<QueryResult, DbError> {
        self.raw_query(&Self::all_items_script())
    }

    fn all_items_script() -> String {
        let item_rules = NodeType::primary_and_assoc_nodes()
            .iter()
            .map(|ty| {
                let rows = ty.embeddable_in_module("id, name, tracking_hash: hash, span");
                format!("item[id, name, hash, span, module] := {rows}")
            })
            .join("\n");
        // The row of a file lists all that is in it, so it is read once and not again for each item.
        format!(
            r#"
{item_rules}
wanted_file[file] := *file_mod{{owner_id: file @ 'NOW'}}
{MODULES_IN_FILES_RULES}
file_row[file, file_path, file_hash, namespace] :=
    *file_mod{{owner_id: file, file_path, file_hash, namespace @ 'NOW'}}
?[id, name, file_path, file_hash, hash, span, namespace] :=
    item[id, name, hash, span, module],
    module_in[module, file],
    file_row[file, file_path, file_hash, namespace]
{COMPUTE_ONCE}
"#
        )
    }

    /// Retrieves ordered snippet metadata, and for each item its file and its path. The path of a
    /// associated item includes its type or trait: `crate::lamps::Lamp::new`.
    pub fn get_snippet_context_nodes_ordered(
        &self,
        nodes: Vec<Uuid>,
    ) -> Result<Vec<(ItemText, NodePaths)>, PlokeError> {
        let ids = nodes.iter().map(|id| DataValue::Uuid(UuidWrapper(*id)));
        let params = BTreeMap::from([("ids".to_string(), DataValue::List(ids.collect()))]);
        let script = r#"
?[id] := id in $ids, *method{id @ 'NOW'}
?[id] := id in $ids, *assoc_const{id @ 'NOW'}
?[id] := id in $ids, *assoc_type{id @ 'NOW'}
"#;
        let associated = self
            .run_script(script, params, ScriptMutability::Immutable)
            .map_err(DbError::from)?;
        let associated = associated.rows.iter().map(|row| to_uuid(&row[0]));
        let associated = associated.collect::<Result<HashSet<Uuid>, _>>()?;

        let mut found = self.found_in_modules(nodes)?;
        for (node, paths) in &mut found {
            if associated.contains(&node.id()) {
                let owner = assoc_owner(self, node.id())?;
                let module = &paths.canon[..paths.canon.len() - node.name().len()];
                paths.canon = format!("{module}{owner}::{}", node.name());
            }
        }
        Ok(found)
    }

    /// In the order of `nodes`: items by their code, files and impls by their docs. What has neither is left out.
    fn found_in_modules(&self, nodes: Vec<Uuid>) -> Result<Vec<(ItemText, NodePaths)>, PlokeError> {
        let items = self.snippet_nodes_in_modules(nodes.clone())?;
        if items.len() == nodes.len() {
            return Ok(items);
        }
        let mut others: BTreeSet<Uuid> = nodes.iter().copied().collect();
        for (item, _) in &items {
            others.remove(&item.id());
        }
        let docs = docs_of(self, &others)?;
        let mut items = items.into_iter().peekable();
        let in_order = nodes.iter().filter_map(|id| {
            items
                .next_if(|(item, _)| item.id() == *id)
                .or_else(|| docs.get(id).cloned())
        });
        Ok(in_order.collect())
    }

    /// Retrieves ordered snippet metadata and the path `module::name` in one strict batch query.
    fn snippet_nodes_in_modules(
        &self,
        nodes: Vec<Uuid>,
    ) -> Result<Vec<(ItemText, NodePaths)>, PlokeError> {
        if nodes.is_empty() {
            return Ok(Vec::new());
        }

        let has_node_rule = NodeType::primary_and_assoc_nodes()
            .iter()
            .map(|ty| {
                format!(
                    r#"
snippet_node[id, name, hash, span] := wanted[id],
    *{rel}{{id, name, tracking_hash: hash, span @ 'NOW'}}
"#,
                    rel = ty.relation_str()
                )
            })
            .join("\n");

        let script = format!(
            r#"
target_ids[id, ordering] <- $data

wanted[id] := target_ids[id, ordering]
{ABOVE_WANTED_RULES}

# The item around an associated item is its impl or trait
in_module[id] := wanted[id], outer_of[id, outer], *module{{id: outer @ 'NOW'}}
own_module[id, mod_id] := in_module[id], outer_of[id, mod_id]
own_module[id, mod_id] := wanted[id], not in_module[id], outer_of[id, owner_id], outer_of[owner_id, mod_id]

{has_node_rule}

batch[id, name, file_path, file_hash, hash, span, namespace, canon_path, ordering] :=
    target_ids[id, ordering],
    snippet_node[id, name, hash, span],
    above[id, mod_id],
    *file_mod {{ owner_id: mod_id, file_path, file_hash, namespace @ 'NOW'}},
    own_module[id, own_id],
    *module{{id: own_id, path: canon_path @ 'NOW'}}

?[id, name, file_path, file_hash, hash, span, namespace, canon_path, ordering] :=
    batch[id, name, file_path, file_hash, hash, span, namespace, canon_path, ordering]
:sort ordering
{COMPUTE_ONCE}
"#,
            has_node_rule = has_node_rule
        );

        let ids_data: Vec<DataValue> = nodes
            .into_iter()
            .enumerate()
            .map(|(i, id)| {
                DataValue::List(vec![
                    DataValue::Uuid(UuidWrapper(id)),
                    DataValue::from(i as i64),
                ])
            })
            .collect();

        let mut params = BTreeMap::new();
        params.insert("data".into(), DataValue::List(ids_data));

        let query_result = self
            .run_script(&script, params, ScriptMutability::Immutable)
            .map(QueryResult::from)
            .map_err(DbError::from)
            .map_err(PlokeError::from)?;

        let paths = node_paths(&query_result)?;
        let items = items_with_texts(self, &query_result)?;
        Ok(items.into_iter().zip(paths).collect())
    }

    // TODO:migrate-multi-embed-full
    // Update callsites to use new API without relying on wrapper function
    pub fn get_unembed_rel(
        &self,
        node_type: NodeType,
        limit: usize,
        cursor: usize,
    ) -> Result<TypedEmbedData, PlokeError> {
        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let active_embedding_set = self.with_active_set(|set| set.clone())?;
        self.deref()
            .get_unembed_rel(node_type, limit, cursor, active_embedding_set)
    }

    pub fn get_embed_rel(
        &self,
        node_type: NodeType,
        limit: usize,
        cursor: usize,
    ) -> Result<TypedEmbedData, PlokeError> {
        let mut base_script = String::new();
        // TODO: Add pre-registered fixed rules to the system.
        let base_script_start = r#"
    parent_of[child, parent] := *syntax_edge{source_id: parent, target_id: child, relation_kind: "Contains"}

    ancestor[desc, asc] := parent_of[desc, asc]
    ancestor[desc, asc] := parent_of[desc, intermediate], ancestor[intermediate, asc]

    has_embedding[id, name, hash, span] := *"#;
        let base_script_end = r#" {id, name, tracking_hash: hash, span, embedding}, !is_null(embedding)

    is_root_module[id] := *module{id}, *file_mod {owner_id: id}

    batch[id, name, file_path, file_hash, hash, span, namespace] := 
        has_embedding[id, name, hash, span],
        ancestor[id, mod_id],
        is_root_module[mod_id],
        *file_mod { owner_id: mod_id, file_path, file_hash, namespace },

    ?[id, name, file_path, file_hash, hash, span, namespace] := 
        batch[id, name, file_path, file_hash, hash, span, namespace]
        :sort id
        :limit $limit
     "#;
        let rel_name = node_type.relation_str();

        base_script.push_str(base_script_start);
        base_script.push_str(rel_name);
        base_script.push_str(base_script_end);

        // Create parameters map
        let mut params = BTreeMap::new();
        params.insert("limit".into(), DataValue::from(limit as i64));
        params.insert("cursor".into(), DataValue::from(cursor as i64));

        let query_result = self
            .db
            .run_script(&base_script, params, cozo::ScriptMutability::Immutable)
            .map_err(|e| DbError::Cozo(e.to_string()))?;
        let count_more_flat = query_result.rows.iter().flatten().count();
        let count_less_flat = query_result.rows.len();
        tracing::info!("== more_flat: {count_more_flat} | less_flat: {count_less_flat} ==");
        let more_flat_row = query_result.rows.iter().flatten().next();
        let less_flat_row = query_result.rows.first();
        tracing::info!("== \nmore_flat: {more_flat_row:?}\nless_flat: {less_flat_row:?}\n ==");
        Ok(items_of_type(self, &query_result.into(), node_type)?)
    }

    /// [`EmbeddingExt::list_pending`] for the active embedding set.
    pub fn list_pending(&self) -> Result<Vec<PendingItem>, PlokeError> {
        let active_set = self.with_active_set(|set| set.clone())?;
        self.deref().list_pending(&active_set)
    }

    /// [`EmbeddingExt::read_pending`] for the active embedding set.
    pub fn read_pending(&self, items: &[PendingItem]) -> Result<Vec<TypedEmbedData>, PlokeError> {
        let active_set = self.with_active_set(|set| set.clone())?;
        self.deref().read_pending(items, &active_set)
    }

    /// [`EmbeddingExt::embed_unchanged`] for the active embedding set.
    pub fn embed_unchanged(&self, vectors: Vec<VectorOfText>) -> Result<BTreeSet<Uuid>, DbError> {
        let active_set = self.with_active_set(|set| set.clone())?;
        self.deref().embed_unchanged(vectors, &active_set)
    }

    // TODO:migrate-multi-embed-full
    // Update callsites to use new API without relying on wrapper function
    pub fn get_rel_with_cursor(
        &self,
        node_type: NodeType,
        limit: usize,
        cursor: Uuid,
    ) -> Result<TypedEmbedData, PlokeError> {
        tracing::debug!(
            target: "ploke-db::database",
            rel = %node_type.relation_str(),
            limit,
            cursor = %cursor,
            "delegating get_rel_with_cursor to multi_embedding_db impl",
        );
        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let active_embedding_set = self.with_active_set(|set| set.clone())?;
        self.deref()
            .get_rel_with_cursor(node_type, limit, cursor, &active_embedding_set)
    }

    /// Gets the primary node typed embed data needed to update the nodes in the database
    /// that are within the given file.
    /// Note that this does not include the module nodes for the files themselves.
    /// This is useful when doing a partial update of the database following change detection in
    /// previously parsed and inserted files.
    // WARN: This needs to be tested
    #[allow(unreachable_code)]
    // TODO:migrate-multi-embed-full
    // Decide if this needs to exist or if it has been fully supplanted
    pub fn get_nodes_by_file_with_cursor(
        &self,
        node_type: NodeType,
        limit: usize,
        cursor: Uuid,
    ) -> Result<TypedEmbedData, PlokeError> {
        todo!();
        let ancestor_rule = r#"
parent_of[child, parent] := *syntax_edge{source_id: parent, target_id: child, relation_kind: "Contains"}

ancestor[desc, asc] := parent_of[desc, asc]
ancestor[desc, asc] := parent_of[desc, intermediate], ancestor[intermediate, asc],
    *file_mod{owner_id: asc}
        "#;

        let mut query: String = String::new();
        query.push_str(ancestor_rule);

        let needs_update_start = r#"
needs_update[id, name, hash, span] :=
        "#;
        query.push_str(needs_update_start);

        let rel_name = node_type.relation_str();

        // TODO: Change this function to apply to all types at once, rather than the per-type
        // approach we are using right now. This requires that we somehow encode the type of the
        // node within the relation - if possible, use the node relation name for this, if that is
        // not possible (due to cozo rules or something, add a new field to the relations, probably
        // using the discriminant of the enum PrimaryNodeType)
        // let primary_nodes = NodeType::primary_nodes();
        // for (i, primary_node) in primary_nodes.iter().enumerate() {
        //     query.push_str(&format!(
        //     "*{} {{ id, tracking_hash, span }}",
        //         primary_node.relation_str()
        //     ));
        //     if i + 1 < primary_nodes.len() {
        //         query.push_str(" or ")
        //     }
        // }

        let batch_rule = r#"
batch[id, name, target_file, file_hash, hash, span, namespace, string_id] :=
    needs_update[id, name, hash, span],
    ancestor[id, mod_id],
    is_root_module[mod_id],
    *file_mod {owner_id: mod_id, file_path: target_file, file_hash, namespace },
    target_file = "crates/ploke-tui/src/lib.rs",
    to_string(id) > to_string($cursor),
    string_id = to_string(id)
        "#;
        query.push_str(batch_rule);

        let final_query = r#"
?[id, name, target_file, file_hash, hash, span, namespace, string_id] :=
    batch[id, name, target_file, file_hash, hash, span, namespace, string_id]
    :sort string_id
    :limit $limit
        "#;
        query.push_str(final_query);

        let rel_name = node_type.relation_str();

        let mut params: BTreeMap<String, DataValue> = BTreeMap::new();
        params.insert("limit".into(), DataValue::from(limit as i64));
        params.insert("cursor".into(), DataValue::Uuid(UuidWrapper(cursor)));

        let query_result = self
            .db
            .run_script(&query, BTreeMap::new(), cozo::ScriptMutability::Immutable)
            .inspect_err(|e| tracing::error!("{e}"))
            .map_err(|e| DbError::Cozo(e.to_string()))?;

        let less_flat_row = query_result.rows.first();
        let count_less_flat = query_result.rows.len();
        if let Some(lfr) = less_flat_row {
            tracing::info!(
                "\n{:=^80}\n== less_flat: {count_less_flat} ==\n== less_flat: {less_flat_row:?} ==\nlimit: {limit}",
                rel_name
            );
        }
        Ok(items_of_type(self, &query_result.into(), node_type)?)
    }

    pub fn count_unembedded_nonfiles(&self) -> Result<usize, DbError> {
        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let active_embedding_set = self.with_active_set(|set| set.clone())?;
        self.deref()
            .count_unembedded_nonfiles(&active_embedding_set)
    }

    pub fn count_pending_embeddings(&self) -> Result<usize, DbError> {
        use crate::multi_embedding::db_ext::EmbeddingExt;

        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let embedding_set = self.with_active_set(|set| set.clone())?;
        let inner_db = &self.db;
        inner_db.count_pending_embeddings(&embedding_set)
    }

    pub fn into_usize(named_rows: NamedRows) -> Result<usize, DbError> {
        named_rows
            .rows
            .first()
            .and_then(|row| row.first())
            .and_then(|v| v.get_int())
            .inspect(|v| trace!("the value in first row, first cell is: {:?}", v))
            .map(|n| n as usize)
            .ok_or(DbError::NotFound)
    }

    pub fn get_pending_test(&self) -> Result<NamedRows, DbError> {
        use crate::multi_embedding::db_ext::EmbeddingExt;
        let mut rows = Vec::new();
        let limit: usize = 10_000;

        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let active_embedding_set = self.with_active_set(|set| set.clone())?;
        for node_type in NodeType::primary_and_assoc_nodes() {
            let typed = self
                .deref()
                .get_rel_with_cursor(node_type, limit, Uuid::nil(), &active_embedding_set)
                .map_err(|e| DbError::QueryExecution(e.to_string()))?;
            for emb in typed.v {
                // Order: [id, at (placeholder), name] to match the indexer's expectations.
                rows.push(vec![
                    DataValue::Uuid(UuidWrapper(emb.id)),
                    DataValue::Str("NOW".into()), // placeholder for 'at' timestamp
                    DataValue::Str(emb.name.clone().into()),
                ]);
            }
        }
        Ok(NamedRows {
            headers: vec!["id".into(), "at".into(), "name".into()],
            rows,
            next: None,
        })
    }

    /// Upsert BM25 document metadata in a batch transaction
    ///
    /// This method inserts or updates BM25 document metadata for multiple documents in a single
    /// database transaction. Each document is identified by its UUID and contains metadata needed
    /// for BM25 scoring including a tracking hash, tokenizer version, and token length.
    pub fn upsert_bm25_doc_meta_batch(
        &self,
        docs: impl IntoIterator<Item = (Uuid, DocMeta)>,
    ) -> Result<(), DbError> {
        // Convert docs to DataValue format
        let docs_data: Vec<DataValue> = docs
            .into_iter()
            .map(|(id, doc_meta)| {
                let DocMeta {
                    token_length,
                    tracking_hash,
                    namespace: _,
                } = doc_meta;
                DataValue::List(vec![
                    DataValue::Uuid(UuidWrapper(id)),
                    DataValue::Uuid(UuidWrapper(tracking_hash.0)),
                    DataValue::Str(TOKENIZER_VERSION.into()),
                    DataValue::Num(cozo::Num::Int(token_length as i64)),
                ])
            })
            .collect();

        let mut params = BTreeMap::new();
        params.insert("docs".to_string(), DataValue::List(docs_data));

        let script = r#"
            # Upsert document metadata
            docs_data[id, tracking_hash, tokenizer_version, token_length] <- $docs
            ?[id, tracking_hash, tokenizer_version, token_length, at] := 
                docs_data[id, tracking_hash, tokenizer_version, token_length],
                at = 'ASSERT'

            :put bm25_doc_meta { id => tracking_hash, tokenizer_version, token_length, at }
        "#;

        self.run_script(script, params, cozo::ScriptMutability::Mutable)
            .map_err(|e| DbError::Cozo(e.to_string()))?;

        Ok(())
    }

    /// Print counts of various information relevent to a given embedding set.
    ///
    /// The printed information shows the debug print, and will not error if the relation is not
    /// found in the database.
    ///
    /// There is also a helper function `debug_print_counts_active` to for convencience to instead
    /// print the database's currently active embedding set.
    pub fn debug_print_counts(&self, embedding_set: &EmbeddingSet) {
        let unembedded_files = self.count_unembedded_files();
        let unembedded_non_files = self.count_unembedded_nonfiles();
        let all_common_nodes = self.count_common_nodes();
        let all_pending = self.count_pending_embeddings();
        let all_emb_complete = self.count_complete_embeddings(embedding_set);
        let all_embedded_rows = self.count_embeddings_for_set(embedding_set);
        debug!(
            r#"Counts:
    unembedded_files = {unembedded_files:?}
    unembedded_non_files = {unembedded_non_files:?}
    all_common_nodes = {all_common_nodes:?}
    all_pending = {all_pending:?}
    all_emb_complete = {all_emb_complete:?}
    all_embedded_rows = {all_embedded_rows:?}

    embedded (all) / non-embedded (common) = {all_embedded_rows:?}/{all_common_nodes:?}"#
        );
    }

    /// Helper function `debug_print_counts_active` to for convencience to instead print the
    /// database's currently active embedding set.
    ///
    /// See `debug_print_counts` for the more general version that accepts a given embedding set.
    pub fn debug_print_counts_active(&self) {
        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let active_embedding_set = self.with_active_set(|set| set.clone()).unwrap();
        self.debug_print_counts(&active_embedding_set);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeSet, HashSet};

    /// The row of a file lists all that is in the file. Until 2026-12-29 it was read again for each of these items,
    /// so that the time grew with the square of the length of a file: 7 s for `ash`.
    #[test]
    fn the_row_of_a_file_is_read_once_for_all_its_items() -> Result<(), PlokeError> {
        let db = Database::init_with_schema()?;
        let plan = db.raw_query(&format!("::explain {{ {} }}", Database::all_items_script()))?;
        let column = |name: &str| {
            let found = plan.headers.iter().position(|head| head == name);
            found.unwrap_or_else(|| panic!("no {name} in {:?}", plan.headers))
        };
        let (op, table) = (column("op"), column("ref"));
        let rule_of = |row: &[DataValue]| {
            (
                row[column("stratum")].clone(),
                row[column("rule_idx")].clone(),
            )
        };
        let of_files = plan
            .rows
            .iter()
            .filter(|row| row[table].get_str() == Some(":file_mod"));
        let rules: Vec<_> = of_files.map(|row| rule_of(row)).collect();
        assert_eq!(rules.len(), 2, "one rule for the IDs, one for the rest");
        // A rule that joins the table with others reads a row again for each row that it is joined with.
        let steps = plan.rows.iter().filter(|row| rules.contains(&rule_of(row)));
        let joins: Vec<_> = steps
            .filter(|row| row[op].get_str().is_some_and(|op| op.ends_with("join")))
            .collect();
        assert!(joins.is_empty(), "{joins:?}");
        // The links are not read: many of them lead to derived impls, which no search shows.
        let mut tables = plan.rows.iter().map(|row| &row[table]);
        assert!(tables.all(|name| name.get_str() != Some(":syntax_edge")));
        Ok(())
    }

    /// The columns `module_id` and `owner_id` lead to the same files as the links do.
    #[test]
    fn all_items_are_what_the_links_lead_to() -> Result<(), PlokeError> {
        let db = fresh_local_backup_fixture_db(&FIXTURE_NODES_CANONICAL)?;
        let rules = NodeType::primary_and_assoc_nodes().map(|ty| {
            let rows = ty.embeddable_rows("id");
            format!("item[id] := {rows}")
        });
        let script = format!(
            r#"
{}
wanted_file[file] := *file_mod{{owner_id: file @ 'NOW'}}
{FILE_CONTENTS_RULES}
?[id, file_path] := item[id], in_file[id, file], id != file, *file_mod{{owner_id: file, file_path @ 'NOW'}}
{COMPUTE_ONCE}
"#,
            rules.join("\n")
        );
        let by_links: BTreeSet<_> = db.raw_query(&script)?.rows.into_iter().collect();
        let found = db.all_items()?.rows.into_iter();
        let found: Vec<_> = found
            .map(|row| vec![row[0].clone(), row[2].clone()])
            .collect();
        assert_eq!(found.len(), by_links.len(), "no item twice");
        assert_eq!(found.into_iter().collect::<BTreeSet<_>>(), by_links);
        // Nothing has a vector yet.
        db.ensure_vector_embedding_relation(&EmbeddingSet::default())?;
        let pending = db.list_pending()?;
        let pending: BTreeSet<_> = pending.iter().map(|item| item.id).collect();
        let ids = by_links.iter().map(|row| to_uuid(&row[0]));
        assert_eq!(pending, ids.collect::<Result<_, _>>()?);
        assert!(!pending.is_empty());
        Ok(())
    }

    use super::*;
    use crate::Database;
    use crate::DbError;
    use crate::RestoredEmbeddingSet;
    use crate::multi_embedding::db_ext::{EmbeddingExt, FILE_CONTENTS_RULES};
    use crate::multi_embedding::hnsw_ext::HnswExt;
    use crate::multi_embedding::schema::CozoEmbeddingSetExt;
    use cozo::{Db, MemStorage, ScriptMutability};
    use ploke_core::TrackingHash;
    use ploke_core::embeddings::{
        EmbeddingModelId, EmbeddingProviderSlug, EmbeddingSet, EmbeddingShape,
    };
    use ploke_test_utils::fixture_dbs::FixtureDb;
    use ploke_transform::schema::assoc_nodes::MethodNodeSchema;
    use ploke_transform::schema::create_schema_all;
    use tracing::error;
    use tracing::info;

    fn fresh_local_backup_fixture_db(fixture: &'static FixtureDb) -> Result<Database, PlokeError> {
        let db = Database::init_with_schema()?;
        let fixture_path = fixture.checked_path()?.into_path();
        match fixture.import_mode {
            ploke_test_utils::fixture_dbs::FixtureImportMode::PlainBackup => {
                let prior_rels = db.prior_rels_for_current_schema_backup_import()?;
                db.import_from_backup(&fixture_path, &prior_rels)
                    .map_err(DbError::from)?;
            }
            ploke_test_utils::fixture_dbs::FixtureImportMode::BackupWithEmbeddings => {
                db.import_backup_with_embeddings(&fixture_path)?;
            }
        }
        db.ensure_compilation_unit_relations()?;
        Ok(db)
    }
    use tracing::Level;
    use tracing::trace;
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    use uuid::Uuid;

    use ploke_test_utils::{
        FIXTURE_NODES_CANONICAL, WS_FIXTURE_01_CANONICAL, fresh_backup_fixture_db, workspace_root,
    };

    fn setup_db() -> Database {
        let db = Db::new(MemStorage::default()).unwrap();
        db.initialize().unwrap();
        create_schema_all(&db).unwrap();
        Database::new(db)
    }

    #[test]
    fn update_embeddings_batch_empty() -> Result<(), DbError> {
        let db = setup_db();
        db.update_embeddings_batch(vec![])?;
        // Should not panic/error with empty input
        Ok(())
    }

    #[test]
    fn typed_type_graph_presence_probe_handles_empty_schema_relations() -> Result<(), PlokeError> {
        let db = Database::init_with_schema()?;

        let has_typed_graph = db
            .has_typed_type_graph_relations()
            .expect("typed graph presence probe should be syntactically valid");

        assert!(
            !has_typed_graph,
            "fresh schema may register typed graph relations, but empty relations should not enable type-context expansion"
        );
        Ok(())
    }

    #[test]
    fn import_rejects_rows_saved_in_another_layout() -> Result<(), PlokeError> {
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().join("current.sqlite");
        let source = Database::init_with_schema()?;
        source.ensure_embedding_set_relation()?;
        source.write_backup_to_path(&current)?;

        // The layout of `param` before its key included `param_index`.
        source.raw_query_mut("::remove param")?;
        source.raw_query_mut(
            ":create param { function_id: Uuid, type_id: Uuid, at: Validity => \
             is_mutable: Bool, is_self: Bool, name: String?, param_index: Int }",
        )?;
        let old = dir.path().join("old.sqlite");
        source.write_backup_to_path(&old)?;

        let target = Database::init_with_schema()?;
        let relations = target.prior_rels_for_current_schema_backup_import()?;
        target.import_from_backup(&current, &relations)?;
        let error = target.import_from_backup(&old, &relations).unwrap_err();
        assert!(
            matches!(&error, DbError::BackupLayout { relation, .. } if relation == "param"),
            "unexpected error: {error}"
        );
        // The path that loads a saved workspace must refuse it too.
        let error = Database::init_with_schema()?
            .import_backup_with_embeddings(&old)
            .unwrap_err();
        assert!(matches!(error, DbError::BackupLayout { .. }), "{error}");

        // A database saved before the table `crate_ids` existed.
        let source = Database::init_with_schema()?;
        source.ensure_embedding_set_relation()?;
        source.raw_query_mut("::remove crate_ids")?;
        let older = dir.path().join("older.sqlite");
        source.write_backup_to_path(&older)?;
        let error = Database::init_with_schema()?
            .import_backup_with_embeddings(&older)
            .unwrap_err();
        assert!(
            matches!(&error, DbError::BackupLacksTable { relation, .. } if relation == "crate_ids"),
            "unexpected error: {error}"
        );
        assert!(
            error.to_string().contains("Index the code again"),
            "{error}"
        );
        Ok(())
    }

    /// A database with a row that holds `name`, one embedding and the vector index over it.
    fn indexed_db(name: &str) -> Result<Database, PlokeError> {
        let db = Database::init_with_schema()?;
        db.setup_multi_embedding()?;
        let set = db.with_active_set(|set| set.clone())?;
        let vector = vec![0.5; set.dims() as usize];
        db.update_embeddings_batch(vec![(Uuid::from_u128(1), vector)])?;
        db.raw_query_mut(&format!(
            "?[id, at, file_path] <- [[to_uuid('00000000-0000-0000-0000-000000000001'), 'ASSERT', '{name}']]
             :create source_note {{ id, at: Validity => file_path: String }}"
        ))?;
        crate::create_index_for_set(&db, &set)?;
        assert!(db.is_hnsw_index_registered(&set)?);
        Ok(db)
    }

    #[tokio::test]
    async fn a_database_with_a_vector_index_is_cleared() -> Result<(), PlokeError> {
        let db = indexed_db("one")?;
        db.clear_hnsw_idx().await?;
        let relations = db.relations_vec()?;
        assert!(
            !relations
                .iter()
                .any(|name| name.contains(':') || is_index_table(name)),
            "{relations:?}"
        );
        db.clear_relations().await?;
        assert_eq!(db.relations_vec()?, Vec::<String>::new());
        Ok(())
    }

    /// The rows of the table that leads from a vector to its items.
    fn items_in_index(db: &Database) -> Result<Vec<Vec<cozo::DataValue>>, PlokeError> {
        let table = db.with_active_set(|set| set.rel_name.to_string())?;
        let script =
            format!("?[vector_id, node_id] := *{table}_distinct_items {{ vector_id, node_id }}");
        Ok(db.raw_query(&script)?.rows)
    }

    /// Every row of every table, old ones too.
    fn rows(db: &Database) -> BTreeMap<String, Vec<cozo::DataValue>> {
        let names = table_names(db).unwrap().into_iter();
        let tables = db.export_relations(names).unwrap().into_iter();
        tables
            .map(|(name, table)| {
                let rows = table.rows.into_iter().map(cozo::DataValue::List);
                (name, rows.collect())
            })
            .collect()
    }

    #[tokio::test]
    async fn tables_are_replaced_by_those_of_another_database() -> Result<(), PlokeError> {
        let (db, other) = (indexed_db("one")?, indexed_db("two")?);
        // Each has a table that the other lacks.
        db.raw_query_mut(":create only_here { id: Int }")?;
        other.raw_query_mut(
            "?[id, words] <- [[1, ['a', null]]] :create only_there { id: Int => words: [String?] }",
        )?;
        let expected = rows(&other);

        db.replace_tables(&other).await?;

        assert_eq!(rows(&db), expected);
        assert_eq!(rows(&other), expected);
        let relations = db.relations_vec()?;
        assert!(
            !relations
                .iter()
                .any(|name| name.contains(':') || is_index_table(name)),
            "{relations:?}"
        );
        let set = db.with_active_set(|set| set.clone())?;
        crate::create_index_for_set(&db, &set)?;
        // The file of a database with renamed tables can be opened too.
        db.put_active_embedding_set_meta("two", &set)?;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("saved.sqlite");
        db.write_backup_to_path(&file)?;
        let error = Database::open_backup(&file).expect_err("tables that ploke does not know");
        let error = error.to_string();
        assert!(
            error.contains(
                "tables that this version of ploke does not know: only_there, source_note."
            ),
            "{error}"
        );
        let saved = Database::create_new_backup_default(&file).await?;
        assert_eq!(rows(&saved), rows(&db));
        db.raw_query_mut("::remove only_there, source_note")?;
        std::fs::remove_file(&file).unwrap();
        db.write_backup_to_path(&file)?;
        assert_eq!(rows(&Database::open_backup(&file)?), rows(&db));
        // The index is not in the file, and still here.
        let saved = Database::create_new_backup_default(&file).await?;
        let expected: Vec<_> = rows(&db).into_keys().collect();
        assert_eq!(saved.relations_vec()?, expected);
        assert_eq!(items_in_index(&db)?.len(), 1);
        Ok(())
    }

    #[test]
    fn a_saved_file_can_have_vectors_of_a_set_without_a_row() -> Result<(), PlokeError> {
        let db = Database::init_with_schema()?;
        crate::create_index_primary(&db)?;
        assert_eq!(db.list_embedding_sets()?, []);
        let table = db.with_active_set(|set| set.rel_name.to_string())?;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("saved.sqlite");
        db.write_backup_to_path(&file)?;
        assert!(rows(&Database::open_backup(&file)?).contains_key(&table));

        // The name alone is not enough.
        db.raw_query_mut(":create emb_notes_3 { node_id: Uuid => vector: <F32; 3> }")?;
        std::fs::remove_file(&file).unwrap();
        db.write_backup_to_path(&file)?;
        let error = Database::open_backup(&file).expect_err("a table that ploke does not know");
        let error = error.to_string();
        assert!(error.contains("does not know: emb_notes_3."), "{error}");
        Ok(())
    }

    /// ploke makes these when the first conversation or tool call is stored.
    #[test]
    fn a_saved_file_can_have_tables_of_conversations() -> Result<(), PlokeError> {
        let db = Database::init_with_schema()?;
        db.setup_multi_embedding()?;
        let before = table_names(&db)?;
        let turn = crate::observability::ConversationTurn {
            id: Uuid::from_u128(1),
            parent_id: None,
            message_id: Uuid::from_u128(2),
            kind: "user".to_string(),
            content: "hello".to_string(),
            thread_id: None,
            created_at: crate::observability::Validity {
                at: 0,
                is_valid: true,
            },
        };
        crate::observability::ObservabilityStore::upsert_conversation_turn(&db, turn)?;
        let made = table_names(&db)?;
        assert!(made.difference(&before).eq(&OWN_TABLES), "{made:?}");
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("saved.sqlite");
        db.write_backup_to_path(&file)?;
        let opened = rows(&Database::open_backup(&file)?);
        for table in OWN_TABLES {
            assert_eq!(opened[table], rows(&db)[table], "{table}");
        }
        assert_eq!(opened["conversation_turn"].len(), 1);
        Ok(())
    }

    /// SQLite keeps the space of removed rows in the file, so an index that was removed from it would still take its size.
    #[test]
    fn a_vector_index_takes_no_space_in_a_saved_file() -> Result<(), PlokeError> {
        let db = Database::init_with_schema()?;
        db.setup_multi_embedding()?;
        let set = db.with_active_set(|set| set.clone())?;
        let item = |place: usize| {
            let mut vector = vec![0.5; set.dims() as usize];
            // Cozo takes a minute for 100 vectors that are all equally far from each other
            vector[place] = 1.0 + place as f32;
            (Uuid::new_v4(), vector)
        };
        db.update_embeddings_batch((0..100).map(item).collect())?;
        let dir = tempfile::tempdir().unwrap();
        let saved_size = |name: &str| -> Result<u64, PlokeError> {
            let file = dir.path().join(name);
            db.write_backup_to_path(&file)?;
            Ok(std::fs::metadata(file).unwrap().len())
        };
        let without = saved_size("without")?;
        crate::create_index_for_set(&db, &set)?;
        let with = saved_size("with")?;

        let page = 4096;
        assert!(with <= without + 2 * page, "{without} -> {with} bytes");
        let files = std::fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(files, 2, "a file is left behind");
        Ok(())
    }

    #[tokio::test]
    async fn tables_that_cannot_be_replaced_stay() -> Result<(), PlokeError> {
        // The first name is taken when the old tables are renamed, the second when the new ones are filled.
        for taken in ["outgoing_method", "incoming_method"] {
            let (db, other) = (indexed_db("one")?, indexed_db("two")?);
            db.raw_query_mut(&format!(":create {taken} {{ id: Int }}"))?;
            let mut before = rows(&db);
            let items = items_in_index(&db)?;
            assert_eq!(items.len(), 1);

            db.replace_tables(&other).await.expect_err("a taken name");

            // What is left of an earlier attempt goes, so that the next one works.
            if taken.starts_with("incoming_") {
                before.remove(taken);
                assert_eq!(rows(&db), before);
                db.replace_tables(&other).await?;
                assert_eq!(rows(&db), rows(&other));
                continue;
            }
            assert_eq!(rows(&db), before);
            let set = db.with_active_set(|set| set.clone())?;
            assert!(db.is_hnsw_index_registered(&set)?, "the index is gone");
            assert_eq!(items_in_index(&db)?, items);
        }
        Ok(())
    }

    #[tokio::test]
    async fn an_import_into_a_database_without_tables_fails() -> Result<(), PlokeError> {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("saved.sqlite");
        indexed_db("one")?.write_backup_to_path(&file)?;
        let db = Database::init_with_schema()?;
        db.clear_relations().await?;
        db.import_backup_with_embeddings(&file)
            .expect_err("there are no tables for the rows");
        Ok(())
    }

    #[tokio::test]
    async fn backup_restore_registers_ploke_fixed_rules() -> Result<(), PlokeError> {
        let source = Database::init_with_schema()?;
        let path =
            std::env::temp_dir().join(format!("ploke-db-fixed-rules-{}.sqlite", Uuid::new_v4()));
        source.write_backup_to_path(&path)?;

        let restored = Database::create_new_backup_default(&path).await?;
        let rows = restored.raw_query(
            r#"
            roots[type_use_id, owner_id, root_type_id] :=
                type_use_id = to_uuid("00000000-0000-0000-0000-000000000001"),
                owner_id = to_uuid("00000000-0000-0000-0000-000000000002"),
                root_type_id = to_uuid("00000000-0000-0000-0000-000000000003")

            contains[parent_type_id, child_type_id] :=
                parent_type_id = to_uuid("00000000-0000-0000-0000-000000000003"),
                child_type_id = to_uuid("00000000-0000-0000-0000-000000000004")

            valid_type_relation[source_id, target_id, relation_kind] :=
                source_id = to_uuid("00000000-0000-0000-0000-000000000003"),
                target_id = to_uuid("00000000-0000-0000-0000-000000000005"),
                relation_kind = "Ordinary"

            ?[
                type_use_id,
                owner_id,
                root_type_id,
                terminal_type_id,
                target_id,
                relation_kind,
                depth
            ] <~ ploke.TypeTargetPaths(roots[], contains[], valid_type_relation[])
            "#,
        )?;
        let _ = std::fs::remove_file(path);

        assert_eq!(rows.rows.len(), 1);
        Ok(())
    }

    #[tokio::test]
    // ASDF
    async fn test_get_file_data() -> Result<(), PlokeError> {
        // Initialize the logger to see output from Cozo
        let db = Database::new(ploke_test_utils::setup_db_full_multi_embedding(
            "fixture_nodes",
        )?);

        let count1 = db.count_pending_embeddings()?;
        tracing::debug!("Found {} nodes without embeddings", count1);
        assert_ne!(0, count1);

        let limit = 100;
        let cursor = 0;

        let unembedded_data = db.get_unembedded_node_data(limit, cursor)?;
        let unembedded_data = unembedded_data
            .iter()
            .flat_map(|emb| emb.v.iter())
            .collect_vec();
        for node in unembedded_data.iter() {
            tracing::trace!("{}", node.id);
        }

        let count2 = unembedded_data.len();
        assert_ne!(0, count2);
        tracing::debug!("Retrieved {} nodes without embeddings", count2);

        let file_data = db.get_file_data()?;
        eprintln!("{:#?}", file_data);
        assert_eq!(10, file_data.len());
        for node in unembedded_data.iter() {
            assert!(
                file_data.iter().any(|f| f.namespace == node.namespace),
                "No node with identical tracking hash to file: {:#?}",
                node
            );
        }

        Ok(())
    }

    #[tokio::test]
    async fn test_count_nodes_for_embedding() -> Result<(), PlokeError> {
        // ploke_test_utils::init_test_tracing_with_target("cozo-script", Level::DEBUG);
        let db = Database::new(ploke_test_utils::setup_db_full_multi_embedding(
            "fixture_nodes",
        )?);
        let count = db.count_pending_embeddings()?;
        tracing::info!("Found {} nodes without embeddings", count);
        Ok(())
    }

    #[tokio::test]
    async fn test_get_nodes_two() -> Result<(), PlokeError> {
        // Initialize the logger to see output from Cozo
        // ploke_test_utils::init_test_tracing_with_target("cozo-script", Level::INFO);
        let db = Database::new(ploke_test_utils::setup_db_full_multi_embedding(
            "fixture_nodes",
        )?);

        let count1 = db.count_pending_embeddings()?;
        tracing::debug!("Found {} nodes without embeddings", count1);
        assert_ne!(0, count1);

        Ok(())
    }

    #[tokio::test]
    async fn test_get_nodes_for_embedding() -> Result<(), PlokeError> {
        // ploke_test_utils::init_test_tracing(Level::ERROR);
        // Initialize the logger to see output from Cozo
        let db = Database::new(ploke_test_utils::setup_db_full_multi_embedding(
            "fixture_nodes",
        )?);
        let count1 = db.count_pending_embeddings()?;
        tracing::debug!("Found {} nodes without embeddings", count1);
        assert_ne!(0, count1);

        let limit = 100;
        let cursor = 0;

        let unembedded_data = db.get_unembedded_node_data(limit, cursor)?;
        let unembedded_data = unembedded_data
            .iter()
            .flat_map(|emb| emb.v.iter())
            .collect_vec();
        for node in unembedded_data.iter() {
            tracing::trace!("{}", node.id);
        }

        let count2 = unembedded_data.len();
        assert_ne!(0, count2);
        tracing::debug!("Retrieved {} nodes without embeddings", count2);
        assert!(count1 > count2);
        Ok(())
    }

    #[tokio::test]
    /// Test the presence of tracking hashes for different groups of nodes.
    ///
    /// Expects all common node items to individually have tracking hashes. The hash covers the crate, the
    /// file and the item's text, so only methods may share one: impls in a file can hold the same method.
    async fn test_get_anynode_th() -> Result<(), PlokeError> {
        use crate::multi_embedding::debug::DebugAll;
        // ploke_test_utils::init_test_tracing(Level::INFO);

        let db = Database::new(ploke_test_utils::setup_db_full_multi_embedding(
            "fixture_nodes",
        )?);
        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let emb_set = db.with_active_set(|set| set.clone())?;
        db.is_embedding_info_all(&emb_set)?;
        let common_query_result = db.get_common_nodes()?;
        let common_nodes_count = common_query_result.rows.len();
        let tracking_hashes: Vec<Uuid> = common_query_result
            .iter_col("tracking_hash")
            .expect("expect nodes have tracking hash")
            .map(to_uuid)
            .try_collect()?;
        let node_ids: Vec<Uuid> = common_query_result
            .iter_col("id")
            .expect("expect common nodes to have a node id (id)")
            .map(to_uuid)
            .try_collect()?;
        let method_ids: HashSet<Uuid> = db
            .raw_query("?[id] := *method { id @ 'NOW' }")?
            .iter_col("id")
            .expect("expect methods to have a node id (id)")
            .map(to_uuid)
            .try_collect()?;
        let mut unique_common_hashes: HashSet<Uuid> = HashSet::new();
        // Those of derives are not among the common nodes.
        let mut method_count = 0;
        for node_id in node_ids {
            let anynode_th = db
                .get_anynode_th(node_id)
                .expect("all common nodes should have a tracking hash");
            if method_ids.contains(&node_id) {
                method_count += 1;
                continue;
            }
            let is_unique = unique_common_hashes.insert(anynode_th);
            assert!(is_unique, "expect all common hashes to be unique");
        }
        let unique_common_count = unique_common_hashes.len();
        assert_eq!(
            common_nodes_count,
            unique_common_count + method_count,
            "Expect common items to all have tracking hashes"
        );
        info!(target: TRACKING_HASH_TARGET, "All {unique_common_count}/{common_nodes_count} common nodes are unique and have tracking_hash as expected");

        let rels_with_th_rhs = db.rel_names_with_tracking_hash()?;
        info!(target: TRACKING_HASH_TARGET, "relations with tracking_hash: {rels_with_th_rhs:#?}");
        Ok(())
    }

    #[tokio::test]
    async fn test_unembedded_counts() -> Result<(), PlokeError> {
        // ploke_test_utils::init_test_tracing(Level::TRACE);
        // Initialize the logger to see output from Cozo
        let db = Database::new(ploke_test_utils::setup_db_full_multi_embedding(
            "fixture_nodes",
        )?);
        let all_pending = db.count_pending_embeddings()?;
        assert_ne!(0, all_pending);

        // Check that there are at least as many files as nodes
        let non_file_pending = db.count_unembedded_nonfiles()?;
        assert!(non_file_pending <= all_pending);

        // Check it all adds up.
        let file_pending = db.count_unembedded_files()?;
        assert!((non_file_pending + file_pending) == all_pending);

        // NOTE: If the limit is under around 129-ish, then this test will fail.
        // I can't tell if this is the desired result or not. Depends on how we want to design the
        // file and node counting functions.
        let limit = 200;
        let cursor = 0;

        let unembedded_data = db.get_unembedded_node_data(limit, cursor)?;
        let unembedded_data = unembedded_data
            .iter()
            .flat_map(|emb| emb.v.iter())
            .collect_vec();
        assert_eq!(non_file_pending, unembedded_data.len());
        for node in unembedded_data.iter() {
            tracing::trace!("{}", node.id);
        }
        Ok(())
    }

    #[tokio::test]
    #[ignore = "test needs refactoring"]
    async fn update_embeddings_batch_single() -> Result<(), DbError> {
        let db = setup_db();
        let id = Uuid::new_v4();
        let embedding = vec![1.0, 2.0, 3.0];

        // Insert initial record with null embedding
        let insert_script = r#"
            ?[id] <- [[$id]]
            :put embedding_nodes { id => embedding: null }
        "#;
        let mut params = BTreeMap::new();
        params.insert("id".to_string(), DataValue::Uuid(UuidWrapper(id)));
        db.db
            .run_script(insert_script, params, cozo::ScriptMutability::Mutable)
            .map_err(|e| DbError::Cozo(e.to_string()))?;

        db.update_embeddings_batch(vec![(id, embedding.clone())])?;

        // Verify embedding was saved
        let result = db
            .db
            .run_script(
                "?[id, embedding] := *embedding_nodes{id, embedding}",
                std::collections::BTreeMap::new(),
                ScriptMutability::Immutable,
            )
            .map_err(|e| DbError::Cozo(e.to_string()))?;

        assert_eq!(result.rows.len(), 1);
        if let DataValue::Uuid(uuid_wrapper) = &result.rows[0][0] {
            assert_eq!(uuid_wrapper.0, id);
        } else {
            panic!("Expected Uuid DataValue");
        }
        if let DataValue::List(list) = &result.rows[0][1] {
            assert_eq!(list.len(), 3);
            if let DataValue::Num(cozo::Num::Float(f)) = list[0] {
                assert_eq!(f, 1.0);
            } else {
                panic!("Expected Float DataValue");
            }
            if let DataValue::Num(cozo::Num::Float(f)) = list[1] {
                assert_eq!(f, 2.0);
            } else {
                panic!("Expected Float DataValue");
            }
            if let DataValue::Num(cozo::Num::Float(f)) = list[2] {
                assert_eq!(f, 3.0);
            } else {
                panic!("Expected Float DataValue");
            }
        } else {
            panic!("Expected List DataValue");
        }

        Ok(())
    }

    #[tokio::test]
    // #[ignore = "Needs to use new callback method"]
    async fn test_update_embeddings_batch() -> Result<(), PlokeError> {
        // ploke_test_utils::init_test_tracing(Level::DEBUG);
        // 1. Setup the database with a fixture
        let db = Database::new(ploke_test_utils::setup_db_full_multi_embedding(
            "fixture_nodes",
        )?);

        // 2. Get initial state
        let initial_count = db.count_unembedded_nonfiles()?;
        tracing::info!(?initial_count);
        assert!(initial_count > 0, "Fixture should have unembedded nodes");

        // 3. Get a batch of nodes to update
        let nodes_to_update = db.get_unembedded_node_data(10, 0)?;
        let nodes_to_update = nodes_to_update
            .iter()
            .flat_map(|emb| emb.v.iter())
            .collect_vec();
        let update_count = nodes_to_update.len();
        tracing::info!(?update_count);
        assert!(update_count > 0, "Should retrieve some nodes to update");
        assert!(update_count <= 10);

        // 4. Create mock embeddings for the batch
        let updates: Vec<(uuid::Uuid, Vec<f64>)> = nodes_to_update
            .into_iter()
            .map(|node| (node.id, vec![1.0; 384]))
            .collect();

        // 5. Call the function to update the batch

        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let embedding_set = db.with_active_set(|set| set.clone())?;
        let relation_name = embedding_set.rel_name.clone();
        if !db.deref().is_relation_registered(&relation_name)? {
            use crate::multi_embedding::schema::EmbeddingVector;

            let create_rel_script = EmbeddingVector::script_create_from_set(&embedding_set);
            db.run_script(
                &create_rel_script,
                BTreeMap::new(),
                ScriptMutability::Mutable,
            )
            .map_err(DbError::from)?;
        }
        db.deref()
            .update_embeddings_batch(updates, &embedding_set)?;
        // assert_eq!(update_count, updated_ct);

        // 6. Verify the update
        let final_count = db.count_unembedded_nonfiles()?;
        tracing::info!(?initial_count);
        tracing::info!(?update_count);
        tracing::info!(?final_count);
        assert_eq!(
            final_count,
            initial_count - update_count,
            "The number of pending embeddings should decrease by the number of updated nodes, which is {}",
            update_count
        );

        Ok(())
    }

    #[tokio::test]
    async fn test_upsert_bm25_doc_meta_batch() -> Result<(), DbError> {
        let db = setup_db();
        let docdata_one = DocMeta {
            token_length: 42,
            tracking_hash: TrackingHash(Uuid::new_v4()),
            namespace: Uuid::new_v4(),
        };
        let docdata_two = DocMeta {
            token_length: 128,
            tracking_hash: TrackingHash(Uuid::new_v4()),
            namespace: Uuid::new_v4(),
        };

        let docs = vec![(Uuid::new_v4(), docdata_one), (Uuid::new_v4(), docdata_two)];

        db.upsert_bm25_doc_meta_batch(docs.into_iter()).unwrap();

        // Verify data was inserted
        let result = db
            .db
            .run_script(
                "?[id, tracking_hash, tokenizer_version, token_length] := *bm25_doc_meta{id, tracking_hash, tokenizer_version, token_length}
                    :sort token_length",
                BTreeMap::new(),
                ScriptMutability::Immutable,
            )
            .map_err(|e| DbError::Cozo(e.to_string()))?;

        assert_eq!(result.rows.len(), 2);

        // Verify the first document
        if let DataValue::Uuid(uuid_wrapper) = &result.rows[0][0] {
            // ID is correct
        } else {
            panic!("Expected Uuid DataValue for id");
        }

        // Verify the second document
        eprintln!("{:?}", result.rows[0]);
        if let DataValue::Num(cozo::Num::Int(token_length)) = result.rows[0][3] {
            assert_eq!(token_length, 42);
        } else {
            panic!("Expected Int DataValue for token_length");
        }

        eprintln!("{:?}", result.rows[1]);
        if let DataValue::Num(cozo::Num::Int(token_length)) = result.rows[1][3] {
            assert_eq!(token_length, 128);
        } else {
            panic!("Expected Int DataValue for token_length");
        }

        Ok(())
    }

    fn debug_print_counts(db: &Database) -> Result<(), PlokeError> {
        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let embedding_set = db.with_active_set(|set| set.clone())?;

        let unembedded_files = db.count_unembedded_files()?;
        let unembedded_non_files = db.count_unembedded_nonfiles()?;
        let all_pending = db.count_pending_embeddings()?;
        let all_emb_complete = db.count_complete_embeddings(&embedding_set)?;
        let all_embedded_rows = db.count_embeddings_for_set(&embedding_set)?;
        debug!(
            "Counts:
            unembedded_files = {unembedded_files}
            unembedded_non_files = {unembedded_non_files}
            all_pending = {all_pending}
            all_emb_complete = {all_emb_complete}
            all_embedded_rows = {all_embedded_rows}
        "
        );
        Ok(())
    }

    #[tokio::test]
    async fn test_retract_embedding_single() -> Result<(), PlokeError> {
        // ploke_test_utils::init_test_tracing_with_target("cozo-script", Level::ERROR);
        let cozo_db = ploke_test_utils::setup_db_full_multi_embedding("fixture_nodes")?;
        let db = Database::new(cozo_db);
        crate::multi_embedding::db_ext::load_registered_fixture_nodes_local_embeddings(&db)?;
        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let embedding_set = db.with_active_set(|set| set.clone())?;

        debug_print_counts(&db)?;

        crate::create_index_primary(&db)?;
        let emb_rows_script = embedding_set.script_get_vector_rows();
        info!(%emb_rows_script);
        let nr = db
            .run_script(
                &emb_rows_script,
                BTreeMap::new(),
                ScriptMutability::Immutable,
            )
            .map_err(DbError::from)?;
        info!(?nr.headers);
        // let printable_all_rows = rows.rows.into_iter().map(|r| format!("{r:?}")).join("\n");
        // info!(%printable_all_rows);

        let row = nr.rows.first().unwrap();
        info!(?row);
        let id = row.first().unwrap().clone();
        info!(?id);
        let uid = to_uuid(&id)?;
        let embedding_rel_name = embedding_set.rel_name();
        let retract_script = format!(
            r#"
    ?[node_id, embedding_set_id, vector, at] := *{embedding_rel_name}{{node_id, embedding_set_id, vector}},
        node_id = to_uuid("{uid}"), at = 'RETRACT'

        :put {embedding_rel_name}{{node_id, embedding_set_id, vector, at}}
"#
        );
        info!(%retract_script);
        db.run_script(&retract_script, BTreeMap::new(), ScriptMutability::Mutable)
            .map_err(DbError::from)?;

        debug_print_counts(&db)?;

        Ok(())
    }
    #[tokio::test]
    async fn test_retract_embeddings_full() -> Result<(), PlokeError> {
        // ploke_test_utils::init_test_tracing_with_target("cozo-script", Level::DEBUG);
        let cozo_db = ploke_test_utils::setup_db_full_multi_embedding("fixture_nodes")?;
        let db = Database::new(cozo_db);
        crate::multi_embedding::db_ext::load_registered_fixture_nodes_local_embeddings(&db)?;
        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let embedding_set = db.with_active_set(|set| set.clone())?;

        // debug_print_counts(&db)?;
        crate::create_index_primary(&db)?;
        // debug_print_counts(&db)?;

        let initial_embedded = db.count_embeddings_for_set(&embedding_set)?;
        assert!(
            initial_embedded > 0,
            "expect all embeddings present initially"
        );

        let file_data: Vec<FileData> = db.get_file_data()?;
        info!("Files count with db.get_file_data: {}", file_data.len());
        info!("Loop through file data");

        for (i, file_mod_id) in file_data.iter().map(|f| f.id).enumerate() {
            info!("Looping {i}");
            for node_ty in NodeType::primary_and_assoc_nodes() {
                trace!("Looping {i} -- node_ty: {}", node_ty.relation_str());
                let query_res = db
                    .retract_embedded_files(file_mod_id, node_ty)
                    .inspect_err(|e| error!("Error in retract_embed_files: {e}"))?;
                trace!("Raw return of retract_embedded_files:\n{:?}", query_res);
                if !query_res.rows.is_empty() {
                    let to_print = query_res
                        .rows
                        .iter()
                        .map(|r| r.iter().join(" | "))
                        .join("\n");
                    // info!("Return of retract_embedded_files:\n{}", to_print);
                }
            }
        }

        let final_embedded = db.count_embeddings_for_set(&embedding_set)?;
        assert!(
            final_embedded == 0,
            "expect no registered embeddings after retracting all of them"
        );

        // debug_print_counts(&db)?;
        Ok(())
    }

    #[tokio::test]
    async fn test_retract_embeddings_partial() -> Result<(), PlokeError> {
        // crate::multi_embedding::hnsw_ext::init_tracing_once("cozo-script", Level::DEBUG);
        let cozo_db = ploke_test_utils::setup_db_full_multi_embedding("fixture_nodes")?;
        let db = Database::new(cozo_db);
        crate::multi_embedding::db_ext::load_registered_fixture_nodes_local_embeddings(&db)?;

        // TODO:active-embedding-set 2025-12-15
        // update the active embedding set functions to correctly use Arc<RwLock<>> within these
        // functions.
        let embedding_set = db.with_active_set(|set| set.clone())?;

        debug_print_counts(&db)?;
        db.clear_hnsw_idx().await?;
        debug_print_counts(&db)?;
        crate::create_index_primary_with_index(&db)?;
        debug_print_counts(&db)?;

        let initial_embedded = db.count_embeddings_for_set(&embedding_set)?;
        assert!(
            initial_embedded > 0,
            "expect all embeddings present initially"
        );

        let file_data: Vec<FileData> = db.get_file_data()?;
        debug!("Files count with db.get_file_data: {}", file_data.len());
        debug!("Loop through file data");

        for (i, file_mod_id) in file_data.iter().map(|f| f.id).enumerate().step_by(2) {
            debug!("Looping {i}");
            for node_ty in NodeType::primary_and_assoc_nodes() {
                trace!("Looping {i} -- node_ty: {}", node_ty.relation_str());
                let query_res = db
                    .retract_embedded_files(file_mod_id, node_ty)
                    .inspect_err(|e| error!("Error in retract_embed_files: {e}"))?;
                trace!("Raw return of retract_embedded_files:\n{:?}", query_res);
                if !query_res.rows.is_empty() {
                    let to_print = query_res
                        .rows
                        .iter()
                        .map(|r| r.iter().join(" | "))
                        .join("\n");
                    // debug!("Return of retract_embedded_files:\n{}", to_print);
                }
            }
        }

        let partial_embedded = db.count_embeddings_for_set(&embedding_set)?;
        assert!(
            initial_embedded > partial_embedded,
            "expect fewer embeddings after retracting some of them"
        );
        assert!(partial_embedded > 0, "expect some embeddings remain");

        for (i, file_mod_id) in file_data
            .iter()
            .map(|f| f.id)
            .enumerate()
            .skip(1)
            .step_by(2)
        {
            debug!("Looping {i}");
            for node_ty in NodeType::primary_and_assoc_nodes() {
                trace!("Looping {i} -- node_ty: {}", node_ty.relation_str());
                let query_res = db
                    .retract_embedded_files(file_mod_id, node_ty)
                    .inspect_err(|e| error!("Error in retract_embed_files: {e}"))?;
                trace!("Raw return of retract_embedded_files:\n{:?}", query_res);
                if !query_res.rows.is_empty() {
                    let to_print = query_res
                        .rows
                        .iter()
                        .map(|r| r.iter().join(" | "))
                        .join("\n");
                    // debug!("Return of retract_embedded_files:\n{}", to_print);
                }
            }
        }

        let ending_embedded = db.count_embeddings_for_set(&embedding_set)?;
        assert!(
            initial_embedded > ending_embedded,
            "expect fewer embeddings after retracting some of them"
        );
        assert!(
            partial_embedded > ending_embedded,
            "expect fewer embeddings after retracting more of them"
        );
        assert!(
            ending_embedded == 0,
            "expect no embeddings remain after retracting all"
        );

        // debug_print_counts(&db)?;
        Ok(())
    }

    #[test]
    fn active_embedding_set_meta_roundtrip() -> Result<(), PlokeError> {
        let db = Database::init_with_schema()?;
        db.setup_multi_embedding()?;

        let provider = EmbeddingProviderSlug::new_from_str("openrouter");
        let model = EmbeddingModelId::new_from_str("test-model-1536");
        let shape = EmbeddingShape::new_dims_default(1536);
        let set = EmbeddingSet::new(provider, model, shape);
        db.put_embedding_set(&set)?;

        db.put_active_embedding_set_meta("fixture_nodes", &set)
            .expect("persist active set meta");
        let restored = db
            .get_active_embedding_set_meta("fixture_nodes")
            .expect("read active set meta")
            .expect("meta should exist");
        assert_eq!(
            set.hash_id().into_inner(),
            restored.hash_id().into_inner(),
            "round-tripped embedding set id should match"
        );
        assert_eq!(
            set.rel_name(),
            restored.rel_name(),
            "round-tripped rel_name should match"
        );
        Ok(())
    }

    /// Tables keep history, so writing the same set again would add a row for each `/index` and each `/save db`.
    #[test]
    fn a_set_that_is_written_again_adds_no_row() -> Result<(), PlokeError> {
        let db = Database::init_with_schema()?;
        db.setup_multi_embedding()?;
        let of_provider = |provider: &str, dims| {
            EmbeddingSet::new(
                EmbeddingProviderSlug::new_from_str(provider),
                EmbeddingModelId::new_from_str("test/model"),
                EmbeddingShape::new_dims_default(dims),
            )
        };
        // The second has the vector table of the first, and is another set all the same
        let sets = [
            of_provider("openrouter", 768),
            of_provider("openai", 768),
            of_provider("openai", 512),
        ];
        let with_history = |table: &str, id: &str| -> Result<usize, DbError> {
            let rows = db.raw_query(&format!("?[{id}, at] := *{table}{{ {id}, at }}"))?;
            Ok(rows.rows.len())
        };
        for set in &sets {
            assert!(!db.is_embedding_set_row_present(set)?, "{set:?}");
            for _ in 0..3 {
                db.put_embedding_set(set)?;
                assert!(db.is_embedding_set_row_present(set)?, "{set:?}");
                assert_eq!(db.get_embedding_rel_name(set.hash_id())?, *set.rel_name());
            }
        }
        // With the default set
        assert_eq!(with_history("embedding_set", "id")?, 4);
        assert_eq!(db.list_embedding_sets()?.len(), 4);

        for (set, rows) in [(&sets[0], 1), (&sets[0], 1), (&sets[1], 2), (&sets[0], 3)] {
            db.put_active_embedding_set_meta("lamps", set)?;
            assert_eq!(with_history(ACTIVE_EMBEDDING_SET_REL, "crate_name")?, rows);
            assert_eq!(
                db.get_active_embedding_set_meta("lamps")?,
                Some(set.clone())
            );
        }
        Ok(())
    }

    #[test]
    fn list_embedding_sets_includes_default_and_added() -> Result<(), PlokeError> {
        let db = Database::init_with_schema()?;
        db.setup_multi_embedding()?;

        let provider = EmbeddingProviderSlug::new_from_str("openrouter");
        let model = EmbeddingModelId::new_from_str("test-model-768");
        let shape = EmbeddingShape::new_dims_default(768);
        let set = EmbeddingSet::new(provider, model, shape);
        db.put_embedding_set(&set)?;

        let sets = db.list_embedding_sets().expect("list embedding sets");
        assert!(
            sets.iter()
                .any(|s| s.hash_id().into_inner() == set.hash_id().into_inner()),
            "added embedding set should be listed"
        );
        assert!(
            sets.iter()
                .any(|s| s.hash_id().into_inner() == DEFAULT_EMBEDDING_SET.hash_id().into_inner()),
            "default embedding set should be listed"
        );
        Ok(())
    }

    #[test]
    fn restore_embedding_set_prefers_metadata() -> Result<(), PlokeError> {
        let db = Database::init_with_schema()?;
        db.setup_multi_embedding()?;

        let provider = EmbeddingProviderSlug::new_from_str("openrouter");
        let model = EmbeddingModelId::new_from_str("test-model-1024");
        let shape = EmbeddingShape::new_dims_default(1024);
        let set = EmbeddingSet::new(provider, model, shape);
        db.put_embedding_set(&set)?;

        db.put_active_embedding_set_meta("fixture_nodes", &set)?;

        let selection = db
            .restore_embedding_set("fixture_nodes")
            .expect("restore selection")
            .expect("should select from metadata");

        assert_eq!(selection.1, RestoredEmbeddingSet::FromMetadata);
        assert_eq!(
            selection.0.hash_id().into_inner(),
            set.hash_id().into_inner()
        );
        Ok(())
    }

    #[test]
    fn restore_embedding_set_falls_back_to_first_populated() -> Result<(), PlokeError> {
        let db = Database::init_with_schema()?;
        db.setup_multi_embedding()?;

        let provider = EmbeddingProviderSlug::new_from_str("openrouter");
        let model = EmbeddingModelId::new_from_str("test-model-512");
        let shape = EmbeddingShape::new_dims_default(512);
        let set = EmbeddingSet::new(provider, model, shape);
        db.put_embedding_set(&set)?;
        db.ensure_vector_embedding_relation(&set)?;
        db.set_active_set(set.clone())?;
        db.update_embeddings_batch(vec![(
            Uuid::new_v4(),
            vec![0.0_f32; shape.dimension as usize],
        )])?;

        let selection = db
            .restore_embedding_set("fixture_nodes")
            .expect("restore selection")
            .expect("should select populated set");

        assert_eq!(selection.1, RestoredEmbeddingSet::FirstPopulated);
        assert_eq!(
            selection.0.hash_id().into_inner(),
            set.hash_id().into_inner()
        );
        Ok(())
    }

    #[test]
    fn workspace_fixture_namespace_inventory_matches_crate_context_membership()
    -> Result<(), PlokeError> {
        let db = fresh_local_backup_fixture_db(&WS_FIXTURE_01_CANONICAL)?;
        let crate_contexts = db
            .list_crate_context_rows()
            .expect("workspace fixture should expose crate_context rows");
        assert_eq!(
            crate_contexts.len(),
            2,
            "expected two crate contexts for ws_fixture_01"
        );

        let expected_root_paths = crate_contexts
            .iter()
            .map(|row| row.root_path.clone())
            .collect::<BTreeSet<_>>();
        let expected_workspace_root =
            workspace_root().join("tests/fixture_workspace/ws_fixture_01");
        assert!(
            expected_root_paths
                .iter()
                .all(|path| path.starts_with(&expected_workspace_root.display().to_string())),
            "crate roots should remain inside the committed workspace fixture"
        );

        for context in &crate_contexts {
            let inventory = db
                .collect_namespace_inventory(context.namespace)
                .expect("namespace inventory should build from crate_context namespace");
            assert_eq!(inventory.crate_context, *context);
            assert!(
                !inventory.file_module_owner_ids.is_empty(),
                "namespace inventory should include at least one file_mod owner"
            );
            assert!(
                !inventory.descendant_ids.is_empty(),
                "namespace inventory should include descendant graph ids"
            );
            assert!(
                inventory
                    .file_module_owner_ids
                    .iter()
                    .all(|id| inventory.descendant_ids.contains(id)),
                "root file modules should be included in descendant inventory"
            );
        }

        Ok(())
    }

    #[test]
    fn workspace_fixture_namespaces_remain_distinct_in_subset_inventory() -> Result<(), PlokeError>
    {
        let db = fresh_backup_fixture_db(&WS_FIXTURE_01_CANONICAL)?;
        let crate_contexts = db
            .list_crate_context_rows()
            .expect("workspace fixture should expose crate_context rows");
        let [left, right] = crate_contexts.as_slice() else {
            panic!("expected exactly two crate contexts for ws_fixture_01");
        };

        let left_inventory = db
            .collect_namespace_inventory(left.namespace)
            .expect("left namespace inventory should build");
        let right_inventory = db
            .collect_namespace_inventory(right.namespace)
            .expect("right namespace inventory should build");

        assert_ne!(
            left_inventory.crate_context.namespace, right_inventory.crate_context.namespace,
            "fixture crates must have distinct namespaces"
        );
        assert_ne!(
            left_inventory.crate_context.root_path, right_inventory.crate_context.root_path,
            "fixture crates must have distinct root paths"
        );
        assert!(
            left_inventory
                .file_module_owner_ids
                .is_disjoint(&right_inventory.file_module_owner_ids),
            "root file modules should not overlap across namespaces"
        );
        assert!(
            left_inventory
                .descendant_ids
                .is_disjoint(&right_inventory.descendant_ids),
            "namespace descendant inventories should stay distinct on the committed workspace fixture"
        );

        Ok(())
    }

    #[test]
    fn count_nodes_for_namespace_returns_accurate_counts() -> Result<(), PlokeError> {
        let db = fresh_backup_fixture_db(&WS_FIXTURE_01_CANONICAL)?;
        let crate_contexts = db
            .list_crate_context_rows()
            .expect("workspace fixture should expose crate_context rows");
        assert_eq!(
            crate_contexts.len(),
            2,
            "expected two crate contexts for ws_fixture_01"
        );

        for context in &crate_contexts {
            let node_count = db
                .count_nodes_for_namespace(context.namespace)
                .expect("should count nodes for namespace");
            let inventory = db
                .collect_namespace_inventory(context.namespace)
                .expect("namespace inventory should build");

            assert_eq!(
                node_count,
                inventory.descendant_ids.len(),
                "count_nodes_for_namespace should match descendant_ids count for {}",
                context.name
            );
            assert!(
                node_count > 0,
                "namespace {} should have at least one node",
                context.name
            );
        }

        Ok(())
    }

    #[test]
    fn count_embedded_for_namespace_returns_zero_without_embeddings() -> Result<(), PlokeError> {
        let db = fresh_backup_fixture_db(&WS_FIXTURE_01_CANONICAL)?;
        let crate_contexts = db
            .list_crate_context_rows()
            .expect("workspace fixture should expose crate_context rows");

        // Without setting up embeddings, count should be 0
        for context in &crate_contexts {
            let embedded_count = db
                .count_embedded_for_namespace(context.namespace)
                .expect("should count embedded nodes for namespace");
            assert_eq!(
                embedded_count, 0,
                "namespace {} should have 0 embedded nodes before setup",
                context.name
            );
        }

        Ok(())
    }

    #[test]
    fn count_embedded_for_namespace_returns_accurate_counts_with_embeddings()
    -> Result<(), PlokeError> {
        let db = fresh_backup_fixture_db(&WS_FIXTURE_01_CANONICAL)?;
        db.setup_multi_embedding()?;

        let crate_contexts = db
            .list_crate_context_rows()
            .expect("workspace fixture should expose crate_context rows");
        assert_eq!(
            crate_contexts.len(),
            2,
            "expected two crate contexts for ws_fixture_01"
        );

        let active_set = db.with_active_set(|set| set.clone())?;

        // Seed some embeddings for each namespace
        for context in &crate_contexts {
            let inventory = db
                .collect_namespace_inventory(context.namespace)
                .expect("namespace inventory should build");

            // Get a few nodes from the namespace to embed
            let nodes_to_embed: Vec<Uuid> =
                inventory.descendant_ids.iter().take(3).copied().collect();

            if !nodes_to_embed.is_empty() {
                let embeddings: Vec<(Uuid, Vec<f32>)> = nodes_to_embed
                    .iter()
                    .map(|&id| (id, vec![0.0_f32; active_set.dims() as usize]))
                    .collect();
                db.update_embeddings_batch(embeddings)?;
            }
        }

        // Now verify counts
        for context in &crate_contexts {
            let embedded_count = db
                .count_embedded_for_namespace(context.namespace)
                .expect("should count embedded nodes for namespace");
            let node_count = db
                .count_nodes_for_namespace(context.namespace)
                .expect("should count nodes for namespace");

            assert!(
                embedded_count <= node_count,
                "embedded count ({}) should not exceed total node count ({}) for {}",
                embedded_count,
                node_count,
                context.name
            );
        }

        Ok(())
    }

    #[test]
    fn count_nodes_for_namespace_returns_zero_for_unknown_namespace() -> Result<(), PlokeError> {
        let db = fresh_backup_fixture_db(&WS_FIXTURE_01_CANONICAL)?;
        let unknown_namespace = Uuid::new_v4();

        let count = db
            .count_nodes_for_namespace(unknown_namespace)
            .expect("should return count without error");
        assert_eq!(count, 0, "unknown namespace should have 0 nodes");

        let embedded_count = db
            .count_embedded_for_namespace(unknown_namespace)
            .expect("should return embedded count without error");
        assert_eq!(
            embedded_count, 0,
            "unknown namespace should have 0 embedded nodes"
        );

        Ok(())
    }

    #[tokio::test]
    async fn remove_namespace_removes_only_target_namespace_and_invalidates_search_state()
    -> Result<(), PlokeError> {
        let db = fresh_backup_fixture_db(&WS_FIXTURE_01_CANONICAL)?;
        let crate_contexts = db
            .list_crate_context_rows()
            .expect("workspace fixture should expose crate_context rows");
        let [removed, remaining] = crate_contexts.as_slice() else {
            panic!("expected exactly two crate contexts for ws_fixture_01");
        };

        let removed_inventory = db
            .collect_namespace_inventory(removed.namespace)
            .expect("removed namespace inventory should build");
        let remaining_inventory = db
            .collect_namespace_inventory(remaining.namespace)
            .expect("remaining namespace inventory should build");
        let removed_file_mods_before = db.raw_query(&format!(
            r#"?[owner_id] := *file_mod {{ owner_id, namespace @ 'NOW' }}, namespace = to_uuid("{}")"#,
            removed.namespace
        ))?;
        assert_eq!(
            removed_file_mods_before.rows.len(),
            removed_inventory.file_module_owner_ids.len(),
            "namespace inventory file_mod roots should come directly from live file_mod rows"
        );

        db.setup_multi_embedding()?;
        let active_set = db.with_active_set(|set| set.clone())?;
        let seeded_node = *removed_inventory
            .descendant_ids
            .iter()
            .next()
            .expect("removed namespace should have at least one descendant");
        db.update_embeddings_batch(vec![(
            seeded_node,
            vec![0.0_f32; active_set.dims() as usize],
        )])?;
        db.create_embedding_index(&active_set)?;
        assert!(
            db.is_hnsw_index_registered(&active_set)?,
            "fixture setup should register hnsw before namespace removal"
        );

        let bm25_tracking_hash = TrackingHash(Uuid::new_v4());
        let mut bm25_params = BTreeMap::new();
        bm25_params.insert("id".into(), DataValue::Uuid(UuidWrapper(seeded_node)));
        bm25_params.insert(
            "tracking_hash".into(),
            DataValue::Uuid(UuidWrapper(bm25_tracking_hash.0)),
        );
        bm25_params.insert(
            "tokenizer_version".into(),
            DataValue::Str(TOKENIZER_VERSION.into()),
        );
        bm25_params.insert("token_length".into(), DataValue::Num(cozo::Num::Int(3)));
        db.run_script(
            r#"
?[id, tracking_hash, tokenizer_version, token_length, at] <- [[
    $id,
    $tracking_hash,
    $tokenizer_version,
    $token_length,
    'ASSERT'
]]

:put bm25_doc_meta { id => tracking_hash, tokenizer_version, token_length, at }
"#,
            bm25_params,
            ScriptMutability::Mutable,
        )
        .map_err(DbError::from)?;
        let bm25_before = db
            .raw_query(&format!(
                r#"?[id] := *bm25_doc_meta {{ id, tracking_hash, tokenizer_version, token_length @ 'NOW' }},
id = to_uuid("{seeded_node}")"#
            ))?
            .rows
            .len();
        assert_eq!(bm25_before, 1, "fixture setup should seed bm25 metadata");

        let result = db.remove_namespace(removed.namespace).await?;

        assert_eq!(result.removed_namespace, removed.namespace);
        assert_eq!(result.removed_crate_name, removed.name);
        assert_eq!(result.removed_root_path, removed.root_path);
        assert_eq!(
            result.removed_file_module_owner_ids, removed_inventory.file_module_owner_ids,
            "remove_namespace should act on the exact file_mod-root inventory for the requested namespace"
        );
        assert_eq!(
            result.removed_descendant_ids, removed_inventory.descendant_ids,
            "remove_namespace should act on the exact descendant inventory derived from crate_context/file_mod authority"
        );
        assert!(result.removed_workspace_member);
        assert!(result.hnsw_invalidated);
        assert!(result.bm25_invalidated);

        let remaining_contexts = db
            .list_crate_context_rows()
            .expect("remaining crate contexts should still query");
        assert_eq!(
            remaining_contexts.len(),
            1,
            "namespace removal must not behave like whole-db replacement"
        );
        assert_eq!(remaining_contexts[0], *remaining);
        assert!(
            db.collect_namespace_inventory(removed.namespace).is_err(),
            "removed namespace should no longer be discoverable from crate_context"
        );

        let surviving_inventory = db
            .collect_namespace_inventory(remaining.namespace)
            .expect("remaining namespace should still be present");
        assert_eq!(surviving_inventory.crate_context, *remaining);
        assert_eq!(
            surviving_inventory.descendant_ids,
            remaining_inventory.descendant_ids
        );
        let removed_file_mods_after = db.raw_query(&format!(
            r#"?[owner_id] := *file_mod {{ owner_id, namespace @ 'NOW' }}, namespace = to_uuid("{}")"#,
            removed.namespace
        ))?;
        assert!(
            removed_file_mods_after.rows.is_empty(),
            "removed namespace should not leave file_mod roots behind"
        );

        let workspace_rows = db.raw_query(
            r#"?[members] := *workspace_metadata { id, namespace, root_path, resolver, members, exclude, package_version @ 'NOW' }"#,
        )?;
        assert_eq!(
            workspace_rows.rows.len(),
            1,
            "workspace metadata should remain present"
        );
        let members = workspace_rows.rows[0]
            .first()
            .ok_or_else(|| DbError::QueryExecution("missing workspace_metadata.members".into()))
            .and_then(to_string_list)?;
        assert_eq!(members, vec![remaining.root_path.clone()]);

        let removed_descendant_query = removed_inventory
            .descendant_ids
            .iter()
            .map(|id| format!("target[id], id = to_uuid(\"{id}\")"))
            .join(" or ");
        let mut descendant_relations = NodeType::all_variants()
            .into_iter()
            .filter(|ty| *ty != NodeType::SyntaxEdge)
            .map(|ty| ty.relation_str().to_string())
            .collect::<Vec<_>>();
        descendant_relations.push("method".to_string());
        descendant_relations.sort();
        descendant_relations.dedup();
        for relation in descendant_relations {
            let key_fields = NodeType::all_variants()
                .into_iter()
                .find(|ty| ty.relation_str() == relation)
                .filter(|ty| *ty != NodeType::SyntaxEdge)
                .map(|ty| ty.keys().collect::<Vec<_>>())
                .unwrap_or_else(|| {
                    if relation == "method" {
                        MethodNodeSchema::SCHEMA.keys().copied().collect::<Vec<_>>()
                    } else {
                        Vec::new()
                    }
                });
            let key_match = key_fields
                .iter()
                .map(|field| format!("target[{field}]"))
                .join(" or ");
            let lingering_descendants = db.raw_query(&format!(
                r#"
target[id] := {}
?[hit] := *{relation} {{ {keys} @ 'NOW' }}, ({key_match}), hit = "present"
"#,
                removed_descendant_query,
                keys = key_fields.join(", ")
            ))?;
            assert!(
                lingering_descendants.rows.is_empty(),
                "removed namespace descendant ids should not remain in relation {relation}"
            );
        }

        let lingering_edges = db.raw_query(&format!(
            r#"
target[id] := {}
?[source_id, target_id] := *syntax_edge {{ source_id, target_id, relation_kind @ 'NOW' }}, (target[source_id] or target[target_id])
"#,
            removed_descendant_query
        ))?;
        assert!(
            lingering_edges.rows.is_empty(),
            "removed namespace should not leave syntax_edge rows behind"
        );

        let vector_rows = db.raw_query(&format!(
            r#"?[node_id] := *{} {{ node_id, embedding_set_id, vector @ 'NOW' }}, node_id = to_uuid("{seeded_node}")"#,
            active_set.rel_name()
        ))?;
        assert!(
            vector_rows.rows.is_empty(),
            "removed namespace vectors should be retracted from the active embedding relation"
        );
        assert!(
            !db.is_hnsw_index_registered(&active_set)?,
            "namespace removal should invalidate hnsw registration until rebuild"
        );

        let bm25_after = db.raw_query(&format!(
            r#"?[id] := *bm25_doc_meta {{ id, tracking_hash, tokenizer_version, token_length @ 'NOW' }},
id = to_uuid("{seeded_node}")"#
        ))?;
        assert!(
            bm25_after.rows.is_empty(),
            "removed namespace should retract bm25 metadata for removed nodes"
        );

        Ok(())
    }

    #[tokio::test]
    async fn export_namespace_artifact_contains_only_target_namespace_rows()
    -> Result<(), PlokeError> {
        let db = fresh_backup_fixture_db(&WS_FIXTURE_01_CANONICAL)?;
        let crate_contexts = db
            .list_crate_context_rows()
            .expect("workspace fixture should expose crate_context rows");
        let [exported, sibling] = crate_contexts.as_slice() else {
            panic!("expected exactly two crate contexts for ws_fixture_01");
        };

        let exported_inventory = db
            .collect_namespace_inventory(exported.namespace)
            .expect("exported namespace inventory should build");
        let sibling_inventory = db
            .collect_namespace_inventory(sibling.namespace)
            .expect("sibling namespace inventory should build");

        db.setup_multi_embedding()?;
        let active_set = db.with_active_set(|set| set.clone())?;
        let seeded_node = *exported_inventory
            .descendant_ids
            .iter()
            .next()
            .expect("exported namespace should have at least one descendant");
        db.update_embeddings_batch(vec![(
            seeded_node,
            vec![0.0_f32; active_set.dims() as usize],
        )])?;
        db.put_active_embedding_set_meta(&exported.name, &active_set)?;

        let bm25_tracking_hash = TrackingHash(Uuid::new_v4());
        let mut bm25_params = BTreeMap::new();
        bm25_params.insert("id".into(), DataValue::Uuid(UuidWrapper(seeded_node)));
        bm25_params.insert(
            "tracking_hash".into(),
            DataValue::Uuid(UuidWrapper(bm25_tracking_hash.0)),
        );
        bm25_params.insert(
            "tokenizer_version".into(),
            DataValue::Str(TOKENIZER_VERSION.into()),
        );
        bm25_params.insert("token_length".into(), DataValue::Num(cozo::Num::Int(3)));
        db.run_script(
            r#"
?[id, tracking_hash, tokenizer_version, token_length, at] <- [[
    $id,
    $tracking_hash,
    $tokenizer_version,
    $token_length,
    'ASSERT'
]]

:put bm25_doc_meta { id => tracking_hash, tokenizer_version, token_length, at }
"#,
            bm25_params,
            ScriptMutability::Mutable,
        )
        .map_err(DbError::from)?;

        let artifact = db.export_namespace(exported.namespace)?;
        let relation_export = |relation: &str| {
            artifact
                .relation_exports
                .iter()
                .find(|rows| rows.relation == relation)
                .unwrap_or_else(|| panic!("missing relation export for {relation}"))
        };

        assert_eq!(artifact.namespace, exported.namespace);
        assert_eq!(artifact.crate_context, *exported);
        assert_eq!(
            artifact.file_module_owner_ids,
            exported_inventory.file_module_owner_ids
        );
        assert_eq!(artifact.descendant_ids, exported_inventory.descendant_ids);
        assert_eq!(
            artifact.workspace_members,
            vec![exported.root_path.clone()],
            "subset export should prune workspace membership to the exported crate root"
        );

        let crate_context_export = relation_export("crate_context");
        assert_eq!(crate_context_export.rows.len(), 1);
        assert_eq!(
            to_uuid(&crate_context_export.rows[0][3])?,
            exported.namespace,
            "crate_context export should only contain the target namespace"
        );

        let file_mod_export = relation_export("file_mod");
        let namespace_column = file_mod_export.key_fields.len()
            + file_mod_export
                .val_fields
                .iter()
                .position(|field| field == "namespace")
                .expect("file_mod has a namespace");
        assert_eq!(
            file_mod_export.rows.len(),
            exported_inventory.file_module_owner_ids.len()
        );
        for row in &file_mod_export.rows {
            assert_eq!(
                to_uuid(&row[namespace_column])?,
                exported.namespace,
                "file_mod export should only contain the target namespace"
            );
            let owner_id = to_uuid(&row[0])?;
            assert!(
                exported_inventory.file_module_owner_ids.contains(&owner_id),
                "file_mod export should be keyed by the pre-export namespace inventory"
            );
            assert!(
                !sibling_inventory.file_module_owner_ids.contains(&owner_id),
                "file_mod export must exclude sibling namespace roots"
            );
        }

        let workspace_export = relation_export("workspace_metadata");
        assert_eq!(workspace_export.rows.len(), 1);
        assert_eq!(
            to_string_list(&workspace_export.rows[0][4])?,
            vec![exported.root_path.clone()]
        );

        let syntax_edge_export = relation_export("syntax_edge");
        assert!(
            !syntax_edge_export.rows.is_empty(),
            "subset export should carry syntax_edge rows for the target namespace"
        );
        for row in &syntax_edge_export.rows {
            let source = to_uuid(&row[0])?;
            let target = to_uuid(&row[1])?;
            assert!(
                artifact.descendant_ids.contains(&source)
                    || artifact.descendant_ids.contains(&target),
                "syntax_edge export should stay inside the target descendant closure"
            );
            assert!(
                !sibling_inventory.descendant_ids.contains(&source)
                    && !sibling_inventory.descendant_ids.contains(&target),
                "syntax_edge export must exclude sibling namespace descendants"
            );
        }

        let bm25_export = relation_export("bm25_doc_meta");
        assert_eq!(bm25_export.rows.len(), 1);
        assert_eq!(to_uuid(&bm25_export.rows[0][0])?, seeded_node);

        let vector_export = relation_export(active_set.rel_name().as_ref());
        assert_eq!(vector_export.rows.len(), 1);
        assert_eq!(to_uuid(&vector_export.rows[0][0])?, seeded_node);

        let active_embedding_export = relation_export(ACTIVE_EMBEDDING_SET_REL);
        assert_eq!(active_embedding_export.rows.len(), 1);
        assert_eq!(
            to_string(&active_embedding_export.rows[0][0])?,
            exported.name
        );

        let embedding_set_export = relation_export(EmbeddingSet::RELATION_NAME);
        assert_eq!(embedding_set_export.rows.len(), 1);
        assert_eq!(
            to_string(&embedding_set_export.rows[0][5])?,
            active_set.rel_name().as_ref()
        );

        Ok(())
    }

    #[tokio::test]
    async fn import_namespace_restores_exported_namespace_into_populated_db_and_invalidates_search_state()
    -> Result<(), PlokeError> {
        let source_db = fresh_local_backup_fixture_db(&WS_FIXTURE_01_CANONICAL)?;
        let source_contexts = source_db.list_crate_context_rows()?;
        let [exported, sibling] = source_contexts.as_slice() else {
            panic!("expected exactly two crate contexts for ws_fixture_01");
        };
        let exported_inventory = source_db.collect_namespace_inventory(exported.namespace)?;

        source_db.setup_multi_embedding()?;
        let active_set = source_db.with_active_set(|set| set.clone())?;
        let exported_seeded_node = *exported_inventory
            .descendant_ids
            .iter()
            .next()
            .expect("exported namespace should have descendants");
        source_db.update_embeddings_batch(vec![(
            exported_seeded_node,
            vec![0.0_f32; active_set.dims() as usize],
        )])?;
        source_db.put_active_embedding_set_meta(&exported.name, &active_set)?;
        let mut bm25_params = BTreeMap::new();
        bm25_params.insert(
            "id".into(),
            DataValue::Uuid(UuidWrapper(exported_seeded_node)),
        );
        bm25_params.insert(
            "tracking_hash".into(),
            DataValue::Uuid(UuidWrapper(Uuid::new_v4())),
        );
        bm25_params.insert(
            "tokenizer_version".into(),
            DataValue::Str(TOKENIZER_VERSION.into()),
        );
        bm25_params.insert("token_length".into(), DataValue::Num(cozo::Num::Int(3)));
        source_db
            .run_script(
                r#"
?[id, tracking_hash, tokenizer_version, token_length, at] <- [[
    $id,
    $tracking_hash,
    $tokenizer_version,
    $token_length,
    'ASSERT'
]]

:put bm25_doc_meta { id => tracking_hash, tokenizer_version, token_length, at }
"#,
                bm25_params,
                ScriptMutability::Mutable,
            )
            .map_err(DbError::from)?;
        let artifact = source_db.export_namespace(exported.namespace)?;

        let dest_db = fresh_local_backup_fixture_db(&WS_FIXTURE_01_CANONICAL)?;
        let dest_contexts = dest_db.list_crate_context_rows()?;
        let [_, remaining] = dest_contexts.as_slice() else {
            panic!("expected exactly two crate contexts for ws_fixture_01");
        };
        let remaining_inventory = dest_db.collect_namespace_inventory(remaining.namespace)?;
        dest_db.setup_multi_embedding()?;
        let dest_active_set = dest_db.with_active_set(|set| set.clone())?;
        let remaining_seeded_node = *remaining_inventory
            .descendant_ids
            .iter()
            .next()
            .expect("remaining namespace should have descendants");
        dest_db.update_embeddings_batch(vec![(
            remaining_seeded_node,
            vec![0.0_f32; dest_active_set.dims() as usize],
        )])?;
        dest_db.create_embedding_index(&dest_active_set)?;
        assert!(dest_db.is_hnsw_index_registered(&dest_active_set)?);
        dest_db.remove_namespace(exported.namespace).await?;
        dest_db.create_embedding_index(&dest_active_set)?;
        assert!(
            dest_db.is_hnsw_index_registered(&dest_active_set)?,
            "test setup should recreate hnsw on the surviving namespace before import"
        );

        let result = dest_db
            .import_namespace(&artifact)
            .await
            .expect("namespace import into populated db should succeed");

        assert_eq!(result.imported_namespace, exported.namespace);
        assert_eq!(result.imported_crate_name, exported.name);
        assert_eq!(result.imported_root_path, exported.root_path);
        assert_eq!(
            result.imported_descendant_ids,
            exported_inventory.descendant_ids
        );
        assert_eq!(
            result.imported_file_module_owner_ids,
            exported_inventory.file_module_owner_ids
        );
        assert!(result.workspace_member_added);
        assert!(result.hnsw_invalidated);
        assert!(result.bm25_invalidated);

        let restored_contexts = dest_db.list_crate_context_rows()?;
        assert_eq!(restored_contexts.len(), 2);
        assert!(
            restored_contexts
                .iter()
                .any(|row| row.namespace == exported.namespace)
        );
        assert!(
            restored_contexts
                .iter()
                .any(|row| row.namespace == sibling.namespace)
        );

        let restored_inventory = dest_db.collect_namespace_inventory(exported.namespace)?;
        assert_eq!(restored_inventory.crate_context, *exported);
        assert_eq!(
            restored_inventory.descendant_ids,
            exported_inventory.descendant_ids
        );

        let workspace_rows = dest_db.raw_query(
            r#"?[members] := *workspace_metadata { id, namespace, root_path, resolver, members, exclude, package_version @ 'NOW' }"#,
        )?;
        let mut members = workspace_rows.rows[0]
            .first()
            .ok_or_else(|| DbError::QueryExecution("missing workspace_metadata.members".into()))
            .and_then(to_string_list)?;
        members.sort();
        let mut expected_members = vec![exported.root_path.clone(), sibling.root_path.clone()];
        expected_members.sort();
        assert_eq!(members, expected_members);

        let imported_vector_rows = dest_db.raw_query(&format!(
            r#"?[node_id] := *{} {{ node_id, embedding_set_id, vector @ 'NOW' }}, node_id = to_uuid("{exported_seeded_node}")"#,
            dest_active_set.rel_name()
        ))?;
        assert_eq!(imported_vector_rows.rows.len(), 1);
        let imported_bm25_rows = dest_db.raw_query(&format!(
            r#"?[id] := *bm25_doc_meta {{ id, tracking_hash, tokenizer_version, token_length @ 'NOW' }},
id = to_uuid("{exported_seeded_node}")"#
        ))?;
        assert_eq!(imported_bm25_rows.rows.len(), 1);
        assert!(
            !dest_db.is_hnsw_index_registered(&dest_active_set)?,
            "namespace import should invalidate hnsw registration until rebuild"
        );

        Ok(())
    }

    #[tokio::test]
    async fn import_namespace_reports_duplicate_namespace_name_and_root_conflicts()
    -> Result<(), PlokeError> {
        let source_db = fresh_local_backup_fixture_db(&WS_FIXTURE_01_CANONICAL)?;
        let source_contexts = source_db.list_crate_context_rows()?;
        let [exported, _] = source_contexts.as_slice() else {
            panic!("expected exactly two crate contexts for ws_fixture_01");
        };
        let artifact = source_db.export_namespace(exported.namespace)?;

        let target_db = fresh_local_backup_fixture_db(&WS_FIXTURE_01_CANONICAL)?;
        let err = target_db
            .import_namespace(&artifact)
            .await
            .expect_err("importing an already-loaded namespace should conflict");

        match err {
            NamespaceImportError::Conflict(report) => {
                assert_eq!(report.duplicate_namespace, Some(exported.namespace));
                assert_eq!(report.duplicate_crate_name, Some(exported.name.clone()));
                assert_eq!(report.duplicate_root_path, Some(exported.root_path.clone()));
                assert_eq!(report.workspace_root_mismatch, None);
            }
            other => panic!("expected conflict report, got {other:?}"),
        }

        Ok(())
    }

    #[test]
    fn raw_query_at_timestamp_returns_historical_state() -> Result<(), DbError> {
        // Set up a fresh database
        let db = setup_db();

        // Create a simple test relation with Validity for time travel
        db.raw_query_mut(
            r#":create test_items {
                id: Int,
                at: Validity,
                =>
                name: String
            }"#,
        )?;

        // Insert first item
        db.raw_query_mut(
            r#"?[id, name, at] <- [[1, "first", "ASSERT"]]
            :put test_items { id => name, at }"#,
        )?;

        // Get the current validity timestamp after first insert
        let ts_after_first = db.current_validity_micros()?;

        // Small delay to ensure timestamp advances (Cozo timestamps are microsecond-precision)
        std::thread::sleep(std::time::Duration::from_millis(1));

        // Insert second item
        db.raw_query_mut(
            r#"?[id, name, at] <- [[2, "second", "ASSERT"]]
            :put test_items { id => name, at }"#,
        )?;

        // Query at NOW - should see both items
        let current_result =
            db.raw_query(r#"?[id, name] := *test_items{ id, name, at @ 'NOW' }"#)?;
        assert_eq!(
            current_result.rows.len(),
            2,
            "Should see both items at NOW, got: {:?}",
            current_result.rows
        );

        // Query at the historical timestamp - should only see the first item
        let historical_result = db.raw_query_at_timestamp(
            r#"?[id, name] := *test_items{ id, name, at @ 'NOW' }"#,
            ts_after_first,
        )?;
        assert_eq!(
            historical_result.rows.len(),
            1,
            "Should see only first item at historical timestamp, got: {:?}",
            historical_result.rows
        );

        // Verify the content of the historical result
        let first_id = historical_result.rows[0][0]
            .get_int()
            .ok_or_else(|| DbError::QueryExecution("Expected int id".into()))?;
        let first_name = historical_result.rows[0][1]
            .get_str()
            .ok_or_else(|| DbError::QueryExecution("Expected string name".into()))?;
        assert_eq!(first_id, 1);
        assert_eq!(first_name, "first");

        Ok(())
    }

    #[test]
    fn raw_query_at_timestamp_requires_validity_marker() {
        let db = setup_db();

        let err = db
            .raw_query_at_timestamp("?[id] := [[1]]", 123)
            .expect_err("historical helper should reject scripts without @ 'NOW'");

        assert!(
            matches!(err, DbError::QueryConstruction(_)),
            "expected query-construction error, got {err:?}"
        );
        assert!(
            err.to_string().contains("@ 'NOW'"),
            "error should mention the required validity marker: {err}"
        );
    }

    #[test]
    fn raw_query_at_timestamp_rewrites_all_validity_markers() -> Result<(), DbError> {
        let db = setup_db();

        db.raw_query_mut(
            r#":create left_items {
                id: Int,
                at: Validity,
            }"#,
        )?;
        db.raw_query_mut(
            r#":create right_items {
                id: Int,
                at: Validity,
            }"#,
        )?;

        db.raw_query_mut(
            r#"?[id, at] <- [[1, "ASSERT"]]
            :put left_items { id, at }"#,
        )?;
        let left_only_timestamp = db.current_validity_micros()?;

        std::thread::sleep(std::time::Duration::from_millis(1));

        db.raw_query_mut(
            r#"?[id, at] <- [[1, "ASSERT"]]
            :put right_items { id, at }"#,
        )?;

        let join_query = r#"
?[id] := *left_items{ id, at: left_at @ 'NOW' }, *right_items{ id, at: right_at @ 'NOW' }
"#;

        let current_result = db.raw_query(join_query)?;
        assert_eq!(
            current_result.rows.len(),
            1,
            "current query should see the later right_items insert"
        );

        let historical_result = db.raw_query_at_timestamp(join_query, left_only_timestamp)?;
        assert!(
            historical_result.rows.is_empty(),
            "historical query should replace both NOW markers and hide right_items"
        );

        Ok(())
    }
}
