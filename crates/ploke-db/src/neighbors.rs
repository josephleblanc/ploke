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
contains[parent, child] := *syntax_edge{source_id: parent, target_id: child, relation_kind: "Contains" @ 'NOW'}
of_impl[owner, item] := *syntax_edge{source_id: owner, target_id: item, relation_kind: "ImplAssociatedItem" @ 'NOW'}
of_trait[owner, item] := *syntax_edge{source_id: owner, target_id: item, relation_kind: "TraitAssociatedItem" @ 'NOW'}
leads_to[line, file] := *syntax_edge{source_id: line, target_id: file, relation_kind: "ResolvesToDefinition" @ 'NOW'}
leads_to[line, file] := *syntax_edge{source_id: line, target_id: file, relation_kind: "CustomPath" @ 'NOW'}
is_line[line] := leads_to[line, file]

type_of[owner, ty] := *impl{id: owner, self_type @ 'NOW'},
  *type_relation{source_id: self_type, target_id: ty, relation_kind: "Ordinary" @ 'NOW'}, item[ty, kind, name]
has_type[owner] := type_of[owner, ty]

inside[parent, child] := contains[parent, child], not is_line[child]
inside[parent, child] := leads_to[line, child], contains[parent, line]
inside[parent, child] := of_trait[parent, child]
inside[parent, child] := of_impl[owner, child], type_of[owner, parent]
inside[parent, child] := of_impl[owner, child], not has_type[owner], contains[parent, owner]

module_of[id, module] := *module{id @ 'NOW'}, module = id
module_of[id, module] := contains[module, id], not is_module[id]
module_of[id, module] := of_trait[owner, id], contains[module, owner]
module_of[id, module] := of_impl[owner, id], contains[module, owner]
is_module[id] := *module{id @ 'NOW'}
file_of[module, file] := *file_mod{owner_id: module, file_path: file @ 'NOW'}
file_of[module, file] := contains[parent, module], is_module[module], file_of[parent, file]

owner_of[id, owner] := of_trait[owner, id]
owner_of[id, owner] := of_impl[owner, id]
owner_of[id, owner] := near[role, id], not of_trait[_, id], not of_impl[_, id], owner = null

focus[id] := id = $id, not is_line[id]
focus[id] := line = $id, leads_to[line, id]

near[role, id] := focus[from], inside[id, from], role = 'parent'
near[role, id] := focus[from], inside[parent, from], inside[parent, id], id != from, role = 'sibling'
near[role, id] := focus[from], inside[from, id], role = 'child'

?[role, id, kind, name, path, file, owner] := near[role, id], item[id, kind, name], owner_of[id, owner],
  module_of[id, module], *module{id: module, path @ 'NOW'}, file_of[module, file]
"#;

/// The neighbors of an item, given its id. Imports are left out: a lookup cannot name them.
pub fn neighbors(db: &Database, id: Uuid) -> Result<Neighbors, DbError> {
    let kinds = NodeType::primary_and_assoc_nodes();
    let items = kinds.map(|kind| {
        let table = kind.relation_str();
        format!("item[id, kind, name] := *{table}{{id, name @ 'NOW'}}, kind = '{table}'\n")
    });
    let script = items.concat() + RULES;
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
