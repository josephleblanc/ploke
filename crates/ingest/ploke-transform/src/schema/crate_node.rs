use super::*;
use crate::define_schema;

// TODO: Add more fields from the CrateContext struct as individual nodes that are pointed at by
// this or vice versa.
// WARNING: id is same as namespace right now. We should have a better solution
define_schema!(CrateContextSchema {
    "crate_context",
    id: "Uuid",
    name: "String",
    version: "String",
    namespace: "Uuid",
    root_path: "String",
    files: "[String]",
    inputs_hash: "Bytes?",
});

// Which crate each ID belongs to. The first key column of every table of the code graph is such an ID, so this
// gives the rows of a crate. The ID of a type use may be missing here: its row starts with its owner.
define_schema!(IdCrateSchema {
    "id_crate",
    id: "Uuid",
    namespace: "Uuid",
});

define_schema!(WorkspaceMetadataSchema {
    "workspace_metadata",
    id: "Uuid",
    namespace: "Uuid",
    root_path: "String",
    resolver: "String?",
    members: "[String]",
    exclude: "[String]?",
    package_version: "String?",
});
