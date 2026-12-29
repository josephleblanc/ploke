//! The items above, beside and below an item in the module tree.
//!
//! Two things are looked through, because a path does not name them:
//! - A `mod foo;` line and the file it leads to are one module.
//! - The items of an `impl` belong to its type, or to the module if the type is not an item here.

use std::{
    collections::{BTreeMap, btree_map::Entry},
    path::PathBuf,
};

use cozo::{DataValue, ScriptMutability, UuidWrapper};
use uuid::Uuid;

use crate::{
    Database, DbError, NodeType,
    database::{to_string, to_uuid},
    helpers::owner_label,
    multi_embedding::db_ext::{ABOVE_WANTED_RULES, READ_LINKS_ONCE},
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

const RULES: &str = r#"
# From the file of a module to the `mod foo;` lines that lead to it
line_of[file, line] := *syntax_edge{source_id: line, target_id: file, relation_kind @ 'NOW'},
  relation_kind in ["ResolvesToDefinition", "CustomPath"]
is_line[line] := line_of[file, line]
focus[id] := line_of[id, line], line = $id
focus[id] := id = $id, not is_line[id]

# The type of each impl, if it is an item here
type_target[owner, ty] := *impl{id: owner, self_type @ 'NOW'},
  *type_relation{source_id: self_type, target_id: ty, relation_kind: "Ordinary" @ 'NOW'}
type_of[owner, ty] := type_target[owner, ty], is_item[ty]
has_type[owner] := type_of[owner, ty]
is_impl[owner] := *impl{id: owner @ 'NOW'}

parent[id] := focus[from], outer_of[from, id], not is_impl[id]
parent[id] := focus[from], line_of[from, line], outer_of[line, id]
parent[id] := focus[from], outer_of[from, owner], type_of[owner, id]
parent[id] := focus[from], outer_of[from, owner], is_impl[owner], not has_type[owner], outer_of[owner, id]

around[id] := focus[id]
around[id] := parent[id]
contained[outer, id] := around[outer], *syntax_edge{source_id: outer, target_id: id, relation_kind @ 'NOW'},
  relation_kind in ["Contains", "TraitAssociatedItem"]
inside[outer, id] := contained[outer, id], not is_line[id]
inside[outer, file] := contained[outer, line], *syntax_edge{source_id: line, target_id: file, relation_kind @ 'NOW'},
  relation_kind in ["ResolvesToDefinition", "CustomPath"]
inside[outer, id] := around[outer], type_of[owner, outer],
  *syntax_edge{source_id: owner, target_id: id, relation_kind: "ImplAssociatedItem" @ 'NOW'}
inside[outer, id] := contained[outer, owner], is_impl[owner], not has_type[owner],
  *syntax_edge{source_id: owner, target_id: id, relation_kind: "ImplAssociatedItem" @ 'NOW'}

near[role, id] := parent[id], role = 'parent'
near[role, id] := parent[outer], inside[outer, id], not focus[id], role = 'sibling'
near[role, id] := focus[outer], inside[outer, id], role = 'child'

wanted[id] := near[role, id]
# For a module, its own path and file; otherwise those of the module around it
is_module[id] := *module{id @ 'NOW'}
module_of[id, module, owner] := wanted[id], is_module[id], module = id, owner = null
module_of[id, module, owner] := wanted[id], not is_module[id], outer_of[id, module], is_module[module], owner = null
module_of[id, module, owner] := wanted[id], outer_of[id, owner], not is_module[owner], outer_of[owner, module]
file_of[id, path] := wanted[id], *file_mod{owner_id: id, file_path: path @ 'NOW'}
file_of[id, path] := above[id, file], *file_mod{owner_id: file, file_path: path @ 'NOW'}

?[role, id, kind, name, path, file, owner] := near[role, id], item[id, kind, name],
  module_of[id, module, owner], *module{id: module, path @ 'NOW'}, file_of[id, file]
"#;

/// The neighbors of an item, given its id. Imports are left out: a lookup cannot name them.
pub fn neighbors(db: &Database, id: Uuid) -> Result<Neighbors, DbError> {
    let kinds = NodeType::primary_and_assoc_nodes();
    let items = kinds.map(|kind| {
        let table = kind.relation_str();
        format!(
            "item[id, kind, name] := wanted[id], *{table}{{id, name @ 'NOW'}}, kind = '{table}'\n\
             is_item[id] := type_target[owner, id], *{table}{{id @ 'NOW'}}\n"
        )
    });
    let script = items.concat() + ABOVE_WANTED_RULES + RULES + READ_LINKS_ONCE;
    let params = BTreeMap::from([("id".to_string(), DataValue::Uuid(UuidWrapper(id)))]);
    let rows = db
        .run_script(&script, params, ScriptMutability::Immutable)
        .map_err(|e| DbError::Cozo(e.to_string()))?
        .rows;

    let mut found = Neighbors::default();
    let mut labels: BTreeMap<Uuid, String> = BTreeMap::new();
    for row in rows {
        let [role, _, kind, name, path, file, owner] = row.as_slice() else {
            unreachable!("the query has seven columns")
        };
        let kind = to_string(kind)?;
        let kind = kinds
            .into_iter()
            .find(|known| known.relation_str() == kind)
            .expect("the query takes its kinds from this list");
        let segments = path.get_slice().unwrap_or(&[]).iter();
        let mut module_path = segments.map(to_string).collect::<Result<Vec<_>, _>>()?;
        if *owner != DataValue::Null {
            let owner = to_uuid(owner)?;
            let label = match labels.entry(owner) {
                Entry::Occupied(known) => known.into_mut(),
                Entry::Vacant(new) => new.insert(owner_label(db, owner)?),
            };
            module_path.push(label.clone());
        }
        let address = ItemAddress {
            module_path,
            name: to_string(name)?,
            kind: kind.relation_str(),
            file_path: PathBuf::from(to_string(file)?),
        };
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
