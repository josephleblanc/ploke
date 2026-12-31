//! The fingerprint of what others can see of a package. If it stays the same, all types in their code do too.

use std::hash::{Hash as _, Hasher};

use super::*;
use crate::schema::body_uses::{BodySchema, BodyUserSchema, SignaturesSchema};
use crate::schema::macro_calls::{IncludedFileSchema, UsedMacroSchema};

/// The tables that say nothing about signatures. One that is missing here makes types outdated too often, never too seldom.
const WITHOUT_SIGNATURES: [&str; 11] = [
    BodySchema::SCHEMA.relation,
    BodyUserSchema::SCHEMA.relation,
    SignaturesSchema::SCHEMA.relation,
    FileModuleNodeSchema::SCHEMA.relation,
    // What a macro makes has rows of its own.
    UsedMacroSchema::SCHEMA.relation,
    IncludedFileSchema::SCHEMA.relation,
    // They are not written with the graph.
    "compilation_unit",
    "compilation_unit_enabled_node",
    "compilation_unit_enabled_edge",
    "compilation_unit_enabled_file",
    "compilation_unit_meta",
];

/// The columns with a place, a text with docs or code in it, or the hash of one, in any table.
const WITHOUT_SIGNATURE: [&str; 13] = [
    "span",
    "outer_span",
    "made_span",
    "written",
    "made_text",
    "docstring",
    "tracking_hash",
    "body",
    // Of the package
    "files",
    "inputs_hash",
    // Where it is on this machine. What an included file has gives rows of its own, and for a dependency see `paths_of`.
    "root_path",
    "included_path",
    "folder",
];

/// The dependencies with a `path`, seen from the folder of the package.
pub(in crate::transform) fn paths_of(context: &CrateContext) -> Vec<String> {
    let root: Vec<_> = context.root_path.components().collect();
    let packages = context.packages.iter().flatten();
    let own = packages.filter(|package| package.source == PackageSource::Path);
    let paths = own.filter_map(|package| {
        let folder: Vec<_> = package.folder.as_ref()?.components().collect();
        let same = root.iter().zip(&folder).take_while(|(a, b)| a == b).count();
        let down: PathBuf = folder[same..].iter().collect();
        let up = root.len() - same;
        Some(format!("{} {up} {}", package.name, down.display()))
    });
    paths.sorted().collect()
}

/// One hash for each table.
#[derive(Default)]
pub(super) struct Signatures(BTreeMap<String, Uuid>);

impl Signatures {
    /// `rows` are all that the package has in the table, in the order of their keys.
    pub(super) fn add(&mut self, table: &Table, rows: &[Vec<DataValue>]) {
        if !is_signature(&table.name) || rows.is_empty() {
            return;
        }
        let is_seen = |column: &String| !WITHOUT_SIGNATURE.contains(&column.as_str());
        let keys = (0..table.keys.len()).collect_vec();
        let vals = table.vals.iter().enumerate();
        // Between keys and values is the time.
        let vals = vals.filter(|(_, column)| is_seen(column));
        let vals = vals.map(|(at, _)| keys.len() + 1 + at);
        let columns = keys.iter().copied().chain(vals).collect_vec();
        let mut hasher = Chain::default();
        for row in rows {
            for at in &columns {
                row[*at].hash(&mut hasher);
            }
        }
        self.0.insert(table.name.clone(), hasher.end());
    }
}

fn is_signature(table: &str) -> bool {
    !LINK_TABLES.contains(&table) && !WITHOUT_SIGNATURES.contains(&table)
}

impl ParsedRows<'_> {
    /// Completes the tables with signatures and puts the row of `signatures`. `seen` is what others can see and no row says.
    pub(in crate::transform) fn sign(
        &self,
        namespace: Uuid,
        seen: &[String],
    ) -> Result<(), TransformError> {
        let open = self.open.borrow().keys().cloned().collect_vec();
        let open = open.into_iter().filter(|table| is_signature(table));
        self.complete(&open.collect_vec())?;
        let mut hasher = Chain::default();
        (&self.signatures.borrow().0, seen).hash(&mut hasher);
        let schema = SignaturesSchema::SCHEMA;
        let row = [
            (schema.namespace(), uuid_value(namespace)),
            (schema.signatures_hash(), uuid_value(hasher.end())),
        ];
        self.put_row(schema.relation, row)
    }
}

/// A `Hasher` whose result is long enough to be taken for equal only if everything was: SHA-1 over blocks, each with the
/// hash of those before it.
#[derive(Default)]
struct Chain {
    before: Uuid,
    block: Vec<u8>,
}

impl Chain {
    const BLOCK: usize = 1 << 16;

    fn end(mut self) -> Uuid {
        self.close();
        self.before
    }

    fn close(&mut self) {
        self.before = Uuid::new_v5(&self.before, &self.block);
        self.block.clear();
    }
}

impl Hasher for Chain {
    fn write(&mut self, bytes: &[u8]) {
        self.block.extend_from_slice(bytes);
        if self.block.len() >= Self::BLOCK {
            self.close();
        }
    }

    fn finish(&self) -> u64 {
        unreachable!("`end` gives the whole hash")
    }
}
