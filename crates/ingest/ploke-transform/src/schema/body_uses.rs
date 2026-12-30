//! What the code of functions, methods, consts and statics names. These tables exist only with the feature `body_uses`.
//!
//! `body` has one row for each item that can have code, with all that is known of it: what it leads to and what is missing
//! are in the same row, so neither can be read without the other. An item without a row was never looked at.

use super::edges::stored_names;
use super::*;
use crate::define_schema;
use serde::{Deserialize, Serialize};

define_schema!(BodySchema {
    "body",
    // The function, method, const or static whose code it is.
    owner_id: "Uuid",
    owner_kind: "String",
    // What it names in this package: the kind of use, how the item is meant (`Meant`), the item, and where the names start
    // and end, in bytes from the start of the owner.
    links: "[(String, String, Uuid, [[Int; 2]])]",
    // The same for what is in other packages, by its full path as in `outside_name`. `body_outside` says where it is.
    outside: "[(String, String, [String], [[Int; 2]])]",
    // Where more can be meant than that: the kind of use, the cause (`GapCause`), more about it, the path as it is written,
    // and the places.
    gaps: "[(String, String, String?, String, [[Int; 2]])]",
});

// The way back from the links in `body`.
define_schema!(BodyUserSchema {
    "body_user",
    target_id: "Uuid",
    owner_id: "Uuid",
    owner_kind: "String",
});

// Where the paths in `body.outside` lead. Made when packages are linked. Each path that does not start with a name in
// `STANDARD_LIBRARY` is in one of the four lists, by its position in `body.outside`. One that is in none was never looked up.

define_schema!(BodyOutsideSchema {
    "body_outside",
    owner_id: "Uuid",
    links: "[(Int, Uuid)]",
    // Full paths into the standard library, for `pub use std::process` in the other package. Several of one position are
    // alternatives, from several glob imports.
    in_std: "[(Int, [String])]",

    // The cause as in `outside_gap`, and more about it.
    gaps: "[(Int, String, String?)]",
    // `OneOf` paths that lead nowhere, where another meaning of the same names is there and so the right one.
    unmeant: "[Int]",

});

// The way back from the links in `body_outside`. The crate that has the owner comes first, as in `outside_user`.
define_schema!(BodyOutsideUserSchema {
    "body_outside_user" keyed_by [crate_id],
    crate_id: "Uuid",
    target_id: "Uuid",
    owner_id: "Uuid",
    owner_kind: "String",
});

// The `pub` items of the types and traits in `exported_name`: what `Lamp::name` can mean in other packages. There are
// several of a name if impls for different arguments have it.
define_schema!(ExportedMemberSchema {
    "exported_member" keyed_by [name, position],
    // The struct, enum, union or trait, or an alias that leads to it.
    owner_id: "Uuid",
    name: "String",
    position: "Int",
    item_id: "Uuid",
    // The table that has the item.
    item_table: "String",
});

/// The packages of the standard library.
pub const STANDARD_LIBRARY: [&str; 3] = ["std", "core", "alloc"];

stored_names! {
    /// How an item is meant that code names.
    Meant {
        /// This one. If a use has several, each of them can run.
        One,
        /// One of those that this use has.
        OneOf,
        /// The item of a trait, or that of any impl of it.
        AnyImpl,
    }
}

stored_names! {
    /// Why code can lead to more than what is known. The names are stored.
    GapCause {
        /// A call of what a value holds, such as `run()` for a parameter `run`.
        OfValue,
        /// `x.glow()`, or `<fn()>::new`.
        NeedsTypes,
        /// A macro call in code is not expanded.
        MacroCall,
        /// A macro call in the same block can make an item of this name.
        MaybeMade,
        /// Something about an item or generic parameter in the code itself.
        InBody,
        /// The type or trait has no such item, which rustc would refuse.
        NoSuchItem,
        /// Which impl answers depends on something that is not known, as the text says.
        Doubt,
        /// A name without a link, with the cause that types and imports have.
        Name,
        /// A function in an `extern` block, which is not written in Rust.
        Foreign,
        /// The code that the compiler makes for a derive of `std`.
        Derived,
        /// The code that the derive of another package makes.
        PackageDerive,
        /// None of the code can be read.
        Unread,
        /// This part of the code cannot be read.
        UnreadPart,
        /// An attribute in the code that can change it.
        Attribute,
    }
}

/// The kind of a gap that is about the code itself and not about a name in it.
pub const CODE_ITSELF: &str = "Code";

/// The tables with the items that a name in code can lead to, each with its name in `BodyTargetId::kind_str`.
pub const TARGET_TABLES: [(&str, &str); 11] = [
    (FunctionNodeSchema::SCHEMA.relation, "Function"),
    (MethodNodeSchema::SCHEMA.relation, "Method"),
    (ConstNodeSchema::SCHEMA.relation, "Const"),
    (AssocConstNodeSchema::SCHEMA.relation, "AssocConst"),
    (StaticNodeSchema::SCHEMA.relation, "Static"),
    (StructNodeSchema::SCHEMA.relation, "Struct"),
    (UnionNodeSchema::SCHEMA.relation, "Union"),
    (VariantNodeSchema::SCHEMA.relation, "Variant"),
    (EnumNodeSchema::SCHEMA.relation, "Enum"),
    (TraitNodeSchema::SCHEMA.relation, "Trait"),
    (TypeAliasNodeSchema::SCHEMA.relation, "TypeAlias"),
];

pub(super) fn create_body_tables(db: &Db<MemStorage>) -> Result<(), TransformError> {
    BodySchema::create_and_insert_schema(db)?;
    BodyUserSchema::create_and_insert_schema(db)?;
    BodyOutsideSchema::create_and_insert_schema(db)?;
    BodyOutsideUserSchema::create_and_insert_schema(db)?;

    ExportedMemberSchema::create_and_insert_schema(db)
}
