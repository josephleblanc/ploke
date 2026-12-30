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

// What is known about the build script of a crate. A crate without one has no row.
define_schema!(BuildScriptSchema {
    "build_script",
    // As in `crate_context`.
    id: "Uuid",
    // "Read", or why its result is not known or may be outdated, such as "NotSaved".
    state: "String",
    // The same in words, with what to do about it. Null for "Read".
    problem: "String?",
    // The conditions that it sets, as in `#[cfg(..)]`.
    settings: "[String]",
    // Conditions in the crate that only the script can decide. They count as not set.
    undecided: "[String]",
    // The file with what it printed.
    output: "String?",
    // `OUT_DIR`, the folder with the files that it wrote.
    out_dir: "String?",
});

/// Which IDs of a crate have rows in a table. The first key column of every table of the code graph is such an ID, so this
/// gives the rows of a crate without reading those of others.
///
/// It says what is stored now, and is the only table of the graph without history: a list is replaced as a whole, so
/// each edit would leave a copy behind. What an item was is in the history of its own rows.
pub struct CrateIds;

impl CrateIds {
    pub const RELATION: &'static str = "crate_ids";

    pub(crate) fn create(db: &Db<MemStorage>) -> Result<(), TransformError> {
        let script = format!(
            ":create {} {{ namespace: Uuid, relation: String => ids: [Uuid] }}",
            Self::RELATION
        );
        db.run_script(&script, BTreeMap::new(), ScriptMutability::Mutable)?;
        Ok(())
    }
}

define_schema!(WorkspaceMetadataSchema {
    "workspace_metadata",
    id: "Uuid",
    namespace: "Uuid",
    root_path: "String",
    resolver: "String?",
    // Those that are loaded.
    members: "[String]",
    exclude: "[String]?",
    package_version: "String?",
    // Members of the manifest that were unloaded. Those in neither list were added since the workspace was read.
    left_out: "[String]",
});
