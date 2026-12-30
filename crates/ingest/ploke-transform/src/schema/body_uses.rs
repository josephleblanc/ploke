//! What the code of functions, methods, consts and statics names. These tables exist only with the feature `body_uses`.

use super::*;
use crate::define_schema;

// A name in code, and the item of the package that it leads to.
define_schema!(BodyLinkSchema {
    // More than one target if the builds of the package differ.
    "body_link" keyed_by [start, target_id],
    // The function, method, const or static whose code it is.
    owner_id: "Uuid",
    // In bytes from the start of the owner.
    start: "Int",
    target_id: "Uuid",
    end: "Int",
    // "Call", "Value", "Literal" or "Pattern".
    kind: "String",
    owner_kind: "String",
    target_kind: "String",
});

// A name in code without a link in any build, and why.
define_schema!(BodyGapSchema {
    "body_gap" keyed_by [start],
    owner_id: "Uuid",
    start: "Int",
    end: "Int",
    // Also "MethodCall", "MacroCall", and "Body" for code that cannot be read at all.
    kind: "String",
    owner_kind: "String",
    path: "[String]",
    // Such as "needs types" or "other crate".
    cause: "String",
});
