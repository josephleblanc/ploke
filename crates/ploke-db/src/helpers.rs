pub use crate::item_text::place_in_file;
use crate::{
    Database, DbError, NodeType,
    database::{to_string, to_uuid},
    get_by_id::COMMON_FIELDS_EMBEDDED,
    item_text::items_with_texts,
    multi_embedding::db_ext::{ABOVE_WANTED_RULES, COMPUTE_ONCE},
    one_text::OneText,
    result::{get_pos, typed_rows::ResolvedEdgeData},
};
use cozo::{DataValue, ScriptMutability, UuidWrapper};
use ploke_core::{EmbeddingData, ItemText};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub(crate) type Params = BTreeMap<String, DataValue>;

/// The two ways to write a name. `r#match` and `match` are one name for Rust, and the tables have it as the source does.
pub(crate) fn spellings(name: &str) -> Vec<DataValue> {
    let bare = name.strip_prefix("r#").unwrap_or(name);
    match bare.contains('#') {
        // No name in Rust.
        true => vec![name.into()],
        false => vec![bare.into(), format!("r#{bare}").into()],
    }
}

/// `module_with_path[id]`: the modules with this path in any crate, however its names are written. Follows the path
/// name by name, so it reads no other modules.
///
/// What the user gives is in the parameters. In the text of a query, Cozo takes a `#` for the start of a comment, even
/// inside quotes.
pub(crate) fn module_rules(module_path: &[String]) -> (&'static str, Params) {
    let (root, inner) = module_path.split_at(module_path.len().min(1));
    let names = inner.iter().zip(1i64..).flat_map(|(name, depth)| {
        let row = move |name| DataValue::List(vec![depth.into(), name]);
        spellings(name).into_iter().map(row)
    });
    let root = root.iter().map(|name| name.as_str().into());
    let params = Params::from([
        ("root".to_string(), DataValue::List(root.collect())),
        ("inner_names".to_string(), DataValue::List(names.collect())),
        ("depth".to_string(), (inner.len() as i64).into()),
    ]);
    let rules = r#"
name_at[depth, name] <- $inner_names
path_to[namespace, depth, path] := *crate_context{ namespace @ 'NOW' }, depth = 0, path = $root
path_to[namespace, depth, path] := path_to[namespace, above, outer], depth = above + 1, name_at[depth, name],
  path = append(outer, name), *module_at{ namespace, path @ 'NOW' }
module_with_path[id] := path_to[namespace, depth, path], depth == $depth,
  *module_at{ namespace, path, module_id: id @ 'NOW' }
"#;
    (rules, params)
}

/// `item[id, name, hash, span, file]`: the items with this name inside the module with this path. `file` is
/// the module of the file. Looks in one file, or in all if there is none given.
fn item_rules(
    relation: &str,
    file_path: Option<&Path>,
    module_path: &[String],
    item_name: &str,
) -> (String, Params) {
    let (inside, mut params) = inside_rules(file_path, module_path);
    params.insert("names".to_string(), DataValue::List(spellings(item_name)));
    let rules = format!(
        r#"{inside}
item[id, name, hash, span, file] := inside[id, file],
  *{relation}{{ id, name, tracking_hash: hash, span @ 'NOW' }}, name in $names
"#
    );
    (rules, params)
}

/// `inside[id, file]`: the module with this path, and what is in it.
pub(crate) fn inside_rules(file_path: Option<&Path>, module_path: &[String]) -> (String, Params) {
    let (module_rules, mut params) = module_rules(module_path);
    let in_file = file_path.map_or("", |file| {
        let file = file.to_string_lossy();
        params.insert("file_path".to_string(), file.as_ref().into());
        ", file_path == $file_path"
    });
    let rules = format!(
        r#"
{module_rules}
# What is around each of these modules, up to the module of its file
within[id, outer] := module_with_path[id], outer = id
within[id, outer] := within[id, inner], *module{{ id: inner, module_id: outer @ 'NOW' }}, outer != null
inside[id, file] := within[id, file], *file_mod{{ owner_id: file, file_path @ 'NOW' }}{in_file}
inside[id, file] := inside[outer, file],
  *syntax_edge{{ source_id: outer, target_id: id, relation_kind @ 'NOW' }},
  relation_kind in ["Contains", "ImplAssociatedItem", "TraitAssociatedItem"]
"#
    );
    (rules, params)
}

/// Like [`graph_resolve_exact`], and for an item that a macro made its text. Without a file, items at this path
/// in any file.
pub fn find_item_texts(
    db: &Database,
    relation: &str,
    file_path: Option<&Path>,
    module_path: &[String],
    item_name: &str,
) -> Result<Vec<OneText>, DbError> {
    let items = find_each_item(db, relation, file_path, module_path, item_name)?;
    Ok(OneText::of_items(items))
}

fn find_each_item(
    db: &Database,
    relation: &str,
    file_path: Option<&Path>,
    module_path: &[String],
    item_name: &str,
) -> Result<Vec<ItemText>, DbError> {
    let (item_rules, params) = item_rules(relation, file_path, module_path, item_name);
    let script = format!(
        r#"
{item_rules}
?[id, name, file_path, file_hash, hash, span, namespace] := item[id, name, hash, span, file],
  *file_mod{{ owner_id: file, file_path, file_hash, namespace @ 'NOW' }}
{COMPUTE_ONCE}
"#
    );
    items_with_texts(db, &db.raw_query_params(&script, params)?)
}

/// Resolve nodes by canonical module path and item name within a specific file at NOW.
/// Returns EmbeddingData rows suitable for IO/snippet operations.
///
/// - relation: the primary relation/table name (e.g., "function", "struct", etc.)
/// - file_path: absolute file path (string-equal match)
/// - module_path: canonical module path segments, including leading "crate", e.g. ["crate","mod","submod"]
/// - item_name: simple item name at the tail of the canonical path
///
/// The names may be written with or without `r#`.
///
/// Each item is here, also if several are one text, see [`OneText`].
pub fn graph_resolve_exact(
    db: &Database,
    relation: &str,
    file_path: &Path,
    module_path: &[String],
    item_name: &str,
) -> Result<Vec<EmbeddingData>, DbError> {
    let items = find_each_item(db, relation, Some(file_path), module_path, item_name)?;
    items.into_iter().map(place_in_file).collect()
}

/// The database as it is, or as it was.
#[derive(Clone, Copy)]
pub(crate) struct Moment<'a> {
    db: &'a Database,
    /// Microseconds since 1970.
    time: Option<i64>,
}

impl<'a> Moment<'a> {
    pub fn now(db: &'a Database) -> Self {
        Self { db, time: None }
    }

    pub fn at(db: &'a Database, time: i64) -> Self {
        let time = Some(time);
        Self { db, time }
    }

    /// The rows at this time. The script says `@ 'NOW'` for each table.
    pub fn db(&self) -> &'a Database {
        self.db
    }

    pub fn rows(
        self,
        script: &str,
        params: BTreeMap<String, DataValue>,
    ) -> Result<Vec<Vec<DataValue>>, DbError> {
        let script = match self.time {
            Some(time) => script.replace("@ 'NOW'", &format!("@ {time}")).into(),
            None => std::borrow::Cow::from(script),
        };
        let found = self
            .db
            .run_script(&script, params, ScriptMutability::Immutable);
        Ok(found.map_err(|e| DbError::Cozo(e.to_string()))?.rows)
    }
}

/// The name of the trait or type that an associated item belongs to, as written between the module
/// and the item in a path: `Lamp` in `crate::lamps::Lamp::new`.
pub fn assoc_owner(db: &Database, item_id: Uuid) -> Result<String, DbError> {
    let script = r#"
owner[owner_id] := id = $id, *method{id, owner_id @ 'NOW'}
owner[owner_id] := id = $id, *assoc_const{id, owner_id @ 'NOW'}
owner[owner_id] := id = $id, *assoc_type{id, owner_id @ 'NOW'}
?[kind, value] := owner[value], kind = 'owner'
"#;
    let now = Moment::now(db);
    let (_, owner_id) = one_by_id(now, script, item_id)?;
    owner_label(now, to_uuid(&owner_id)?)
}

/// The name of a trait, or of the type of an impl.
pub(crate) fn owner_label(moment: Moment, owner_id: Uuid) -> Result<String, DbError> {
    let script = r#"
?[kind, value] := id = $id, *trait{id, name: value @ 'NOW'}, kind = 'trait'
?[kind, value] := id = $id, *impl{id, self_type: value @ 'NOW'}, kind = 'impl'
"#;
    let (kind, value) = one_by_id(moment, script, owner_id)?;
    match kind.as_str() {
        "trait" => to_string(&value),
        _ => type_label(moment, to_uuid(&value)?),
    }
}

/// [`owner_label`] of many, read at once.
fn owner_labels(
    moment: Moment,
    owners: &BTreeSet<Uuid>,
) -> Result<BTreeMap<Uuid, String>, DbError> {
    let script = r#"
wanted[id] <- $ids
?[id, name, self_type] := wanted[id], *trait{id, name @ 'NOW'}, self_type = null
?[id, name, self_type] := wanted[id], *impl{id, self_type @ 'NOW'}, name = null
"#;
    let rows = moment.rows(script, Database::ids_param(owners))?;
    let types = rows.iter().map(|row| &row[2]);
    let types = types.filter(|id| **id != DataValue::Null).map(to_uuid);
    let types = type_labels(moment, &types.collect::<Result<_, _>>()?)?;
    let labels = rows.iter().map(|row| {
        let label = match &row[2] {
            DataValue::Null => to_string(&row[1])?,
            id => types[&to_uuid(id)?].clone(),
        };
        Ok((to_uuid(&row[0])?, label))
    });
    labels.collect()
}

/// Found items, with or without a place in a file.
pub trait HasItemId {
    fn item_id(&self) -> Uuid;
}

impl HasItemId for EmbeddingData {
    fn item_id(&self) -> Uuid {
        self.id
    }
}

impl HasItemId for ItemText {
    fn item_id(&self) -> Uuid {
        self.id()
    }
}

/// Keeps the associated items that belong to `owner`. Generic arguments in `owner` are ignored.
pub fn keep_items_of<T: HasItemId>(
    db: &Database,
    items: Vec<T>,
    owner: &str,
) -> Result<Vec<T>, DbError> {
    let owner = owner.split('<').next().unwrap_or(owner).trim();
    let owner = owner.replace("r#", "");
    let now = Moment::now(db);
    let ids: BTreeSet<_> = items.iter().map(HasItemId::item_id).collect();
    let script = r#"
wanted[id] <- $ids
?[id, owner_id] := wanted[id], *method{id, owner_id @ 'NOW'}
?[id, owner_id] := wanted[id], *assoc_const{id, owner_id @ 'NOW'}
?[id, owner_id] := wanted[id], *assoc_type{id, owner_id @ 'NOW'}
"#;
    let rows = now.rows(script, Database::ids_param(&ids))?;
    let owners = rows
        .iter()
        .map(|row| Ok((to_uuid(&row[0])?, to_uuid(&row[1])?)));
    let owners = owners.collect::<Result<BTreeMap<_, _>, DbError>>()?;
    let labels = owner_labels(now, &owners.values().copied().collect())?;
    let mut kept = Vec::new();
    for item in items {
        let id = item.item_id();
        let label = owners.get(&id).and_then(|owner| labels.get(owner));
        let label = label.ok_or_else(|| {
            DbError::QueryExecution(format!("the associated item {id} has no owner"))
        })?;
        if label.replace("r#", "") == owner {
            kept.push(item);
        }
    }
    Ok(kept)
}

/// Keeps the modules whose own path is `path`, not those inside it.
pub fn keep_modules_at<T: HasItemId>(
    db: &Database,
    mut items: Vec<T>,
    path: &[String],
) -> Result<Vec<T>, DbError> {
    let (module_rules, mut params) = module_rules(path);
    let ids = items
        .iter()
        .map(|item| DataValue::List(vec![DataValue::Uuid(UuidWrapper(item.item_id()))]));
    params.insert("ids".to_string(), DataValue::List(ids.collect()));
    let script =
        format!("{module_rules}\nwanted[id] <- $ids\n?[id] := wanted[id], module_with_path[id]");
    let rows = db
        .run_script(&script, params, ScriptMutability::Immutable)
        .map_err(|e| DbError::Cozo(e.to_string()))?
        .rows;
    let ids = rows.iter().map(|row| to_uuid(&row[0]));
    let ids = ids.collect::<Result<Vec<_>, _>>()?;
    items.retain(|item| ids.contains(&item.item_id()));
    Ok(items)
}

/// [`type_labels`] of one type.
pub(crate) fn type_label(moment: Moment, type_id: Uuid) -> Result<String, DbError> {
    let mut labels = type_labels(moment, &BTreeSet::from([type_id]))?;
    Ok(labels.remove(&type_id).expect("each has a label"))
}

/// Types as text, without lifetimes, generic arguments or the path in front of a name.
///
/// All types are read at once, then all that are directly inside them, and so on.
pub(crate) fn type_labels(
    moment: Moment,
    ids: &BTreeSet<Uuid>,
) -> Result<BTreeMap<Uuid, String>, DbError> {
    let script = r#"
wanted[id] <- $ids
?[id, kind, value] := wanted[id], *named_type{type_id: id, path: value @ 'NOW'}, kind = 'named'
?[id, kind, value] := wanted[id], *reference_type{type_id: id, is_mutable, references_type: value @ 'NOW'}, is_mutable == false, kind = '&'
?[id, kind, value] := wanted[id], *reference_type{type_id: id, is_mutable, references_type: value @ 'NOW'}, is_mutable == true, kind = '&mut '
?[id, kind, value] := wanted[id], *raw_pointer_type{type_id: id, is_mutable, points_to: value @ 'NOW'}, is_mutable == false, kind = '*const '
?[id, kind, value] := wanted[id], *raw_pointer_type{type_id: id, is_mutable, points_to: value @ 'NOW'}, is_mutable == true, kind = '*mut '
?[id, kind, value] := wanted[id], *paren_type{type_id: id, inner_type: value @ 'NOW'}, kind = ''
?[id, kind, value] := wanted[id], *slice_type{type_id: id, element_type: value @ 'NOW'}, kind = 'slice'
?[id, kind, value] := wanted[id], *array_type{type_id: id, element_type: value @ 'NOW'}, kind = 'array'
?[id, kind, value] := wanted[id], *tuple_type{type_id: id, element_types: value @ 'NOW'}, kind = 'tuple'
?[id, kind, value] := wanted[id], *trait_object_type{type_id: id, trait_bounds: value @ 'NOW'}, kind = 'dyn'
?[id, kind, value] := wanted[id], *trait_ref_type{type_id: id, path: value @ 'NOW'}, kind = 'named'
?[id, kind, value] := wanted[id], *function_type{type_id: id @ 'NOW'}, kind = 'fn', value = null
?[id, kind, value] := wanted[id], *never_type{type_id: id @ 'NOW'}, kind = 'never', value = null
?[id, kind, value] := wanted[id], *macro_type{type_id: id, name: value @ 'NOW'}, kind = 'macro'
"#;
    let mut types = BTreeMap::new();
    let mut wanted = ids.clone();
    while !wanted.is_empty() {
        let mut inside = BTreeSet::new();
        for row in moment.rows(script, Database::ids_param(&wanted))? {
            let (id, kind) = (to_uuid(&row[0])?, to_string(&row[1])?);
            match (kind.as_str(), &row[2]) {
                ("named" | "fn" | "never" | "macro", _) => {}
                (_, DataValue::List(ids)) => {
                    inside.extend(ids.iter().map(to_uuid).collect::<Result<Vec<_>, _>>()?);
                }
                (_, id) => {
                    inside.insert(to_uuid(id)?);
                }
            }
            if types.insert(id, (kind, row[2].clone())).is_some() {
                return Err(DbError::QueryExecution(format!(
                    "expected one row for {id}, found more"
                )));
            }
        }
        if let Some(id) = wanted.iter().find(|id| !types.contains_key(id)) {
            return Err(DbError::QueryExecution(format!(
                "expected one row for {id}, found 0"
            )));
        }
        inside.retain(|id| !types.contains_key(id));
        wanted = inside;
    }
    let labels = ids.iter().map(|id| Ok((*id, label_of(&types, *id)?)));
    labels.collect()
}

/// The label of one of `types`, which has the kind and value of each type and of all inside it.
fn label_of(types: &BTreeMap<Uuid, (String, DataValue)>, id: Uuid) -> Result<String, DbError> {
    let (kind, value) = &types[&id];
    let inner = || label_of(types, to_uuid(value)?);
    let labels = |separator: &str| -> Result<String, DbError> {
        let ids = value.get_slice().unwrap_or(&[]).iter();
        let labels = ids.map(|id| label_of(types, to_uuid(id)?));
        Ok(labels.collect::<Result<Vec<_>, _>>()?.join(separator))
    };
    Ok(match kind.as_str() {
        "named" => {
            let name = value.get_slice().and_then(|path| path.last());
            to_string(
                name.ok_or_else(|| {
                    DbError::QueryExecution(format!("type {id} has an empty path"))
                })?,
            )?
        }
        "slice" => format!("[{}]", inner()?),
        "array" => format!("[{}; _]", inner()?),
        "tuple" => format!("({})", labels(", ")?),
        "dyn" => format!("dyn {}", labels(" + ")?),
        "fn" => "fn(_)".to_string(),
        "never" => "!".to_string(),
        "macro" => format!("{}!", to_string(value)?),
        prefix => format!("{prefix}{}", inner()?),
    })
}

/// Runs a query for `$id` that must give exactly one `[kind, value]` row.
fn one_by_id(moment: Moment, script: &str, id: Uuid) -> Result<(String, DataValue), DbError> {
    let params = BTreeMap::from([("id".to_string(), DataValue::Uuid(UuidWrapper(id)))]);
    let rows = moment.rows(script, params)?;
    match rows.as_slice() {
        [row] => Ok((to_string(&row[0])?, row[1].clone())),
        _ => Err(DbError::QueryExecution(format!(
            "expected one row for {id}, found {}",
            rows.len()
        ))),
    }
}

/// This function is intended to be a helper that assists with a tool call to find all the edges
/// leading to or from a target item, as specified by their node kind, file path, module path, and
/// item name.
///
/// Returns all the info needed for either the LLM to learn more about the code item, or for
/// chained tool calls to use the target_id or source_id for other traversal methods.
//
// Because we have the relations in the database as see in `ploke-embed` schema, there are several
// relations we can show here, c.f. ploke/crates/ingest/ploke-transform/src/schema/edges.rs
//
// However, our first pass will be more constrained, since we only want to display the edges that
// lead to or from embedded nodes, which means all the nodes in `NodeType::primary_nodes()`, c.f.
// ploke/crates/ploke-db/src/query/builder.rs
pub fn graph_resolve_edges(
    db: &Database,
    relation: &str,
    file_path: &Path,
    module_path: &[String],
    item_name: &str,
) -> Result<Vec<ResolvedEdgeData>, DbError> {
    let (item_rules, params) = item_rules(relation, Some(file_path), module_path, item_name);
    let mut kinds = NodeType::primary_and_assoc_nodes().into_iter();
    let kind = kinds.find(|kind| kind.relation_str() == relation);
    let kind = kind.ok_or_else(|| {
        DbError::QueryExecution(format!("`{relation}` is no table of named items"))
    })?;
    let outer = kind.outer_column();
    let name_rules = NodeType::primary_and_assoc_nodes()
        .map(|kind| {
            let table = kind.relation_str();
            format!("name_of[id, name] := wanted[id], *{table}{{ id, name @ 'NOW' }}\n")
        })
        .concat();

    let script = format!(
        r#"
{item_rules}

link[id, name, other, relation_kind] := item[id, name, hash, span, file],
  *syntax_edge{{ source_id: id, target_id: other, relation_kind @ 'NOW' }}

# What can link to the item: what it is in, the `mod` lines of its file, and its siblings and what these own, as a
# function, method or const does whose code it is in
from[id, other] := item[id, name, hash, span, file], *{relation}{{ id, {outer}: other @ 'NOW' }}, other != null
from[id, other] := item[id, name, hash, span, file],
  *file_mod{{ owner_id: id, declared_by @ 'NOW' }}, other in declared_by
from[id, other] := item[id, name, hash, span, file], *{relation}{{ id, {outer}: outer @ 'NOW' }}, outer != null,
  *syntax_edge{{ source_id: outer, target_id: other @ 'NOW' }}
from[id, other] := item[id, name, hash, span, file], *{relation}{{ id, {outer}: outer @ 'NOW' }}, outer != null,
  *syntax_edge{{ source_id: outer, target_id: owner @ 'NOW' }},
  *syntax_edge{{ source_id: owner, target_id: other, relation_kind @ 'NOW' }},
  relation_kind in ['ImplAssociatedItem', 'TraitAssociatedItem']
link[id, name, other, relation_kind] := item[id, name, hash, span, file], from[id, other],
  *syntax_edge{{ source_id: other, target_id: id, relation_kind @ 'NOW' }}

wanted[other] := link[id, name, other, relation_kind]
{ABOVE_WANTED_RULES}
{name_rules}

node_with_context[id, name, canon_path, file_path] := name_of[id, name],
  outer_of[id, mod_id],
  *module{{ id: mod_id, path: canon_path @ 'NOW' }},
  above[id, file],
  *file_mod{{ owner_id: file, file_path @ 'NOW' }}

# A method or const of an impl or trait whose code has the item is in the module of that impl or trait.
node_with_context[id, name, canon_path, file_path] := link[item, item_name, id, relation_kind],
  relation_kind in ['CodeItem', 'InitializerItem'], name_of[id, name],
  outer_of[id, owner], outer_of[owner, mod_id],
  *module{{ id: mod_id, path: canon_path @ 'NOW' }},
  above[id, file],
  *file_mod{{ owner_id: file, file_path @ 'NOW' }}

# A module in its own file has no `Contains` parent. Its path is its own, as a lookup needs it.
node_with_context[id, name, canon_path, file_path] := wanted[id],
  *module{{ id, name, path: canon_path @ 'NOW' }},
  *file_mod{{ owner_id: id, file_path @ 'NOW' }}

?[source_name, target_name, source_id, target_id, canon_path, file_path, relation_kind] :=
  link[source_id, source_name, target_id, relation_kind],
  node_with_context[target_id, target_name, canon_path, file_path]
{COMPUTE_ONCE}
"#
    );

    let qr = db.raw_query_params(&script, params)?;
    tracing::debug!(
        headers = ?qr.headers,
        rows_len = qr.rows.len(),
        "graph_resolve_edges query result"
    );
    // Map ploke_error::Error into DbError::Cozo for now; we can introduce a dedicated error variant later.
    qr.to_resolved_edges()
        .map_err(|e| DbError::Cozo(e.to_string()))
}

/// Basic metadata needed to invoke `graph_resolve_edges` for a node.
#[derive(Debug, Clone)]
pub struct PrimaryNodeRow {
    pub relation: String,
    pub name: String,
    pub file_path: PathBuf,
    pub module_path: Vec<String>,
}

/// Enumerate all primary nodes that have embeddings, capturing enough context to call
/// `graph_resolve_edges`.
pub fn list_primary_nodes(db: &Database) -> Result<Vec<PrimaryNodeRow>, DbError> {
    let common_fields_embedded: &str = COMMON_FIELDS_EMBEDDED.as_ref();
    let relation_rules = NodeType::primary_nodes()
        .iter()
        .map(|nt| {
            let rel = nt.relation_str();
            format!(
                r#"
rel_{rel}[relation, name, file_path, mod_path] :=
  has_embedding[id, name, hash, span],
  ancestor[id, mod_id],
  *module{{ id: mod_id, path: mod_path @ 'NOW' }},
  file_owner_for_module[mod_id, file_owner_id],
  *file_mod{{ owner_id: file_owner_id, file_path @ 'NOW' }},
  relation = "{rel}"
"#,
                rel = rel
            )
        })
        .collect::<Vec<_>>()
        .join("\n");

    let unions = NodeType::primary_nodes()
        .iter()
        .map(|nt| {
            let rel = nt.relation_str();
            format!(
                "?[relation, name, file_path, mod_path] := rel_{rel}[relation, name, file_path, mod_path]"
            )
        })
        .collect::<Vec<_>>()
        .join("\n");

    let script = format!(
        r#"
{common_fields_embedded}

parent_of[child, parent] := *syntax_edge{{source_id: parent, target_id: child, relation_kind: "Contains" @ 'NOW' }}

ancestor[desc, desc] := *module{{ id: desc @ 'NOW' }}
ancestor[desc, asc] := parent_of[desc, asc]
ancestor[desc, asc] := parent_of[desc, intermediate], ancestor[intermediate, asc]

module_has_file_mod[mid] := *file_mod{{ owner_id: mid @ 'NOW' }}
file_owner_for_module[mod_id, file_owner_id] := module_has_file_mod[mod_id], file_owner_id = mod_id
file_owner_for_module[mod_id, file_owner_id] := ancestor[mod_id, parent], module_has_file_mod[parent], file_owner_id = parent

{relation_rules}

{unions}
"#,
        common_fields_embedded = common_fields_embedded,
        relation_rules = relation_rules,
        unions = unions
    );

    let qr = db.raw_query(&script)?;
    let relation_idx = get_pos(&qr.headers, "relation")?;
    let name_idx = get_pos(&qr.headers, "name")?;
    let file_idx = get_pos(&qr.headers, "file_path")?;
    let mod_idx = get_pos(&qr.headers, "mod_path")?;

    let rows = qr
        .rows
        .into_iter()
        .map(|row| {
            let relation = to_string(&row[relation_idx])?;
            let name = to_string(&row[name_idx])?;
            let file_path = PathBuf::from(to_string(&row[file_idx])?);
            let module_path = row[mod_idx]
                .get_slice()
                .unwrap_or(&[])
                .iter()
                .filter_map(|v| v.get_str().map(str::to_owned))
                .collect::<Vec<_>>();
            Ok(PrimaryNodeRow {
                relation,
                name,
                file_path,
                module_path,
            })
        })
        .collect::<Result<Vec<_>, DbError>>()?;

    Ok(rows)
}

/// Run `graph_resolve_edges` for every primary node, returning successes and failures for inspection.
pub fn resolve_edges_for_all_primary(
    db: &Database,
) -> Vec<(PrimaryNodeRow, Result<Vec<ResolvedEdgeData>, DbError>)> {
    match list_primary_nodes(db) {
        Ok(nodes) => nodes
            .into_iter()
            .map(|row| {
                let res = graph_resolve_edges(
                    db,
                    &row.relation,
                    row.file_path.as_path(),
                    &row.module_path,
                    &row.name,
                );
                (row, res)
            })
            .collect(),
        Err(err) => vec![(
            PrimaryNodeRow {
                relation: "<error>".into(),
                name: "<error>".into(),
                file_path: PathBuf::new(),
                module_path: Vec::new(),
            },
            Err(err),
        )],
    }
}

/// Count syntax edges of a given relation_kind.
pub fn count_edges_by_kind(db: &Database, relation_kind: &str) -> Result<usize, DbError> {
    let rel_lit = serde_json::to_string(&relation_kind).unwrap_or_else(|_| "\"\"".to_string());
    let script = format!(
        r#"
?[count(relation_kind)] :=
    *syntax_edge{{relation_kind @ 'NOW'}},
    relation_kind == {rel_lit}
"#
    );
    let qr = db
        .run_script(&script, BTreeMap::new(), cozo::ScriptMutability::Immutable)
        .map_err(|e| DbError::Cozo(e.to_string()))?;
    Database::into_usize(qr)
}

/// Resolve nodes by canonical module path and item name (no file_path equality).
/// This relaxed resolver is intended for diagnostics and as a fallback when
/// absolute file paths differ across environments. It mirrors the projection of
/// `graph_resolve_exact` but omits the `file_path == ...` filter.
pub fn resolve_nodes_by_canon(
    db: &Database,
    relation: &str,
    module_path: &[String],
    item_name: &str,
) -> Result<Vec<EmbeddingData>, DbError> {
    let items = find_each_item(db, relation, None, module_path, item_name)?;
    items.into_iter().map(place_in_file).collect()
}

#[cfg(test)]
mod tests {
    use std::{collections::VecDeque, ops::Deref};

    use cozo::{DataValue, UuidWrapper};
    use itertools::Itertools;
    use ploke_common::fixtures_crates_dir;
    use ploke_core::ItemKind;
    use ploke_test_utils::test_run_phases_and_collect;
    use std::collections::HashMap;
    use syn_parser::{parser::relations::SyntacticRelation, utils::LogStyle};
    use syn_parser_fixtures::ParanoidArgs;
    use tracing::{Level, info, level_filters::LevelFilter};
    use tracing_subscriber::{layer::SubscriberExt as _, util::SubscriberInitExt};

    use super::PrimaryNodeRow;
    use crate::{
        Database, DbError,
        helpers::count_edges_by_kind,
        log_script,
        multi_embedding::{
            db_ext::{EmbeddingExt, TEST_DB_IMMUTABLE},
            hnsw_ext::init_tracing_once,
        },
        result::typed_rows::ResolvedEdgeData,
        run_script,
    };

    #[test]
    fn resolve_exact_basic() -> Result<(), DbError> {
        let cozo_db = ploke_test_utils::setup_db_full_multi_embedding("fixture_nodes")
            .expect("database must be set up correctly");
        let db = Database::new(cozo_db);

        let fixture_root = fixtures_crates_dir().join("fixture_nodes");
        let file_path = fixture_root.join("src/const_static.rs");
        let module_path = vec!["crate".to_string(), "const_static".to_string()];
        let rows =
            super::graph_resolve_exact(&db, "const", &file_path, &module_path, "TOP_LEVEL_BOOL")?;

        assert_eq!(rows.len(), 1, "expected a single const result");
        assert_eq!(rows[0].name, "TOP_LEVEL_BOOL");
        assert_eq!(rows[0].file_path, file_path);
        Ok(())
    }

    #[test]
    #[ignore = "possibly bugged, revisit soon 2025-12-29"]
    fn resolve_edges_basic() -> Result<(), DbError> {
        let cozo_db = ploke_test_utils::setup_db_full_multi_embedding("fixture_nodes")
            .expect("database must be set up correctly");
        let db = Database::new(cozo_db);

        let fixture_root = fixtures_crates_dir().join("fixture_nodes");
        let file_path = fixture_root.join("src/const_static.rs");
        let module_path = vec!["crate".to_string(), "const_static".to_string()];
        let rows =
            super::graph_resolve_edges(&db, "const", &file_path, &module_path, "TOP_LEVEL_BOOL")?;

        assert!(
            !rows.is_empty(),
            "graph_resolve_edges should return at least one edge"
        );
        assert_eq!(rows[0].source_name, "TOP_LEVEL_BOOL");
        assert_eq!(rows[0].file_path, file_path);
        Ok(())
    }

    #[test]
    fn resolve_edges_module() -> Result<(), DbError> {
        let cozo_db = ploke_test_utils::setup_db_full_multi_embedding("fixture_nodes")
            .expect("database must be set up correctly");
        let db = Database::new(cozo_db);

        let fixture_root = fixtures_crates_dir().join("fixture_nodes");
        let file_path = fixture_root.join("src/const_static.rs");
        let module_path = vec!["crate".to_string(), "const_static".to_string()];
        let resolved =
            super::graph_resolve_exact(&db, "module", &file_path, &module_path, "const_static")?;
        assert!(
            !resolved.is_empty(),
            "expected to resolve the module node for const_static.rs"
        );
        let rows =
            super::graph_resolve_edges(&db, "module", &file_path, &module_path, "const_static")?;

        assert!(
            !rows.is_empty(),
            "graph_resolve_edges should return at least one edge"
        );
        assert_eq!(rows[0].source_name, "const_static");
        assert_eq!(rows[0].file_path, file_path);
        Ok(())
    }

    #[test]
    fn resolve_edges_all_primary_smoke() -> Result<(), DbError> {
        let cozo_db = ploke_test_utils::setup_db_full_multi_embedding("fixture_nodes")
            .expect("database must be set up correctly");
        let db = Database::new(cozo_db);

        let results = super::resolve_edges_for_all_primary(&db);
        let total = results.len();
        let successes = results.iter().filter(|(_, r)| r.is_ok()).count();
        let successes_with_edges = results
            .iter()
            .filter(|(_, r)| matches!(r, Ok(v) if !v.is_empty()))
            .count();
        let one_edge_count = results
            .iter()
            .filter(|(_, r)| matches!(r, Ok(v) if v.len() == 1))
            .count();

        println!(
            "resolve_edges_for_all_primary: total={}, ok={}, ok_with_edges={}, one_edge_nodes={}",
            total, successes, successes_with_edges, one_edge_count
        );

        // Print the top 10 nodes by edge count (with a small preview of targets).
        let mut ok_results: Vec<(&PrimaryNodeRow, &Vec<ResolvedEdgeData>)> = results
            .iter()
            .filter_map(|(row, res)| res.as_ref().ok().map(|edges| (row, edges)))
            .filter(|(_, edges)| !edges.is_empty())
            .collect();
        ok_results.sort_by(|a, b| b.1.len().cmp(&a.1.len()));

        for (row, edges) in ok_results.into_iter().take(10) {
            let sample_targets = edges
                .iter()
                .take(5)
                .map(|e| format!("{} ({})", e.target_name, e.relation_kind))
                .join(", ");
            let canon = edges
                .get(0)
                .map(|e| e.canon_path.0.clone())
                .unwrap_or_else(|| "<unknown>".to_string());
            println!(
                "{} {} [{}] -> {} edges: [{}]",
                row.relation,
                row.name,
                canon,
                edges.len(),
                sample_targets
            );
        }

        // Relation-kind histogram across all resolved edges.
        let mut rel_counts: HashMap<&str, usize> = HashMap::new();
        for (_, res) in &results {
            if let Ok(edges) = res {
                for e in edges {
                    *rel_counts.entry(e.relation_kind.as_str()).or_default() += 1;
                }
            }
        }
        let mut rels_sorted: Vec<_> = rel_counts.into_iter().collect();
        rels_sorted.sort_by(|a, b| b.1.cmp(&a.1));
        let rels_preview = rels_sorted
            .iter()
            .take(5)
            .map(|(k, v)| format!("{k}: {v}"))
            .join(", ");
        println!("relation counts (top): {rels_preview}");

        assert!(total > 0, "should find at least one primary node");
        assert!(
            successes > 0,
            "at least one node should resolve successfully"
        );
        assert!(
            successes_with_edges > 0,
            "at least one node should have edges"
        );
        Ok(())
    }

    #[test]
    fn test_tracing_prints() {
        init_tracing_once("test-edges", Level::INFO);
        tracing::info!("info");
        tracing::warn!("warn");
        tracing::debug!("debug");
        tracing::trace!("trace");
        tracing::error!("error");
        tracing::info!(target: "test-edges", "info");
        tracing::warn!(target: "test-edges", "warn");
        tracing::debug!(target: "test-edges", "debug");
        tracing::trace!(target: "test-edges", "trace");
        tracing::error!(target: "test-edges", "error");
        tracing::info!(target: "not-target", "info");
        tracing::warn!(target: "not-target", "warn");
        tracing::debug!(target: "not-target", "debug");
        tracing::trace!(target: "not-target", "trace");
        tracing::error!(target: "not-target", "error");
    }

    /// Run the full edge sweep against the workspace `ploke-db` crate to see a more realistic edge profile.
    #[test]
    #[ignore = "A long-running demonstration that introspects edges for ploke-db, takes about a minute"]
    fn resolve_edges_all_primary_ploke_db() -> Result<(), DbError> {
        let x = ploke_test_utils::init_test_tracing_with_target("test-edges", Level::INFO);
        let cozo_db = ploke_test_utils::setup_db_full_crate("ploke-db")
            .expect("workspace crate database must be set up correctly");
        let db = Database::new(cozo_db);

        tracing::info!(target: "test-edges", "starting test");

        let results = super::resolve_edges_for_all_primary(&db);
        let total = results.len();
        let successes = results.iter().filter(|(_, r)| r.is_ok()).count();
        let successes_with_edges = results
            .iter()
            .filter(|(_, r)| matches!(r, Ok(v) if !v.is_empty()))
            .count();
        let one_edge_count = results
            .iter()
            .filter(|(_, r)| matches!(r, Ok(v) if v.len() == 1))
            .count();

        tracing::info!(
            "[ploke-db] resolve_edges_for_all_primary: total={}, ok={}, ok_with_edges={}, one_edge_nodes={}",
            total,
            successes,
            successes_with_edges,
            one_edge_count
        );

        let mut ok_results: Vec<(&PrimaryNodeRow, &Vec<ResolvedEdgeData>)> = results
            .iter()
            .filter_map(|(row, res)| res.as_ref().ok().map(|edges| (row, edges)))
            .filter(|(_, edges)| !edges.is_empty())
            .collect();
        ok_results.sort_by(|a, b| b.1.len().cmp(&a.1.len()));

        for (row, edges) in ok_results.iter().take(10) {
            let sample_targets = edges
                .iter()
                .take(5)
                .map(|e| format!("{} ({})", e.target_name, e.relation_kind))
                .join(", ");
            let canon = edges
                .get(0)
                .map(|e| e.canon_path.0.clone())
                .unwrap_or_else(|| "<unknown>".to_string());
            println!(
                "[ploke-db] {} {} [{}] -> {} edges: [{}]",
                row.relation,
                row.name,
                canon,
                edges.len(),
                sample_targets
            );
        }

        let mut rel_counts: HashMap<&str, usize> = HashMap::new();
        for (_, res) in &results {
            if let Ok(edges) = res {
                for e in edges {
                    *rel_counts.entry(e.relation_kind.as_str()).or_default() += 1;
                }
            }
        }
        let mut rels_sorted: Vec<_> = rel_counts.into_iter().collect();
        rels_sorted.sort_by(|a, b| b.1.cmp(&a.1));
        let rels_preview = rels_sorted
            .iter()
            .take(10)
            .map(|(k, v)| format!("{k}: {v}"))
            .join(", ");
        println!("[ploke-db] relation counts (top): {rels_preview}");

        assert!(total > 0, "should find at least one primary node");
        assert!(
            successes > 0,
            "at least one node should resolve successfully"
        );
        assert!(
            successes_with_edges > 0,
            "at least one node should have edges"
        );
        let all_edge_kinds = [
            "Contains",
            "ResolvesToDefinition",
            "CustomPath",
            "Sibling",
            "ModuleImports",
            "ReExports",
            "ImportedBy",
            "StructField",
            "UnionField",
            "VariantField",
            "EnumVariant",
            "ImplAssociatedItem",
            "TraitAssociatedItem",
        ];
        let mut all_counts: VecDeque<(&'static str, usize)> = VecDeque::new();
        for kind in all_edge_kinds {
            let count = count_edges_by_kind(&db, kind)?;
            all_counts.push_front((kind, count));
        }
        let sorted = all_counts.iter().sorted_by(|a, b| Ord::cmp(&b.1, &a.1));
        let printable = sorted
            .map(|(kind, count)| format!("{kind: <20} | {count}"))
            .join("\n");
        tracing::info!(target: "test-edges", "Edges sorted by count:\n{}", printable);
        Ok(())
    }

    #[test]
    fn count_edges_by_kind_contains_fixture_nodes() -> Result<(), DbError> {
        let cozo_db = ploke_test_utils::setup_db_full_multi_embedding("fixture_nodes")
            .expect("database must be set up correctly");
        let db = Database::new(cozo_db);
        let contains_count = super::count_edges_by_kind(&db, "Contains")?;
        assert!(contains_count > 0, "fixture should have Contains edges");
        Ok(())
    }

    #[test]
    fn graph_resolve_exact_matches_fixture_nodes_struct() -> Result<(), DbError> {
        let cozo_db = ploke_test_utils::setup_db_full_multi_embedding("fixture_nodes")
            .expect("database must be set up correctly");
        let db = Database::new(cozo_db);

        let fixture_root = fixtures_crates_dir().join("fixture_nodes");
        let file_path = fixture_root.join("src/structs.rs");
        let module_path = vec!["crate".to_string(), "structs".to_string()];
        let rows =
            super::graph_resolve_exact(&db, "struct", &file_path, &module_path, "SampleStruct")?;

        assert_eq!(rows.len(), 1, "expected a single struct result");
        let row = &rows[0];
        assert_eq!(row.name, "SampleStruct");
        assert_eq!(row.file_path, file_path);
        assert!(
            row.start_byte < row.end_byte,
            "byte span should be non-empty"
        );

        // Regenerate the expected ID using the same fixture metadata used by the paranoid tests.
        let parsed = test_run_phases_and_collect("fixture_nodes");
        let args = ParanoidArgs {
            fixture: "fixture_nodes",
            relative_file_path: "src/structs.rs",
            expected_path: &["crate", "structs"],
            ident: "SampleStruct",
            item_kind: ItemKind::Struct,
            expected_cfg: None,
        };
        let test_info = args
            .generate_pid(&parsed)
            .map_err(|e| DbError::Cozo(e.to_string()))?;
        let expected_uuid = match test_info.test_pid().to_cozo_uuid() {
            DataValue::Uuid(UuidWrapper(uuid)) => uuid,
            other => panic!("unexpected id variant {other:?}"),
        };
        assert_eq!(
            row.id, expected_uuid,
            "resolved UUID should match the parser-generated ID"
        );

        Ok(())
    }

    #[test]
    fn graph_resolve_exact_matches_fixture_nodes_method() -> Result<(), DbError> {
        let cozo_db = ploke_test_utils::setup_db_full_multi_embedding("fixture_nodes")
            .expect("database must be set up correctly");
        let db = Database::new(cozo_db);

        let fixture_root = fixtures_crates_dir().join("fixture_nodes");
        let file_path = fixture_root.join("src/impls.rs");
        let module_path = vec!["crate".to_string(), "impls".to_string()];
        let rows = super::graph_resolve_exact(&db, "method", &file_path, &module_path, "new")?;

        assert_eq!(rows.len(), 1, "expected a single method result");
        assert_eq!(rows[0].name, "new");
        assert_eq!(rows[0].file_path, file_path);
        assert!(
            rows[0].start_byte < rows[0].end_byte,
            "method span should be non-empty"
        );

        Ok(())
    }

    #[test]
    fn shown_paths_name_the_type_and_the_inline_module() -> Result<(), ploke_error::Error> {
        let cozo_db = ploke_test_utils::setup_db_full_multi_embedding("fixture_nodes")?;
        let db = Database::new(cozo_db);
        let file_path = fixtures_crates_dir().join("fixture_nodes/src/impls.rs");

        let ids = db
            .get_all_snippet_nodes()?
            .into_iter()
            .map(|node| node.id());
        let shown = db.get_snippet_context_nodes_ordered(ids.collect())?;
        let mut paths: Vec<String> = shown
            .into_iter()
            .filter(|(node, _)| node.file_path() == file_path && node.name().ends_with("_method"))
            .map(|(_, paths)| paths.canon)
            .collect();
        paths.sort();

        assert_eq!(
            paths,
            [
                "crate::impls::&SimpleStruct::trait_method",
                "crate::impls::GenericStruct::generic_trait_method",
                "crate::impls::GenericStruct::trait_method",
                "crate::impls::GenericTrait::generic_trait_method",
                "crate::impls::PrivateTrait::private_trait_method",
                "crate::impls::SimpleStruct::private_method",
                "crate::impls::SimpleStruct::private_trait_method",
                "crate::impls::SimpleStruct::public_method",
                "crate::impls::SimpleStruct::trait_method",
                "crate::impls::SimpleTrait::trait_method",
                "crate::impls::i32::trait_method",
                "crate::impls::inner::InnerStruct::trait_method",
            ]
        );
        Ok(())
    }

    #[test]
    fn associated_consts_and_types_are_found_like_other_items() -> Result<(), ploke_error::Error> {
        let cozo_db = ploke_test_utils::setup_db_full_multi_embedding("fixture_nodes")?;
        let db = Database::new(cozo_db);
        let script = r#"
            ?[id] := *assoc_const{id @ 'NOW'}
            ?[id] := *assoc_type{id @ 'NOW'}
        "#;
        let rows = db.raw_query(script)?.rows;
        let ids: Vec<_> = rows
            .iter()
            .map(|row| crate::to_uuid(&row[0]))
            .collect::<Result<_, _>>()?;
        assert!(
            !ids.is_empty(),
            "the fixture has associated consts and types"
        );

        let found = db.get_snippet_context_nodes_ordered(ids.clone())?;
        let found: Vec<_> = found.into_iter().map(|(node, _)| node.id()).collect();
        assert_eq!(found, ids);
        Ok(())
    }

    #[test]
    fn resolve_nodes_by_canon_falls_back_when_paths_differ() -> Result<(), DbError> {
        let cozo_db = ploke_test_utils::setup_db_full_multi_embedding("fixture_nodes")
            .expect("database must be set up correctly");
        let db = Database::new(cozo_db);

        let fixtures_root = fixtures_crates_dir();
        let canonical_path = fixtures_root.join("fixture_nodes").join("src/imports.rs");
        let different_path = fixtures_root
            .join("fixture_nodes_copy")
            .join("src/imports.rs");
        let module_path = vec!["crate".to_string(), "imports".to_string()];
        let item_name = "use_imported_items";

        let strict_hit =
            super::graph_resolve_exact(&db, "function", &canonical_path, &module_path, item_name)?;
        assert_eq!(strict_hit.len(), 1, "expected strict resolver to match");

        let strict_miss =
            super::graph_resolve_exact(&db, "function", &different_path, &module_path, item_name)?;
        assert!(
            strict_miss.is_empty(),
            "path-sensitive resolver should refuse nodes from other absolute paths"
        );

        let canonical_rows =
            super::resolve_nodes_by_canon(&db, "function", &module_path, item_name)?;
        assert_eq!(
            canonical_rows.len(),
            1,
            "canonical lookup should find the node"
        );
        assert_eq!(
            canonical_rows[0].id, strict_hit[0].id,
            "canonical lookup should return the same node id"
        );
        assert_eq!(
            canonical_rows[0].file_path, canonical_path,
            "file path should reflect the stored canonical location"
        );

        Ok(())
    }

    #[test]
    fn resolve_nodes_by_canon_matches_module_lookup() -> Result<(), DbError> {
        let cozo_db = ploke_test_utils::setup_db_full_multi_embedding("fixture_nodes")
            .expect("database must be set up correctly");
        let db = Database::new(cozo_db);

        let fixture_root = fixtures_crates_dir().join("fixture_nodes");
        let file_path = fixture_root.join("src/const_static.rs");
        let module_path = vec!["crate".to_string(), "const_static".to_string()];
        let item_name = "const_static";

        let strict_hit =
            super::graph_resolve_exact(&db, "module", &file_path, &module_path, item_name)?;
        assert_eq!(strict_hit.len(), 1, "expected strict resolver to match");

        let canonical_rows = super::resolve_nodes_by_canon(&db, "module", &module_path, item_name)?;
        assert!(
            canonical_rows.len() >= 1,
            "canonical lookup should find at least one matching module node"
        );
        assert!(
            canonical_rows.iter().any(|row| row.id == strict_hit[0].id),
            "canonical lookup should include the strict resolver's module node id"
        );

        Ok(())
    }
}
