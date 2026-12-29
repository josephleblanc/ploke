//! What the tests of the ingestion crates share: the parsed fixtures, and tables of the nodes that are expected in
//! them.
//!
//! A row says which node it is about ([`ParanoidArgs`], [`assoc_args::AssocParanoidArgs`]) and has every value of
//! that node, written by hand from the source. The ID of the node is made again from its parts, and the node is
//! looked up with it. [`table`] does the comparison, [`ledger`] finds items without a row, and [`variants`] finds
//! variants of enums that no fixture has. [`relations`] makes the relations of a file from its
//! nodes, and [`graphs`] compares whole graphs.
//!
//! Use this crate from `tests/` in `syn_parser`. Its unit tests in `src/` would see two copies of `syn_parser`.
//!
//! To fill a table, work in one file of `tables/`: write the row, and delete the line of the item from `MISSING`.
//! Where the parser is wrong, the row has the right value, and [`table::Row::known_fault`] the wrong one.

pub mod args;
pub mod assoc_args;
pub mod corrupt;
pub mod fixtures;
pub mod graphs;
pub mod ledger;
pub mod names;
pub mod relations;
pub mod table;
pub mod tables;
pub mod variants;

pub use args::{LOG_PARANOID_CHECK, ParanoidArgs, TestInfo};
pub use assoc_args::{AssocOwner, AssocParanoidArgs};
pub use fixtures::{FixtureFile, PerFixture, merged_fixture, parsed_fixture};

/// Shows the log of a test that fails, as `RUST_LOG` asks for it.
pub fn init_log() {
    let _ = env_logger::builder()
        .is_test(true)
        .format_timestamp(None)
        .try_init();
}

/// The test of one row, under a name of its own: `paranoid_test_fields_and_values!(name_of_test, "key", STRUCTS);`.
///
/// `every_row_is_as_expected` in the tests of `syn_parser` already checks all rows of all tables. A failure lists every
/// difference with file and line. If no node has the ID, it lists the nodes that have the same values.
#[macro_export]
macro_rules! paranoid_test_fields_and_values {
    ($test_name:ident, $key:expr, $table:ident $(,)?) => {
        #[test]
        fn $test_name() {
            $table.check($key);
        }
    };
}
