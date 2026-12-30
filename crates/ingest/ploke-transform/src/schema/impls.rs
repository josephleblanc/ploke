//! The impls of a type, as rules for queries.
//!
//! An impl that is written for an alias is one of the type behind it. rustc looks through aliases before it files an impl
//! (`inherent_impls.rs`, `check_item`), and through all of them, also those in other packages.
//!
//! Nothing is stored for this, since the rows of `type_user` and `outside_user` lead there in a few steps. What these rules
//! do not follow is an alias of its own parameter, `type Same<T> = T`: of 189,225 impls in 892 packages only two are for one,
//! and both are for all types (`impl<T> Trait for Same<T>`), so they belong to none.

/// `impl_of[ty, id]`: the impls of each `typed[ty]`, a type or an alias. For an alias these are the ones that are written
/// for it or for an alias of it.
///
/// The query must define `typed`, and `from_crate[crate]`: the packages whose impls count for a type of another one. With
/// [`SAME_PACKAGE`] these are none, and only the impls in the package of the type are found.
/// It must end with `:disable_magic_rewrite true`.
pub const IMPLS_OF_TYPES: &str = r#"
same_type[ty, ty] := typed[ty]
same_type[ty, alias] := names_type[ty, name], *type_user{ target_id: name, role: 'TypeAliasTarget', owner_id: alias, depth @ 'NOW' }, depth == 0
# In `type_user`, a name that leads to another package has its own ID
names_type[ty, item] := same_type[ty, item]
names_type[ty, name] := same_type[ty, item], from_crate[crate_id], *outside_user{ crate_id, target_id: item, source_id: name @ 'NOW' }
impl_of[ty, id] := names_type[ty, name], *type_user{ target_id: name, role: 'ImplSelf', owner_id: id, depth @ 'NOW' }, depth == 0
"#;

/// The `from_crate` for [`IMPLS_OF_TYPES`] that leaves out the impls in other packages.
pub const SAME_PACKAGE: &str = "from_crate[crate_id] <- []\n";

/// `type_of_impl[id, ty]`: the way back, from each `headed[id]` to its type or, if that is no item, to the last alias
/// before it. Of a type in another package it says nothing.
pub const TYPES_OF_IMPLS: &str = r#"
header[id, name] := headed[id], *impl{ id, self_type: name @ 'NOW' }
header[id, name] := header_item[id, alias], *type_alias{ id: alias, ty_id: name @ 'NOW' }
header_item[id, item] := header[id, name], *type_relation{ source_id: name, target_id: item, target_kind @ 'NOW' },
    target_kind != 'GenericParam'
goes_on[id, alias] := header_item[id, alias], *type_alias{ id: alias, ty_id: name @ 'NOW' },
    *type_relation{ source_id: name, target_kind @ 'NOW' }, target_kind != 'GenericParam'
type_of_impl[id, ty] := header_item[id, ty], not goes_on[id, ty]
"#;
