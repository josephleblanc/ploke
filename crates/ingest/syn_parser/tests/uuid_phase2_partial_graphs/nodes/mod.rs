//! Tests of the nodes that one file gives, before files are merged.
//!
//! The expected values are in the tables of `ploke-test-tables`, one file for each kind of node. `ledger.rs` finds
//! items without a row, `changes.rs` shows that a row notices every wrong value, and `macro_calls.rs` has what is no
//! node and so has no table. The other files name single rows, and say what a node leaves out.
//!
//! Types are not compared here: `uuid_phase3_resolution/type_relations_v2.rs` checks what is in each place for a type.

// -- Files that have been updated for the new typed id system are here:
mod consts;
mod enums;
mod functions;
mod imports;
mod modules;
mod statics;
mod structs;
mod traits;
// With the feature, `src/parser/visitor/item_types.rs` checks the types of aliases and unions.
#[cfg(not(feature = "typed_type_graph"))]
mod type_alias;
#[cfg(not(feature = "typed_type_graph"))]
mod unions;

// -- Files that have yet to be updated are gated behind the cfgs below:
#[cfg(not(feature = "type_bearing_ids"))]
mod impls;
#[cfg(not(feature = "type_bearing_ids"))]
mod macros;
// Add other node types here later:
//   const_alias

mod changes;
mod hashes;
mod ledger;
mod macro_calls;

/// A mark `checked_by` on a field of a node promises that another test checks the value. This names that test, or the
/// function that all of its cases go through. A new kind of mark does not compile without an answer here.
#[cfg(feature = "typed_type_graph")]
#[test]
fn the_checks_behind_the_marks_exist() {
    use crate::common::{
        AssocParanoidArgs, ParanoidArgs, type_relation_resolution::TypeRelationView,
    };
    use syn_parser::parser::expect::CheckedBy;

    fn check(mark: CheckedBy) {
        match mark {
            CheckedBy::IdRegenerated => {
                let _ = ParanoidArgs::generate_pid;
                let _ = AssocParanoidArgs::generate_id;
            }
            CheckedBy::TypeSlots => {
                let _ = TypeRelationView::assert_once;
            }
            CheckedBy::OwnRow => {
                let _ = ledger::assert_complete;
                modules::the_imports_of_a_module_are_those_of_the_graph();
            }
            CheckedBy::NeverFilled => modules::no_module_has_exports(),
        }
    }
    check(CheckedBy::IdRegenerated);
    check(CheckedBy::TypeSlots);
    check(CheckedBy::OwnRow);
    check(CheckedBy::NeverFilled);
}
