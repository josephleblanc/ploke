//! What the code of functions, methods, consts and statics names. These tables exist only with the feature `body_uses`.

use super::*;
use crate::define_schema;

// An item of the package that the code names.
define_schema!(BodyLinkSchema {
    "body_link" keyed_by [target_id, kind],
    // The function, method, const or static whose code it is.
    owner_id: "Uuid",
    target_id: "Uuid",
    // "Call", "Value", "Literal" or "Pattern".
    kind: "String",
    owner_kind: "String",
    target_kind: "String",
    // Where the names start and end, in bytes from the start of the owner.
    places: "[[Int; 2]]",
});

// The names in the code of one owner that have no link in any build, each once. Without a row all have one, or are in
// `body_outside`.
define_schema!(BodyGapSchema {
    "body_gap",
    owner_id: "Uuid",
    owner_kind: "String",
    // Methods called as `x.glow()`, which need the type of `x`.
    methods: "[String]",
    // Macros that are called and not expanded, as written.
    macros: "[String]",
    // The cause, such as "of a trait", and the path, which is empty for "unread code": that cannot be read at all.
    others: "[[String]]",
});

// The names in the code of one owner that lead out of the package. Where they end is in the next two tables, except for
// those with one path that starts with a name in `STANDARD_LIBRARY`, which is never stored.
define_schema!(BodyOutsideSchema {
    "body_outside",
    owner_id: "Uuid",
    owner_kind: "String",
    // For each: its kind as in `body_link`, the paths that it can mean, and its places. The paths are written in full, as in
    // `outside_name`; there are several only if more than one glob import can give the name.
    names: "[(String, [[String]], [[Int; 2]])]",
});

// An item of another package that the code names. Made from `body_outside` when packages are linked. The columns are those
// of `body_link`.
define_schema!(BodyOutsideLinkSchema {
    "body_outside_link" keyed_by [target_id, kind],
    owner_id: "Uuid",
    target_id: "Uuid",
    kind: "String",
    owner_kind: "String",
    target_kind: "String",
    places: "[[Int; 2]]",
});

// The names in `body_outside` without a link, each with the cause in front, as `outside_gap` has it. Those
// of the standard library are left out.
define_schema!(BodyOutsideGapSchema {
    "body_outside_gap",
    owner_id: "Uuid",
    owner_kind: "String",
    names: "[[String]]",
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

/// The tables with the items that a name in code can lead to, each with its name in `target_kind`.
pub const TARGET_TABLES: [(&str, &str); 8] = [
    (FunctionNodeSchema::SCHEMA.relation, "Function"),
    (MethodNodeSchema::SCHEMA.relation, "Method"),
    (ConstNodeSchema::SCHEMA.relation, "Const"),
    (AssocConstNodeSchema::SCHEMA.relation, "AssocConst"),
    (StaticNodeSchema::SCHEMA.relation, "Static"),
    (StructNodeSchema::SCHEMA.relation, "Struct"),
    (UnionNodeSchema::SCHEMA.relation, "Union"),
    (VariantNodeSchema::SCHEMA.relation, "Variant"),
];

pub(super) fn create_body_tables(db: &Db<MemStorage>) -> Result<(), TransformError> {
    BodyLinkSchema::create_and_insert_schema(db)?;
    BodyGapSchema::create_and_insert_schema(db)?;
    BodyOutsideSchema::create_and_insert_schema(db)?;
    BodyOutsideLinkSchema::create_and_insert_schema(db)?;
    BodyOutsideGapSchema::create_and_insert_schema(db)?;
    ExportedMemberSchema::create_and_insert_schema(db)
}
