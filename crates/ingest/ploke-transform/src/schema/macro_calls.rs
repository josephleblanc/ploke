use super::*;
use crate::define_schema;

define_schema!(MacroCallSchema {
    "macro_call",
    id: "Uuid",
    // As written: `name` or `a::name`.
    path: "String",
    // The module, impl, trait, const or static that the made items belong to.
    owner_id: "Uuid",
    // The call that made this one.
    outer_id: "Uuid?",
    // The definition that the name means here.
    macro_id: "Uuid?",
    span: "[Int; 2]?",
    cfgs: "[String]",
    outcome: "String",
    // Why the items are not in the graph.
    gap: "String?",
    // What the call made, if some of it is not in the file.
    made_text: "String?",
});

// Every item that came through a macro call, also those whose text is in the file.
define_schema!(ItemOfCallSchema {
    "item_of_call" keyed_by [item_id],
    item_id: "Uuid",
    call_id: "Uuid",
    // The bytes of the item in `macro_call.made_text`. Null if its text is in the file.
    made_span: "[Int; 2]?",
});
