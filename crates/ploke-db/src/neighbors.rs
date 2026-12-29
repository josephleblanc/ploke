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
    multi_embedding::db_ext::{ABOVE_FILES_RULES, ABOVE_WANTED_RULES, READ_LINKS_ONCE},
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

/// A kind is compared after the row is found. Written into the row, as in `relation_kind: "Ordinary"`, it is part of what
/// Cozo looks up, and as it is not among the first columns of the key the whole table is read.
const RULES: &str = r#"
line[id] := id = $id, *syntax_edge{source_id: id, relation_kind: k @ 'NOW'}, k in ["ResolvesToDefinition", "CustomPath"]
focus[id] := line = $id, *syntax_edge{source_id: line, target_id: id, relation_kind: k @ 'NOW'}, k in ["ResolvesToDefinition", "CustomPath"]
focus[id] := id = $id, not line[id]
up_focus[from, outer] := focus[from], *syntax_edge_by_target{target_id: from, source_id: outer, relation_kind: k @ 'NOW'}, k in ["Contains", "ImplAssociatedItem", "TraitAssociatedItem"]
to_focus[line] := focus[from], *syntax_edge_by_target{target_id: from, source_id: line, relation_kind: k @ 'NOW'}, k in ["ResolvesToDefinition", "CustomPath"]

# The impl around an associated item, and its type, if that is an item here and not a generic parameter
own_impl[owner] := up_focus[from, owner], *impl{id: owner @ 'NOW'}
own_type[owner, ty] := own_impl[owner], *impl{id: owner, self_type @ 'NOW'},
  *type_relation{source_id: self_type, target_id: ty, relation_kind: link, target_kind @ 'NOW'},
  link == "Ordinary", target_kind != "GenericParam"
own_typed[owner] := own_type[owner, ty]

parent[id] := up_focus[from, id], not own_impl[id]
parent[id] := to_focus[line], *syntax_edge_by_target{target_id: line, source_id: id, relation_kind: k @ 'NOW'}, k == "Contains"
parent[id] := own_type[owner, id]
parent[id] := own_impl[owner], not own_typed[owner], *syntax_edge_by_target{target_id: owner, source_id: id, relation_kind: k @ 'NOW'}, k == "Contains"

around[id] := focus[id]
around[id] := parent[id]
contained[outer, id] := around[outer], *syntax_edge{source_id: outer, target_id: id, relation_kind @ 'NOW'},
  relation_kind in ["Contains", "TraitAssociatedItem"]
held_line[id] := contained[_, id], *syntax_edge{source_id: id, relation_kind: k @ 'NOW'}, k in ["ResolvesToDefinition", "CustomPath"]
inside[outer, id] := contained[outer, id], not held_line[id]
inside[outer, file] := contained[outer, line], *syntax_edge{source_id: line, target_id: file, relation_kind @ 'NOW'},
  relation_kind in ["ResolvesToDefinition", "CustomPath"]
# The impls of a type, wherever they are
inside[outer, id] := around[outer],
  *type_relation_by_target{target_id: outer, source_id: ty, relation_kind: kind @ 'NOW'}, kind == "Ordinary",
  *type_use_by_root{root_type_id: ty, owner_id: owner, role @ 'NOW'}, role == "ImplSelf",
  *syntax_edge{source_id: owner, target_id: id, relation_kind: link @ 'NOW'}, link == "ImplAssociatedItem"
# The impls in a module whose type is not an item here
held_impl[outer, owner] := contained[outer, owner], *impl{id: owner @ 'NOW'}
held_typed[owner] := held_impl[outer, owner], *impl{id: owner, self_type @ 'NOW'},
  *type_relation{source_id: self_type, relation_kind: link, target_kind @ 'NOW'},
  link == "Ordinary", target_kind != "GenericParam"
inside[outer, id] := held_impl[outer, owner], not held_typed[owner],
  *syntax_edge{source_id: owner, target_id: id, relation_kind: link @ 'NOW'}, link == "ImplAssociatedItem"

near[role, id] := parent[id], role = 'parent'
near[role, id] := parent[outer], inside[outer, id], not focus[id], role = 'sibling'
near[role, id] := focus[outer], inside[outer, id], role = 'child'

wanted[id] := near[role, id]
# For a module, its own path and file; otherwise those of the module around it
is_module[id] := wanted[id], *module{id @ 'NOW'}
is_module[id] := is_outer[id], *module{id @ 'NOW'}
module_of[id, module, owner] := wanted[id], is_module[id], module = id, owner = null
module_of[id, module, owner] := wanted[id], not is_module[id], outer_of[id, module], is_module[module], owner = null
module_of[id, module, owner] := wanted[id], outer_of[id, owner], not is_module[owner], outer_of[owner, module]
file_of[id, path] := wanted[id], *file_mod{owner_id: id, file_path: path @ 'NOW'}
file_of[id, path] := above[id, file], file_row[file, path, _, _]

?[role, id, kind, name, path, file, owner] := near[role, id], item[id, kind, name],
  module_of[id, module, owner], *module{id: module, path @ 'NOW'}, file_of[id, file]
"#;

/// The rows of a query for the item `$id`. `rules` ends with the query, and may use `item` for what is `wanted`.
fn rows(db: &Database, id: Uuid, rules: &str) -> Result<Vec<Vec<DataValue>>, DbError> {
    let items = NodeType::primary_and_assoc_nodes().map(|kind| {
        let table = kind.relation_str();
        format!(
            "item[id, kind, name] := wanted[id], *{table}{{id, name @ 'NOW'}}, kind = '{table}'\n"
        )
    });
    let script = items.concat() + ABOVE_WANTED_RULES + ABOVE_FILES_RULES + rules + READ_LINKS_ONCE;
    let params = BTreeMap::from([("id".to_string(), DataValue::Uuid(UuidWrapper(id)))]);
    let found = db
        .run_script(&script, params, ScriptMutability::Immutable)
        .map_err(|e| DbError::Cozo(e.to_string()))?;
    Ok(found.rows)
}

/// The neighbors of an item, given its id. Imports are left out: a lookup cannot name them.
pub fn neighbors(db: &Database, id: Uuid) -> Result<Neighbors, DbError> {
    let kinds = NodeType::primary_and_assoc_nodes();
    let mut found = Neighbors::default();
    let mut labels: BTreeMap<Uuid, String> = BTreeMap::new();
    for row in rows(db, id, RULES)? {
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

#[cfg(all(test, feature = "typed_type_graph"))]
mod tests {
    use std::path::Path;

    use super::*;

    /// The query of [`RULES`] as it was until 2026-12-29: it finds the type of every impl in the database.
    const FROM_ALL_IMPLS: &str = r#"
line_of[file, line] := *syntax_edge{source_id: line, target_id: file, relation_kind @ 'NOW'},
  relation_kind in ["ResolvesToDefinition", "CustomPath"]
is_line[line] := line_of[file, line]
focus[id] := line_of[id, line], line = $id
focus[id] := id = $id, not is_line[id]

is_item[id] := *struct{id @ 'NOW'}
is_item[id] := *enum{id @ 'NOW'}
is_item[id] := *union{id @ 'NOW'}
is_item[id] := *type_alias{id @ 'NOW'}
type_of[owner, ty] := *impl{id: owner, self_type @ 'NOW'},
  *type_relation{source_id: self_type, target_id: ty, relation_kind: "Ordinary" @ 'NOW'}, is_item[ty]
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
is_module[id] := *module{id @ 'NOW'}
module_of[id, module, owner] := wanted[id], is_module[id], module = id, owner = null
module_of[id, module, owner] := wanted[id], not is_module[id], outer_of[id, module], is_module[module], owner = null
module_of[id, module, owner] := wanted[id], outer_of[id, owner], not is_module[owner], outer_of[owner, module]
file_of[id, path] := wanted[id], *file_mod{owner_id: id, file_path: path @ 'NOW'}
file_of[id, path] := above[id, file], *file_mod{owner_id: file, file_path: path @ 'NOW'}

?[role, id, kind, name, path, file, owner] := near[role, id], item[id, kind, name],
  module_of[id, module, owner], *module{id: module, path @ 'NOW'}, file_of[id, file]
"#;

    /// Every place that an impl can have: beside its type, in another file, in a block; and types that are not items
    /// here: a type of `std`, a reference, a generic parameter.
    const FILES: [(&str, &str); 4] = [
        (
            "Cargo.toml",
            "[package]\nname = \"part\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "src/lib.rs",
            r#"
pub mod lamps;
#[path = "odd.rs"]
pub mod mounted;
pub mod inner { pub struct Deep; impl crate::lamps::Lamp { pub fn far(&self) {} } }
pub trait Shape { const SIDES: u8 = 0; type Unit; fn area(&self) -> u8 { 0 } }
impl<T: Clone> Shape for T { type Unit = T; fn area(&self) -> u8 { 1 } }
"#,
        ),
        (
            "src/lamps.rs",
            r#"
pub struct Lamp;
pub enum Torch { On, Off }
pub type Light = Lamp;
impl Lamp { pub fn glow(&self) {} pub const WATTS: u8 = 1; }
impl Light { pub fn shine(&self) {} }
impl PartialEq<Torch> for &Lamp { fn eq(&self, _: &Torch) -> bool { false } }
impl From<Torch> for String { fn from(_: Torch) -> Self { String::new() } }
const _: () = { impl Torch { pub fn flicker(&self) {} } };
"#,
        ),
        (
            "src/odd.rs",
            "pub struct Lamp;\nimpl Lamp { pub fn odd(&self) {} }\nimpl crate::lamps::Torch { pub fn odd(&self) {} }\n",
        ),
    ];

    fn stored(package: &Path) -> Database {
        let output = syn_parser::try_run_phases_and_merge(package);
        let mut output = output.expect("the package parses");
        let trees = output.extract_module_trees();
        let graph = output.extract_merged_graph().expect("a graph");
        let db = Database::init_with_schema().expect("a database");
        db.store_crate(graph, &trees).expect("stored");
        db
    }

    #[test]
    fn neighbors_are_those_found_from_all_impls() {
        let folder = tempfile::tempdir().expect("a folder");
        std::fs::create_dir(folder.path().join("src")).expect("made");
        for (name, text) in FILES {
            std::fs::write(folder.path().join(name), text).expect("written");
        }
        let db = stored(folder.path());
        let kinds = NodeType::primary_and_assoc_nodes();
        let kinds = kinds.map(|kind| format!("?[id] := *{}{{id @ 'NOW'}}\n", kind.relation_str()));
        let items = db.raw_query(&kinds.concat()).expect("items").rows;
        let mut roles = BTreeMap::new();
        for item in &items {
            let id = to_uuid(&item[0]).expect("an ID");
            let found = rows(&db, id, RULES).expect("found");
            assert_eq!(found, rows(&db, id, FROM_ALL_IMPLS).expect("found"));
            for row in found {
                *roles
                    .entry(to_string(&row[0]).expect("a role"))
                    .or_insert(0) += 1;
            }
        }
        assert_eq!(roles.len(), 3, "{roles:?}");
    }
}
