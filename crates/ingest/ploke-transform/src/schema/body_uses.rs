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
    // As `links`, for items of other members of the workspace that were found by types: `glow` in `make().glow()`, where
    // `make` is of the other member. A path leads here only by a type: `Error::from` with the argument known. See `typed_with`.
    in_members: "[(String, String, Uuid, [[Int; 2]])]",
    // Where more can be meant than that: the kind of use, the cause (`GapCause`), more about it, the path as it is written,
    // and the places.
    gaps: "[(String, String, String?, String, [[Int; 2]])]",
});

// What the code of other packages can see of a package: the fingerprint of all its rows but those about its own code.
define_schema!(SignaturesSchema {
    "signatures" keyed_by [namespace],
    namespace: "Uuid",
    signatures_hash: "Uuid",
});

// The packages whose signatures say what types are in the code of `namespace`, with their `signatures_hash` at that time. If one of
// them has others by now or is gone, no answer that comes from a type is known until the package is read again: a method
// that returns another type leads to another method. Only `code_uses` in `ploke-db` reads `body`, and does that.
define_schema!(TypedWithSchema {
    "typed_with" keyed_by [namespace, package_id],
    namespace: "Uuid",
    package_id: "Uuid",
    // Nil if they were not known when the package was stored. No package has that.
    signatures_hash: "Uuid",
});

// The way back from the links in `body`.
define_schema!(BodyUserSchema {
    "body_user",
    target_id: "Uuid",
    owner_id: "Uuid",
    owner_kind: "String",
});

// Where the paths in `body.outside` lead. Made when packages are linked. Each path but those of `is_of_std` is in one of the
// four lists, by its position in `body.outside`. One that is in none was never looked up.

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
    // Also those into a built-in type, where a glob import brings in what comes before it.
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

// Where to find the gaps of code by a name: those of `body` and `body_outside` with which the name can still mean an item. Each
// name of a path has a row, since `Mode::Off` can use `Mode` too. The name of a method that is called on a value starts with
// `METHOD_CALL`. The crate that has the code comes first, as in `open_name_at`.
define_schema!(OpenCodeAtSchema {
    "open_code_at" keyed_by [crate_id, name, owner_id],
    crate_id: "Uuid",
    name: "String",
    owner_id: "Uuid",
});

// The code of how many items has a gap that can lead to an item of any name. An item counts once for each package that its
// paths start with.
define_schema!(OpenCodeTotalSchema {
    "open_code_total" keyed_by [crate_id, package, cause, detail],
    crate_id: "Uuid",
    // The name that the path starts with, or empty for a gap of `body`.
    package: "String",
    // As in `body.gaps` or `body_outside.gaps`.
    cause: "String",
    // More about the cause, or empty. Of a cause in `body_outside`, only the package that is not loaded.
    detail: "String",
    count: "Int",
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

/// Before the name of a called method in `open_code_at`.
pub const METHOD_CALL: char = '.';

/// What a gap in some code can lead to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    /// No item that is named there. What a value holds was named where the value was made, and code in another language
    /// names nothing.
    Nothing,
    /// Only something with this name.
    SameName,
    /// Something with this name, or anything by a `use .. as ..` that is not known.
    Renamed,
    Anything,
}

impl Limit {
    /// Of a gap with this cause in `body_outside`.
    pub fn outside(cause: &str) -> Self {
        match cause {
            "OfTrait" | "InsideItem" => Self::SameName,
            _ => Self::Renamed,
        }
    }

    pub fn has_any_name(self) -> bool {
        matches!(self, Self::Renamed | Self::Anything)
    }
}

impl GapCause {
    pub fn limit(self) -> Limit {
        match self {
            Self::OfValue | Self::Foreign => Limit::Nothing,
            Self::NeedsTypes | Self::NoSuchItem | Self::Doubt => Limit::SameName,
            Self::Name | Self::InBody | Self::MaybeMade => Limit::Renamed,
            Self::MacroCall
            | Self::Derived
            | Self::PackageDerive
            | Self::Unread
            | Self::UnreadPart
            | Self::Attribute => Limit::Anything,
        }
    }
}

/// The packages of the standard library.
pub const STANDARD_LIBRARY: [&str; 3] = ["std", "core", "alloc"];

/// Whether `path` in `body.outside` is an item of the standard library. `std::io::*::read` is one of what the module brings in,
/// so it is looked up like a path into another package.
pub fn is_of_std(path: &[String]) -> bool {
    STANDARD_LIBRARY.contains(&&path[0][..]) && !path.iter().any(|name| name == "*")
}

stored_names! {
    /// How an item is meant that code names.
    Meant {
        /// This one. If a use has several, each of them can run.
        One,
        /// One of those that this use has.
        OneOf,
        /// The item of a trait, or that of any impl of it.
        AnyImpl,
        /// This one of the standard library, which runs nothing else. The path names the trait.
        Quiet,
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
    OpenCodeAtSchema::create_and_insert_schema(db)?;
    OpenCodeTotalSchema::create_and_insert_schema(db)?;
    SignaturesSchema::create_and_insert_schema(db)?;
    TypedWithSchema::create_and_insert_schema(db)?;
    ExportedMemberSchema::create_and_insert_schema(db)
}
