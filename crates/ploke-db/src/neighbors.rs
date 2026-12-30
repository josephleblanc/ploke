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

wanted[id] := near[role, id]
# For a module, its own path and file; otherwise those of the module around it
is_module[id] := climbed[id], *module{id @ 'NOW'}
module_of[id, module, owner] := wanted[id], is_module[id], module = id, owner = null
module_of[id, module, owner] := wanted[id], not is_module[id], outer_of[id, module], is_module[module], owner = null
module_of[id, module, owner] := wanted[id], outer_of[id, owner], not is_module[owner], outer_of[owner, module]
file_of[id, path] := climbed[id], *file_mod{owner_id: id, file_path: path @ 'NOW'}

?[role, id, kind, name, path, file, owner] := near[role, id], item[id, kind, name],
  module_of[id, module, owner], *module{id: module, path @ 'NOW'}, in_file[id, file]
in_file[id, path] := wanted[id], file_of[id, path]
in_file[id, path] := above[id, file], file_of[file, path]
"#
);

/// The neighbors of an item, given its id. Imports are left out: a lookup cannot name them.
pub fn neighbors(db: &Database, id: Uuid) -> Result<Neighbors, DbError> {
    let kinds = NodeType::primary_and_assoc_nodes();
    let items = kinds.map(|kind| {
        let table = kind.relation_str();
        format!(
            "item[id, kind, name] := wanted[id], *{table}{{id, name @ 'NOW'}}, kind = '{table}'\n"
        )
    });
    let script = items.concat() + ABOVE_WANTED_RULES + RULES + COMPUTE_ONCE;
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
