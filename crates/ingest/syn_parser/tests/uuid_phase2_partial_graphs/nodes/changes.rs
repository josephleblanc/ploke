//! Every value of every row is changed in turn, and the row has to report exactly that one.
//!
//! A table comes here when the node of its kind has no `#[expected(todo = ..)]` left. Structs are in `structs.rs`.

use ploke_test_tables::tables::{ENUMS, UNIONS};

macro_rules! every_change_is_reported {
    ($($test:ident: $table:ident,)+) => {$(
        #[test]
        fn $test() {
            $table.assert_changes_are_reported();
        }
    )+};
}

every_change_is_reported! {
    a_change_of_any_value_of_an_enum_is_reported: ENUMS,
    a_change_of_any_value_of_a_union_is_reported: UNIONS,
}
