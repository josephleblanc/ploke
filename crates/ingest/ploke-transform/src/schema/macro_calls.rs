use super::*;
use crate::define_schema;

define_schema!(MacroCallSchema {
    "macro_call",
    id: "Uuid",
    // As written: `name` or `a::name`.
    path: "String",
    // How the macro is called: "Bang" for `name!`, "Derive" or "Attribute".
    form: "String",
    // The module, impl, trait, const or static that the made items belong to.
    owner_id: "Uuid",
    // Of a derive: the struct, enum or union that it is on.
    derives_on: "Uuid?",
    // Of an attribute: the item that it is on. That is stored as it is written, and the macro may change it or add others.
    // Null if the item is not stored, as an `extern` block.
    attribute_on: "Uuid?",
    // The call that made this one.
    outer_id: "Uuid?",
    // The definition that the name means here.
    macro_id: "Uuid?",
    // The package that has the definition, if it is another one: `bitflags 2.9.1`.
    macro_package: "String?",
    // Whose rules ploke followed, if it did not run a procedural macro but knows it: `serde_derive 1.0.230`.
    modelled_on: "String?",
    span: "[Int; 2]?",
    cfgs: "[String]",
    outcome: "String",
    // What the call made, if some of it is not in the file.
    made_text: "String?",
});

// Why the items of a call are not in the graph. A call with `outcome` "Gap" has one row, the others none.
define_schema!(MacroGapSchema {
    "macro_gap" keyed_by [call_id],
    call_id: "Uuid",
    // The kind, such as "NotOnDisk".
    cause: "String",
    package: "String?",
    // The name in the package, the error or the limit.
    detail: "String?",
});

// Every item that came through a macro call, also those whose text is in the file.
define_schema!(ItemOfCallSchema {
    "item_of_call" keyed_by [item_id],
    item_id: "Uuid",
    call_id: "Uuid",
    // The bytes of the item in `macro_call.made_text`. Null if its text is in the file.
    made_span: "[Int; 2]?",
});
