//! Every value of every row is changed in turn, and the row has to report exactly that one.
//!
//! Structs are in `structs.rs`, and what has no table in `macro_calls.rs`.

use ploke_test_tables::tables::{
    ASSOC_CONSTS, ASSOC_TYPES, CONSTS, ENUMS, FUNCTIONS, IMPLS, IMPORTS, MACROS, METHODS, MODULES,
    STATICS, TRAITS, TYPE_ALIASES, UNIONS,
};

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
    a_change_of_any_value_of_a_function_is_reported: FUNCTIONS,
    a_change_of_any_value_of_a_method_is_reported: METHODS,
    a_change_of_any_value_of_an_impl_is_reported: IMPLS,
    a_change_of_any_value_of_a_trait_is_reported: TRAITS,
    a_change_of_any_value_of_a_type_alias_is_reported: TYPE_ALIASES,
    a_change_of_any_value_of_a_const_is_reported: CONSTS,
    a_change_of_any_value_of_a_static_is_reported: STATICS,
    a_change_of_any_value_of_a_macro_is_reported: MACROS,
    a_change_of_any_value_of_an_import_is_reported: IMPORTS,
    a_change_of_any_value_of_a_module_is_reported: MODULES,
    a_change_of_any_value_of_an_associated_const_is_reported: ASSOC_CONSTS,
    a_change_of_any_value_of_an_associated_type_is_reported: ASSOC_TYPES,
}
