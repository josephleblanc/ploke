#[cfg(feature = "typed_type_graph")]
pub mod associated_items;
#[cfg(feature = "typed_type_graph")]
pub mod initializer_items;
pub mod mod_tree_construction;
pub mod module_files;
pub mod odd_files;

#[cfg(feature = "typed_type_graph")]
#[cfg(feature = "expand_macros")]
mod attributes;
mod body_captures;
#[cfg(feature = "typed_type_graph")]
#[cfg(feature = "body_uses")]
mod body_erased;
mod body_macros;
mod body_names;
mod body_sites;
mod body_types;
mod body_unwritten;
#[cfg(feature = "typed_type_graph")]
#[cfg(feature = "expand_macros")]
mod calls_in_types;
pub mod canon_resolver;
mod cfg_select;
#[cfg(feature = "body_uses")]
mod code_trees;
mod constant_arguments;
#[cfg(feature = "typed_type_graph")]
#[cfg(feature = "expand_macros")]
mod dependency_macros;
#[cfg(feature = "typed_type_graph")]
#[cfg(feature = "body_uses")]
mod derived_code;
#[cfg(feature = "typed_type_graph")]
#[cfg(feature = "expand_macros")]
mod derives;
#[cfg(feature = "typed_type_graph")]
pub mod every_variant;
pub mod extern_blocks;
#[cfg(feature = "typed_type_graph")]
#[cfg(feature = "body_uses")]
mod impls_in_code;
#[cfg(feature = "typed_type_graph")]
mod impls_in_generic_code;
#[cfg(feature = "typed_type_graph")]
pub mod impls_of_type;
mod items_in_code;
/// What others see of a function under an attribute macro that is known
mod known_attributes;
mod macro_calls;
#[cfg(feature = "typed_type_graph")]
#[cfg(feature = "expand_macros")]
mod macro_paths;
mod macro_scope;
#[cfg(feature = "typed_type_graph")]
#[cfg(feature = "expand_macros")]
mod made_links;
pub mod merge_changes;
mod methods_of_type;
#[cfg(feature = "typed_type_graph")]
#[cfg(feature = "body_uses")]
mod own_library;
mod own_macros;
#[cfg(feature = "typed_type_graph")]
#[cfg(feature = "body_uses")]
mod switched_off;
mod two_builds;

pub mod backlink_imports;
pub mod backlink_imports_spp;
pub mod backlink_imports_spp_cfg;

pub mod path_attribute;

mod dropped;
mod drops;
#[cfg(feature = "typed_type_graph")]
pub mod name_lookup;
mod operations;
pub mod prune_unlinked_imports;
mod shared_files;
#[cfg(feature = "typed_type_graph")]
pub mod stable_ids;
#[cfg(feature = "typed_type_graph")]
pub mod test_targets;
#[cfg(feature = "typed_type_graph")]
pub mod type_links;
#[cfg(feature = "typed_type_graph")]
#[cfg(feature = "expand_macros")]
mod type_meaning;
#[cfg(feature = "typed_type_graph")]
pub mod type_relations_v2;
#[cfg(not(feature = "typed_type_graph"))]
pub mod type_use_resolution;
pub mod unique_ids;
pub mod unread_items;
mod unresolved;

#[cfg(not(feature = "type_bearing_ids"))]
pub mod shortest_path;

#[cfg(not(feature = "type_bearing_ids"))]
pub mod edge_cases;
#[cfg(not(feature = "type_bearing_ids"))]
pub mod exports; // Add the new module for export tests
#[cfg(not(feature = "type_bearing_ids"))]
pub mod mod_tree;
