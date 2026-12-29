//! Every type use role and every kind of containment is in a stored fixture. A new one does not compile until it is in
//! the list, and then the test fails until a fixture has it. The rest of the graph is covered by `variants.rs` in the
//! tests of `syn_parser`.

use ploke_db::{DbError, TypeContainmentKind, TypeUseRole};
use ploke_test_tables::variants;
use ploke_test_tables::variants::Seen;

use super::common::setup_typed_fixture_db;

variants!(Roles: TypeUseRole {
    FunctionReturn, FunctionParam, MethodReturn, MethodParam, FieldType, TypeAliasTarget, ImplSelf, ImplTrait, TraitSuper,
    AssociatedTypeBound, ConstType, StaticType, GenericBound, GenericParamBound, WherePredicateSubject,
    WherePredicateBound, WhereGenericParamBound, GenericParamDefault, ConstParamType,
});
variants!(Containments: TypeContainmentKind {
    Argument, ParenInput, ParenOutput, AssocType, AssocBound, Element, Referenced, Pointee, TraitBound, QualifiedSelf,
    QualifiedTrait, Inner, FunctionParam, FunctionReturn,
});

/// The texts in the first column of `script`, in the fixtures that the tests here use.
fn seen_in(script: &str) -> Result<Seen, DbError> {
    let mut seen = Seen::default();
    for fixture in [
        "fixture_nodes",
        "fixture_rare_items",
        "fixture_type_resolution_v2",
        "fixture_types",
    ] {
        let rows = setup_typed_fixture_db(fixture)?.raw_query(script)?.rows;
        for row in rows {
            seen.add(row[0].get_str().expect("a text"), fixture);
        }
    }
    Ok(seen)
}

#[test]
fn every_type_use_role_occurs() -> Result<(), DbError> {
    let seen = seen_in("?[role] := *type_use{role @ 'NOW'}")?;
    seen.assert_all(Roles::ALL, &[]);
    Ok(())
}

#[test]
fn every_containment_kind_occurs() -> Result<(), DbError> {
    let seen = seen_in("?[kind] := *type_contains{kind @ 'NOW'}")?;
    seen.assert_all(Containments::ALL, &[]);
    Ok(())
}
