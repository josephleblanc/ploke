//! What packages have to do with each other.
//!
//! `dependency`, `crate_feature`, `exported_name`, `exported_more` and `outside_name` are made from one package alone. The links between
//! packages, `outside_link`, `outside_user` and `outside_gap`, follow from them, and `open_name_at` and `open_total`: see `transform/replace_crate/link.rs`.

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

// The features that a crate has. A member is read with those that `cargo build --workspace` gives it, its tests with those of
// `cargo test --workspace`. What a feature brings that is off in both is not in the graph. The build can still have it if
// `in_build` is not false: the library also runs while others are compiled, with other features, or a package is not on
// this machine.
define_schema!(CrateFeatureSchema {
    "crate_feature" keyed_by [name],
    owner_id: "Uuid",
    // An optional dependency is one too. It has a row only if `in_build` is not false.
    name: "String",
    // Whether the crate was read with it.
    is_on: "Bool",
    // Whether its tests were read with it.
    in_tests: "Bool",
    // Whether `cargo build --workspace` or `cargo test --workspace` turns it on. Null if that is not known, since a
    // package is not on this machine.
    in_build: "Bool?",
});

// The names of a library that other packages can use: those that are `pub` all the way from the root. One row is the
// library itself, in the place of a module it has the namespace of the crate. A row without an item and without `outside`
// is a name that others do not see. It is there only in a module with `pub use other::*`, which does not bring what `other`
// has by this name.
define_schema!(ExportedNameSchema {
    "exported_name" keyed_by [name, position],
    owner_id: "Uuid",
    name: "String",
    position: "Int",
    // "Type", "Value", "Macro", or "Any" for `pub use other::Name`. "Hidden" for `use other::Name`, which others do not
    // see: it hides the name in each namespace in which that is something. Without `outside`, it is not known where.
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
// are several only if a glob import can give the name, or its first word. The path as written is the first one.
define_schema!(OutsideNameSchema {
    "outside_name" keyed_by [position],
    // An import, or a type or trait in the place where it is written.
    source_id: "Uuid",
    position: "Int",
    // "Import", "Ordinary" or "Trait"
    kind: "String",
    path: "[String]",
});

// A name that stays in its package and has no link, where that is not explained: it is no type of the language, of `std` or of
// another package. The crate comes first, as in `used_macro`.
define_schema!(OpenNameSchema {
    "open_name" keyed_by [namespace, source_id],
    namespace: "Uuid",
    // As in `outside_name`.
    source_id: "Uuid",
    kind: "String",
    // "MaybeFromMacro", "MaybeFromGlob", "Ambiguous", "NotFound" or "Missed"
    cause: "String",
    // As written.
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

// The way back from an item to the imports and types of other packages that lead to it: `outside_link`, and what
// `outside_gap` reached, such as the enum for `use other::Color::Red`. The users of a type are in `type_user`, under the ID
// of the type. The crate that has the import or type comes first, so that its rows are replaced and copied with it; a lookup
// asks for the item in each crate.
define_schema!(OutsideUserSchema {
    "outside_user" keyed_by [crate_id],
    crate_id: "Uuid",
    target_id: "Uuid",
    source_id: "Uuid",
});

/// The causes in `outside_gap` with which a name can still lead to an item that is stored. In `open_name` every cause is one.
pub const OPEN_CAUSES: [&str; 6] = [
    "NotStored",
    "MaybeFromGlob",
    "MaybeFromFeature",
    "MaybeFromMacro",
    "MaybeHidden",
    "Ambiguous",
];

// Where to find the names of `open_name`, and those in `outside_gap` with one of `OPEN_CAUSES`: by the last name of the path,
// and for an import also by the one before it, since that can be the enum of a variant.
define_schema!(OpenNameAtSchema {
    "open_name_at" keyed_by [crate_id, name, source_id],
    crate_id: "Uuid",
    name: "String",
    source_id: "Uuid",
});

// How many such names a crate has. A source with several paths counts once for each package that they start with.
define_schema!(OpenTotalSchema {
    "open_total" keyed_by [crate_id, package, cause, detail],
    crate_id: "Uuid",
    // The name that the path starts with, or empty for a name of `open_name`.
    package: "String",
    cause: "String",
    // The package in `outside_gap` that is not loaded, and empty for other causes.
    detail: "String",
    count: "Int",
});

pub(crate) fn create_package_tables(db: &Db<MemStorage>) -> Result<(), TransformError> {
    DependencySchema::create_and_insert_schema(db)?;
    CrateFeatureSchema::create_and_insert_schema(db)?;
    ExportedNameSchema::create_and_insert_schema(db)?;
    ExportedMoreSchema::create_and_insert_schema(db)?;
    OpenNameSchema::create_and_insert_schema(db)?;
    OutsideNameSchema::create_and_insert_schema(db)?;
    OutsideLinkSchema::create_and_insert_schema(db)?;
    OutsideUserSchema::create_and_insert_schema(db)?;
    OpenNameAtSchema::create_and_insert_schema(db)?;
    OpenTotalSchema::create_and_insert_schema(db)?;
    OutsideGapSchema::create_and_insert_schema(db)
}
