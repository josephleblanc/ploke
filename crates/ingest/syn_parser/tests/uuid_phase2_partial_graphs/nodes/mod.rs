//! Rows for the nodes of the fixtures: what the parser has to read from each item, written by hand from the source.
//!
//! What a row does not compare is said on the field of the node, with `#[expected(skip = "..")]`. Still open:
//! - `exports_count` and `items_count` of modules are counts, `return_type_is_some` and `body_is_some` say only whether there is one.
//! - IDs of fields, variants and generic parameters are not made again.
//! - `type_id_check` of consts, statics and aliases only asks for a synthetic ID, and the parser makes no other.

// -- Files that have been updated for the new typed id system are here:
pub mod consts;
pub mod enums;
pub mod fixture_items;
pub mod functions;
pub mod impls;
pub mod imports;
pub mod lamps;
pub mod macro_defs;
pub mod modules;
pub mod statics;
pub mod structs;
pub mod traits;
pub mod type_alias;
pub mod unions;

// -- Files that have yet to be updated are gated behind the cfgs below:
#[cfg(not(feature = "type_bearing_ids"))]
mod macros;
// Add other node types here later:
//   const_alias
