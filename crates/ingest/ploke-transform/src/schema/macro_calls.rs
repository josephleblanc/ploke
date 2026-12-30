use super::*;
use crate::define_schema;

define_schema!(MacroCallSchema {
    "macro_call",
    id: "Uuid",
    // As written: `name` or `a::name`.
    path: "String",
    // What the call stands for: "Items" or "Type" for `name!`, else "Derive" or "Attribute".
    place: "String",
    // The module, impl, trait, const or static that the made items belong to. For a type, the item that has it.
    owner_id: "Uuid",
    // The type that the call makes. Null for items, and if the call is not expanded.
    type_id: "Uuid?",
    // Of a derive or an attribute: the item that it is on. An item with an attribute is stored as it is written, and the
    // macro may change it or add others. rustc refuses a derive on something else than a type, so that is always a gap.
    // Null if the item is not stored, as an `extern` block.
    on_id: "Uuid?",
    // The call that made this one.
    outer_id: "Uuid?",
    // Its bytes in the `made_text` of that call if that is an `include!`, and null for all others: they are not needed to
    // find the line that an item in such a file comes from.
    outer_span: "[Int; 2]?",
    // The definition that the name means here.
    macro_id: "Uuid?",
    // The package that has the definition, if it is another one: `bitflags 2.9.1`.
    // With `place = "Derive"` it is that of a procedural macro whose impls ploke makes by rules, without running it.
    macro_package: "String?",
    // The file that the call brings in, if it is an `include!`. `included_file` has its hash.
    included_path: "String?",
    span: "[Int; 2]?",
    cfgs: "[String]",
    outcome: "String",
    // What the call made: always for a type, and for items if some of it is not in the file.
    made_text: "String?",
    // Which bytes of `made_text` stand in the call that is written in the file: `[made, made, file, file]`.
    written: "[[Int; 4]]",
    // The items in `item_of_call` with this call, and the calls with it as `outer_id`.
    item_ids: "[Uuid]",
    inner_ids: "[Uuid]",
});

// Why what a call makes is not in the graph. A call with `outcome` "Gap" has one row, the others none.
define_schema!(MacroGapSchema {
    "macro_gap" keyed_by [call_id],
    call_id: "Uuid",
    // The kind, such as "NotOnDisk".
    cause: "String",
    package: "String?",
    // The name in the package, the error or the limit.
    detail: "String?",
});

// The way from an item to the calls in `macro_gap` that it has as `owner_id` or `on_id`.
define_schema!(GapAtSchema {
    "gap_at" keyed_by [item_id, call_id],
    item_id: "Uuid",
    call_id: "Uuid",
});

// Every item that came through a macro call, also those whose text is in the file.
define_schema!(ItemOfCallSchema {
    "item_of_call" keyed_by [item_id],
    item_id: "Uuid",
    call_id: "Uuid",
    // The bytes of the item in `macro_call.made_text`. Null if its text is in the file.
    made_span: "[Int; 2]?",
});

// The macros that the calls of a crate use. The crate comes first, as every row of a crate is found by the ID it
// starts with. If the package at `package_root` is stored too and its macro has another `tracking_hash` by now,
// what the calls made is outdated.
define_schema!(UsedMacroSchema {
    "used_macro" keyed_by [namespace, macro_id, package_root],
    namespace: "Uuid",
    macro_id: "Uuid",
    package_root: "String",
    macro_hash: "Uuid",
    // The file with the macro, and its hash when it was read. It tells of a change if the package is not stored.
    file_path: "String",
    file_hash: "Bytes",
    call_ids: "[Uuid]",
});

// The files that `include!` brought into a crate, and their hashes. The crate comes first, as in `used_macro`. Discovery
// does not find them, as their paths are known only when the calls are expanded.
define_schema!(IncludedFileSchema {
    "included_file" keyed_by [namespace, file_path],
    namespace: "Uuid",
    file_path: "String",
    // Null if there was no such file.
    file_hash: "Bytes?",
    // The text of the file has its tokens only when it is a `made_text`. For each line with tokens, the first byte there
    // and the number of the line: `[made, line]`.
    lines: "[[Int; 2]]",
});
