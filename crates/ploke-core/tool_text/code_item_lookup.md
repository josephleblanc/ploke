Find the definition of a known code item. Better than grep.

Returns the code snippet of the item if it exists, and an error if there is no such item. That proves that the item does not exist, unless the error names macro calls that are not expanded: what those make is not known. An item over 32 KiB is cut, and the last line says how to read the rest.

Use this tool when you know the file path, item name, node kind, and crate-relative module path. `module_path` must start with `crate`, for example `crate` or `crate::module::submodule`; it is not the Cargo package name and it does not include the target item name.

If the module path is unknown, use `request_code_context`, `read_file`, or `list_dir` first. On success, the returned `canon_path` includes the item name and can be used as the `canon` value for `apply_code_edit`.

Pro tip: use it with parallel tool calls to look up as many code items as you want.
