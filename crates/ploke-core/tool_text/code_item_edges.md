Shows all edges for the target item, and the items around it. Use it to move through a crate without reading files.

`neighbors` holds the `parents`, `siblings` and `children` of the item, across files. They are grouped: a `module_path`, `file_path` and `node_kind` with one of the `item_names` are the arguments for the next call of this tool or of `code_item_lookup`.

- To see a crate from the top, ask for `item_name` `crate`, `node_kind` `module`, `module_path` `crate`, and the `file_path` of its `lib.rs` or `main.rs`.
- For a module, `item_name` is its name and `module_path` includes it, for example `helpers` and `crate::helpers`.
- The children of a type are the items in its `impl` blocks in the same crate. The parent of a method is its type or trait.
- Imports and `impl` blocks are not listed.

Use this tool when you know the file path, item name, node kind, and crate-relative module path. `module_path` must start with `crate`, for example `crate` or `crate::module::submodule`; it is not the Cargo package name. Except for a module, it does not include the target item name.

If the module path is unknown, start at the crate root as above, or use `request_code_context`, `read_file`, or `list_dir` first. On success, the returned `node_info.canon_path` includes the item name and can be used as the `canon` value for `apply_code_edit`.
