//! What packages have to do with each other.
//!
//! `dependency`, `crate_feature`, `exported_name`, `exported_more`, `outside_name` and `outside_user` are made from one
//! package alone. The links between packages, `outside_link`, `outside_source` and `outside_gap`, follow from them: see
//! `transform/replace_crate/link.rs`.

use super::*;
use crate::define_schema;

// A line in the dependency tables of a manifest. A dependency for tests only has the kind "Dev".
define_schema!(DependencySchema {
    "dependency" keyed_by [name, kind],
    // The crate that depends on the other.
    owner_id: "Uuid",
    // In the source: `md5`, the name of the library, or the new name if the manifest gives one.
    name: "String",
    kind: "String",
    // In its own manifest: `md-5`.
    package: "String",
    // The namespace of the crate, if it is stored.
    package_id: "Uuid",
    requirement: "String?",
    // The version in `Cargo.lock`.
    locked: "String?",
    // "Path", "Git" or "Registry"
    source: "String",
    // Where its source is on this machine. Null if it is not there.
    folder: "String?",
    is_optional: "Bool",
    // The features that are asked for.
    features: "[String]",
});

// The features that a crate has. What one that is off would bring is not in the graph. Cargo builds a package with all
// features that others ask for, ploke reads it with its default ones.
define_schema!(CrateFeatureSchema {
    "crate_feature" keyed_by [name],
    owner_id: "Uuid",
    name: "String",
    is_on: "Bool",
});

// The names of a library that other packages can use: those that are `pub` all the way from the root. One row is the
// library itself, in the place of a module it has the namespace of the crate.
define_schema!(ExportedNameSchema {
    "exported_name" keyed_by [name, position],
    owner_id: "Uuid",
    name: "String",
    position: "Int",
    // "Type", "Value", "Macro", or "Any" for `pub use other::Name`.
    space: "String",
    item_id: "Uuid?",
    // The table that has the item.
    item_table: "String?",
    // Where `pub use other::Name` leads.
    outside: "[String]?",
});

// What can give a module names that `exported_name` does not have: `pub use other::*`, or, without a path, a macro call
// that is not expanded.
define_schema!(ExportedMoreSchema {
    "exported_more" keyed_by [position],
    owner_id: "Uuid",
    position: "Int",
    outside: "[String]?",
});

// A path that leads to a dependency, written in full: `Error` below `use serde::de::Error` is `serde::de::Error`. There
// are several only if more than one glob import can give the name.
define_schema!(OutsideNameSchema {
    "outside_name" keyed_by [position],
    // An import, or a type or trait in the place where it is written.
    source_id: "Uuid",
    position: "Int",
    // "Import", "Ordinary" or "Trait"
    kind: "String",
    path: "[String]",
});

// From an import or type to the item of another package. An import can bring several, such as a trait and its derive.
define_schema!(OutsideLinkSchema {
    "outside_link",
    source_id: "Uuid",
    target_id: "Uuid",
    source_kind: "String",
    // The table that has the target.
    target_table: "String",
});

// Why a source in `outside_name` has no row in `outside_link`.
define_schema!(OutsideGapSchema {
    "outside_gap",
    source_id: "Uuid",
    cause: "String",
    // The package or path where it ended.
    detail: "String?",
    // The item where it ended.
    reached_id: "Uuid?",
});

// The uses of the types in `outside_name`, as `type_user` has those of the items of the crate. The item itself may change
// with the other package, so the type that is written stands in its place.
define_schema!(OutsideUserSchema {
    "outside_user" keyed_by [role],
    source_id: "Uuid",
    role: "String",
    owner_id: "Uuid",
    depth: "Int",
    through: "Bool",
});

// The way back of `outside_link` for types. It starts with the crate that has the type, so that the rows of a crate are
// together; a search asks for the item in each crate.
define_schema!(OutsideSourceSchema {
    "outside_source" keyed_by [crate_id],
    crate_id: "Uuid",
    target_id: "Uuid",
    source_id: "Uuid",
    // "Ordinary" or "Trait"
    kind: "String",
});

pub(crate) fn create_package_tables(db: &Db<MemStorage>) -> Result<(), TransformError> {
    DependencySchema::create_and_insert_schema(db)?;
    CrateFeatureSchema::create_and_insert_schema(db)?;
    ExportedNameSchema::create_and_insert_schema(db)?;
    ExportedMoreSchema::create_and_insert_schema(db)?;
    OutsideNameSchema::create_and_insert_schema(db)?;
    OutsideLinkSchema::create_and_insert_schema(db)?;
    OutsideGapSchema::create_and_insert_schema(db)?;
    OutsideUserSchema::create_and_insert_schema(db)?;
    OutsideSourceSchema::create_and_insert_schema(db)
}
