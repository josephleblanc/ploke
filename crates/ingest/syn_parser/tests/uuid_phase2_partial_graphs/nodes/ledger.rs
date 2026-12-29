//! Every item of the complete fixtures has a row in a table or a line in `MISSING`, see [`ploke_test_tables::ledger`].

use ploke_test_tables::init_log;
use ploke_test_tables::ledger::{problems, stray_lines};
use ploke_test_tables::tables::table_of;
use ploke_test_tables::variants::ItemKinds;

pub fn assert_complete(fixture: &str) {
    let problems = problems(fixture);
    let count = problems.len();
    assert!(
        problems.is_empty(),
        "\n{}\n{count} problems\n",
        problems.join("\n")
    );
}

#[test]
fn every_item_of_fixture_nodes_has_an_entry() {
    assert_complete("fixture_nodes");
}

#[test]
fn every_item_of_fixture_types_has_an_entry() {
    assert_complete("fixture_types");
}

#[test]
fn every_module_of_file_dir_detection_has_an_entry() {
    assert_complete("file_dir_detection");
}

/// The three tests above would not notice such a line.
#[test]
fn every_missing_item_is_in_a_complete_fixture() {
    assert_eq!(stray_lines(), Vec::<String>::new());
}

/// Also the rows that have no test of their own.
#[test]
fn every_row_is_as_expected() {
    init_log();
    let tables = ItemKinds::VALUES
        .iter()
        .filter_map(|kind| table_of(*kind).ok());
    let failures: Vec<_> = tables.flat_map(|table| table.failures()).collect();
    assert!(failures.is_empty(), "{}", failures.concat());
}
