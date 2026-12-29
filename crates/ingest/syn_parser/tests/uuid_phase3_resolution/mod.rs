#[cfg(feature = "typed_type_graph")]
pub mod associated_items;
#[cfg(feature = "typed_type_graph")]
pub mod initializer_items;
#[cfg(feature = "typed_type_graph")]
pub mod editions;
#[cfg(feature = "typed_type_graph")]
pub mod merging;
pub mod mod_tree_construction;
pub mod module_files;

pub mod canon_resolver;
pub mod extern_blocks;

pub mod macro_scope;

pub mod backlink_imports;
pub mod backlink_imports_spp;
pub mod backlink_imports_spp_cfg;

pub mod path_attribute;

#[cfg(feature = "typed_type_graph")]
pub mod name_lookup;
pub mod prune_unlinked_imports;
#[cfg(feature = "typed_type_graph")]
pub mod stable_ids;
#[cfg(feature = "typed_type_graph")]
pub mod test_targets;
#[cfg(feature = "typed_type_graph")]
pub mod type_meaning;
#[cfg(feature = "typed_type_graph")]
pub mod type_relations_v2;
#[cfg(not(feature = "typed_type_graph"))]
pub mod type_use_resolution;
pub mod unique_ids;
pub mod unread_items;
pub mod unresolved;

#[cfg(not(feature = "type_bearing_ids"))]
pub mod shortest_path;

#[cfg(not(feature = "type_bearing_ids"))]
pub mod edge_cases;
#[cfg(not(feature = "type_bearing_ids"))]
pub mod exports; // Add the new module for export tests
#[cfg(not(feature = "type_bearing_ids"))]
pub mod mod_tree;
