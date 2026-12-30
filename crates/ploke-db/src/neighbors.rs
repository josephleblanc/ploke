//! The items above, beside and below an item in the module tree.
//!
//! Two things are looked through, because a path does not name them:
//! - A `mod foo;` line and the file it leads to are one module.
//! - The items of an `impl` belong to its type, or to the module if the type is not an item here.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use cozo::{DataValue, UuidWrapper};
use uuid::Uuid;

use crate::{
    Database, DbError, NodeType,
    database::{to_string, to_string_list, to_uuid},
    helpers::{Moment, type_label, type_labels},
    multi_embedding::db_ext::{ABOVE_WANTED_RULES, COMPUTE_ONCE, outer_rules},
};

/// What names an item in an exact lookup.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ItemAddress {
    /// The path of the module. For an associated item, its type or trait follows.
    pub module_path: Vec<String>,
    pub name: String,
    pub kind: &'static str,
    pub file_path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Neighbors {
    /// More than one if a file is declared by several `mod` lines.
    pub parents: Vec<ItemAddress>,
    pub siblings: Vec<ItemAddress>,
    pub children: Vec<ItemAddress>,
}

/// Each rule starts from the item that is asked for, so the cost does not grow with the crate.
const RULES: &str = concat!(
    r#"
# From a `mod foo;` line to the file it leads to
asked_file[file] := id = $id, *syntax_edge{source_id: id, target_id: file, relation_kind @ 'NOW'},
  relation_kind in ["ResolvesToDefinition", "CustomPath"]
focus[id] := asked_file[id]
is_line[id] := id = $id, asked_file[_]
focus[id] := id = $id, not is_line[id]

# Around it is a module, a trait or an impl
"#,
    outer_rules!("outer_of_focus", "focus"),
    r#"
line_of[line] := focus[file], *file_mod{owner_id: file, declared_by @ 'NOW'}, line in declared_by
own_impl[owner, mod_id] := outer_of_focus[_, owner], *impl{id: owner, module_id: mod_id @ 'NOW'}
# The type of an impl, if it is an item here
own_type[owner, ty] := own_impl[owner, _], *impl{id: owner, self_type @ 'NOW'},
  *type_relation{source_id: self_type, target_id: ty, target_kind @ 'NOW'}, target_kind != 'GenericParam'

is_impl[owner] := own_impl[owner, _]
is_typed[owner] := own_type[owner, _]
parent[id] := outer_of_focus[_, id], not is_impl[id]
parent[id] := line_of[line], *module{id: line, module_id: id @ 'NOW'}, id != null
parent[id] := own_type[_, id]
parent[id] := own_impl[owner, id], not is_typed[owner]

around[id] := focus[id]
around[id] := parent[id]
contained[outer, id] := around[outer], *syntax_edge{source_id: outer, target_id: id, relation_kind @ 'NOW'},
  relation_kind in ["Contains", "TraitAssociatedItem"]
file_of_line[line, file] := contained[_, line], *syntax_edge{source_id: line, target_id: file, relation_kind @ 'NOW'},
  relation_kind in ["ResolvesToDefinition", "CustomPath"]
impl_here[outer, owner, self_type] := contained[outer, owner], *impl{id: owner, self_type @ 'NOW'}
has_type[owner] := impl_here[_, owner, self_type],
  *type_relation{source_id: self_type, target_id: ty, target_kind @ 'NOW'}, target_kind != 'GenericParam'
# The impls whose items count as inside `outer`
impl_in[outer, owner] := around[outer], *type_user{target_id: outer, role: 'ImplSelf', owner_id: owner, depth @ 'NOW'}, depth == 0
impl_in[outer, owner] := impl_here[outer, owner, _], not has_type[owner]
leads_on[line] := file_of_line[line, _]
inside[outer, id] := contained[outer, id], not leads_on[id]
inside[outer, file] := contained[outer, line], file_of_line[line, file]
inside[outer, id] := impl_in[outer, owner], *syntax_edge{source_id: owner, target_id: id, relation_kind @ 'NOW'},
  relation_kind == "ImplAssociatedItem"

near[role, id] := parent[id], role = 'parent'
near[role, id] := parent[outer], inside[outer, id], not focus[id], role = 'sibling'
near[role, id] := focus[outer], inside[outer, id], role = 'child'

# These have no address, and a module can have hundreds. To look for one costs a read in each table of items
nameless[id] := near[_, id], *impl{id @ 'NOW'}
nameless[id] := near[_, id], *import{id @ 'NOW'}
wanted[id] := near[_, id], not nameless[id]
?[role, id, kind, name, path, file, owner] := near[role, id], address[id, kind, name, path, file, owner]
"#
);

/// `address[id, kind, name, path, file, owner]` of each `wanted[id]` that `item[id, kind, name]` names, after
/// [`ABOVE_WANTED_RULES`]. `owner` is its impl or trait.
const ADDRESS_RULES: &str = r#"
# For a module, its own path and file; otherwise those of the module around it
is_module[id] := climbed[id], *module{id @ 'NOW'}
module_of[id, module, owner] := wanted[id], is_module[id], module = id, owner = null
module_of[id, module, owner] := wanted[id], not is_module[id], outer_of[id, module], is_module[module], owner = null
module_of[id, module, owner] := wanted[id], outer_of[id, owner], not is_module[owner], outer_of[owner, module]
file_of[id, path] := climbed[id], *file_mod{owner_id: id, file_path: path @ 'NOW'}
in_file[id, path] := wanted[id], file_of[id, path]
in_file[id, path] := above[id, file], file_of[file, path]
address[id, kind, name, path, file, owner] := item[id, kind, name],
  module_of[id, module, owner], *module{id: module, path @ 'NOW'}, in_file[id, file]
"#;

/// `item[id, kind, name]`: the kind and name of each `wanted[id]`.
fn item_rules() -> String {
    let items = NodeType::primary_and_assoc_nodes().map(|kind| {
        let table = kind.relation_str();
        format!(
            "item[id, kind, name] := wanted[id], *{table}{{id, name @ 'NOW'}}, kind = '{table}'\n"
        )
    });
    items.concat()
}

/// How the impls and traits are shown that some addresses are of or in.
struct Labels {
    /// The name of a trait, or of the type of an impl.
    owners: BTreeMap<Uuid, String>,
    /// `Shape for Lamp`, or `Lamp` for an impl without a trait.
    impls: BTreeMap<Uuid, String>,
}

impl Labels {
    /// Of all rows at once: a query for each costs more than all else in an address. The rows are those of `address`.
    fn read<'a>(
        moment: Moment,
        rows: impl Iterator<Item = &'a [DataValue]>,
    ) -> Result<Self, DbError> {
        let mut ids = BTreeSet::new();
        for row in rows {
            let [id, kind, _, _, _, owner] = row else {
                unreachable!("an address has six columns")
            };
            if kind.get_str() == Some(NodeType::Impl.relation_str()) {
                ids.insert(to_uuid(id)?);
            }
            if *owner != DataValue::Null {
                ids.insert(to_uuid(owner)?);
            }
        }
        let mut labels = Self {
            owners: BTreeMap::new(),
            impls: BTreeMap::new(),
        };
        if ids.is_empty() {
            return Ok(labels);
        }
        let script = r#"
wanted[id] <- $ids
?[id, name, self_type, trait_type] := wanted[id], *trait{id, name @ 'NOW'}, self_type = null, trait_type = null
?[id, name, self_type, trait_type] := wanted[id], *impl{id, self_type, trait_type @ 'NOW'}, name = null
"#;
        let rows = moment.rows(script, Database::ids_param(&ids))?;
        let types = rows.iter().flat_map(|row| &row[2..]);
        let types = types.filter(|id| **id != DataValue::Null).map(to_uuid);
        let types = type_labels(moment, &types.collect::<Result<_, _>>()?)?;
        let label = |id: &DataValue| Ok::<_, DbError>(types[&to_uuid(id)?].clone());
        for row in &rows {
            let id = to_uuid(&row[0])?;
            if row[2] == DataValue::Null {
                labels.owners.insert(id, to_string(&row[1])?);
                continue;
            }
            let self_type = label(&row[2])?;
            let shown = match &row[3] {
                DataValue::Null => self_type.clone(),
                found => format!("{} for {self_type}", label(found)?),
            };
            labels.owners.insert(id, self_type);
            labels.impls.insert(id, shown);
        }
        Ok(labels)
    }
}

/// Reads the columns of `address`.
fn read_address(row: &[DataValue], labels: &Labels) -> Result<(Uuid, ItemAddress), DbError> {
    let [id, kind, name, path, file, owner] = row else {
        unreachable!("an address has six columns")
    };
    let id = to_uuid(id)?;
    let kind = to_string(kind)?;
    let kinds = NodeType::primary_and_assoc_nodes().into_iter();
    let mut kinds = kinds.chain([NodeType::Impl]);
    let kind = kinds
        .find(|known| known.relation_str() == kind)
        .expect("the query takes its kinds from this list");
    let mut module_path = to_string_list(path)?;
    if *owner != DataValue::Null {
        let label = labels.owners.get(&to_uuid(owner)?);
        module_path.push(label.ok_or(DbError::NotFound)?.clone());
    }
    let name = match kind {
        NodeType::Impl => labels.impls.get(&id).ok_or(DbError::NotFound)?.clone(),
        _ => to_string(name)?,
    };
    let address = ItemAddress {
        module_path,
        name,
        kind: kind.relation_str(),
        file_path: PathBuf::from(to_string(file)?),
    };
    Ok((id, address))
}

/// `Shape for Lamp`, or `Lamp` for an impl without a trait.
pub(crate) fn impl_label(moment: Moment, id: Uuid) -> Result<String, DbError> {
    let script = "?[self_type, trait_type] := id = $id, *impl{id, self_type, trait_type @ 'NOW'}";
    let rows = moment.rows(script, one_id(id))?;
    let [row] = rows.as_slice() else {
        return Err(DbError::NotFound);
    };
    let self_type = type_label(moment, to_uuid(&row[0])?)?;
    Ok(match &row[1] {
        DataValue::Null => self_type,
        found => format!("{} for {self_type}", type_label(moment, to_uuid(found)?)?),
    })
}

fn one_id(id: Uuid) -> BTreeMap<String, DataValue> {
    BTreeMap::from([("id".to_string(), DataValue::Uuid(UuidWrapper(id)))])
}

/// The addresses of these items at that time. Imports have none, and items that were not there have none.
pub(crate) fn addresses(
    moment: Moment,
    ids: &BTreeSet<Uuid>,
) -> Result<BTreeMap<Uuid, ItemAddress>, DbError> {
    if ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let script = [
        "wanted[id] <- $ids\n",
        &item_rules(),
        "item[id, kind, name] := wanted[id], *impl{id @ 'NOW'}, kind = 'impl', name = ''\n",
        ABOVE_WANTED_RULES,
        ADDRESS_RULES,
        "?[id, kind, name, path, file, owner] := address[id, kind, name, path, file, owner]\n",
        COMPUTE_ONCE,
    ]
    .concat();
    let rows = moment.rows(&script, Database::ids_param(ids))?;
    let labels = Labels::read(moment, rows.iter().map(Vec::as_slice))?;
    rows.iter().map(|row| read_address(row, &labels)).collect()
}

/// The neighbors of an item, given its id. Imports are left out: a lookup cannot name them.
pub fn neighbors(db: &Database, id: Uuid) -> Result<Neighbors, DbError> {
    let script = [
        &item_rules(),
        ABOVE_WANTED_RULES,
        ADDRESS_RULES,
        RULES,
        COMPUTE_ONCE,
    ]
    .concat();
    let params = one_id(id);
    let now = Moment::now(db);
    let rows = now.rows(&script, params)?;

    let mut found = Neighbors::default();
    let labels = Labels::read(now, rows.iter().map(|row| &row[1..]))?;
    for row in rows {
        let [role, address @ ..] = row.as_slice() else {
            unreachable!("the query has seven columns")
        };
        let (_, address) = read_address(address, &labels)?;
        match to_string(role)?.as_str() {
            "parent" => found.parents.push(address),
            "sibling" => found.siblings.push(address),
            _ => found.children.push(address),
        }
    }
    for list in [&mut found.parents, &mut found.siblings, &mut found.children] {
        list.sort();
    }
    Ok(found)
}
