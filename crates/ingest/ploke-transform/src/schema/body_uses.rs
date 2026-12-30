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

// The names in the code of one owner that have no link in any build, each once. Without a row all have one.
define_schema!(BodyGapSchema {
    "body_gap",
    owner_id: "Uuid",
    owner_kind: "String",
    // Methods called as `x.glow()`, which need the type of `x`.
    methods: "[String]",
    // Macros that are called and not expanded, as written.
    macros: "[String]",
    // Paths, as written, that lead to other packages.
    outside: "[String]",
    // The cause, such as "of a trait", and the path, which is empty for "unread code": that cannot be read at all.
    others: "[[String]]",
});
