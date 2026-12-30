Shows all edges for the target item, and the items around it. Use it to move through a crate without reading files.

`neighbors` holds the `parents`, `siblings` and `children` of the item, across files. They are grouped: a `module_path`, `file_path` and `node_kind` with one of the `item_names` are the arguments for the next call of this tool or of `code_item_lookup`.

- To see a crate from the top, ask for `item_name` `crate`, `node_kind` `module`, `module_path` `crate`, and the `file_path` of its `lib.rs` or `main.rs`.
- For a module, `item_name` is its name and `module_path` includes it, for example `helpers` and `crate::helpers`.
- The children of a type are the items in its `impl` blocks in the same crate. The parent of a method is its type or trait.
- Imports and `impl` blocks are not listed.

`macros` is there if the item has to do with macros:

- `made_by`: the macro call or derive that made the item, which text to edit for a change, and what else the same call made.
- `used_by`, for a `macro`: its calls in all loaded packages, and what they make. All of that can change with an edit of it.
- `missing`: the calls in the item that are not expanded, with the reasons. The items that they make are in no answer of any tool. For a module, `reasons` names only the calls that can make items of it. Derives, attribute macros and calls in the place of a type at the items in the module are only counted, in `on_items`: ask for the item to see which of them it has. The `missing` in `made_by` and `used_by` is about what the calls made, and counts in the same way.

A derive such as `derive(Clone)` counts as a call. An attribute macro such as `#[tokio::main]` is never expanded: its item is shown as it is written, `missing` of the item names the macro, and what else the macro makes is not known. Calls inside function bodies are not recorded and not counted.

`links` holds what is known over all loaded packages of the workspace:

- `uses`: the items of other packages that the item names in its fields, signature or impls. For a module, those of its `use` lines. `without_link` has the others, each with the cause.
- `used_by`: who uses the item, for each package: `impls`, `fields` and `signatures` are counts, `first` has some of the names, and `imported_in` the modules with a `use` line. `glob_imports` counts the modules with a `use` of all of a module that has it. Look here before you change a public type or trait. The methods of the item are not counted. Calls and paths in the code of functions and constants are not in this answer: search the text of the packages listed here for those.
- `package`, for the module `crate`: what its package depends on, with versions, and which loaded packages depend on it.

Use this tool when you know the file path, item name, node kind, and crate-relative module path. `module_path` must start with `crate`, for example `crate` or `crate::module::submodule`; it is not the Cargo package name. Except for a module, it does not include the target item name.

If the module path is unknown, start at the crate root as above, or use `request_code_context`, `read_file`, or `list_dir` first. On success, the returned `node_info.canon_path` includes the item name and can be used as the `canon` value for `apply_code_edit`.
