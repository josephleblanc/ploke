use super::*;
use crate::define_schema;

// Code in the place of an item that is not in the graph, and why.
define_schema!(UnreadItemSchema {
    "unread_item" keyed_by [index],
    // The module, impl, trait, const or static that the item belongs to.
    owner_id: "Uuid",
    index: "Int",
    // The code without its docs.
    text: "String",
    // The kind, such as "Syntax".
    cause: "String",
    cfgs: "[String]",
    // Null if a macro made it.
    span: "[Int; 2]?",
    // The macro call that it came through.
    call_id: "Uuid?",
    // Its bytes in `macro_call.made_text`. Null if its text is in the file.
    made_span: "[Int; 2]?",
});
