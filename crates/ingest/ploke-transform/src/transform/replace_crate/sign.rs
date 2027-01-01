//! The fingerprint of what others can see of a package. If it stays the same, all types in their code do too.

use std::hash::{Hash as _, Hasher};

use std::path::Path;

use syn_parser::discovery::{ScriptRun, TargetKind, TargetSpec};
use syn_parser::resolve::unresolved::outside::{Dependency, DependencyKind, PackageSource};

use super::*;
use crate::schema::body_uses::{BodySchema, BodyUserSchema, SignaturesSchema};
use crate::schema::crate_node::BuildScriptSchema;
use crate::schema::macro_calls::{IncludedFileSchema, UsedMacroSchema};
use crate::schema::packages::{CrateFeatureSchema, DependencySchema};

/// The tables that say nothing about signatures. One that is missing here makes types outdated too often, never too seldom.
const WITHOUT_SIGNATURES: [&str; 15] = [
    BodySchema::SCHEMA.relation,
    BodyUserSchema::SCHEMA.relation,
    SignaturesSchema::SCHEMA.relation,
    FileModuleNodeSchema::SCHEMA.relation,
    // What a macro makes has rows of its own.
    UsedMacroSchema::SCHEMA.relation,
    IncludedFileSchema::SCHEMA.relation,
    // `seen_of` has what others see of these.
    CrateContextSchema::SCHEMA.relation,
    BuildScriptSchema::SCHEMA.relation,
    DependencySchema::SCHEMA.relation,
    CrateFeatureSchema::SCHEMA.relation,
    // They are not written with the graph.
    "compilation_unit",
    "compilation_unit_enabled_node",
    "compilation_unit_enabled_edge",
    "compilation_unit_enabled_file",
    "compilation_unit_meta",
];

/// The columns with a place, a text with docs or code in it, or the hash of one, in any table.
const WITHOUT_SIGNATURE: [&str; 9] = [
    "span",
    "outer_span",
    "made_span",
    "written",
    "made_text",
    "docstring",
    "tracking_hash",
    "body",
    // Where it is on this machine. What the file has gives rows of its own.
    "included_path",
];

/// What others can see of a package besides its items. Each field is named here, so that a new one needs a decision. Where the
/// package or a file is on this machine is nothing that they see.
pub(in crate::transform) fn seen_of(
    context: &CrateContext,
    undecided: &BTreeSet<String>,
) -> Vec<String> {
    let CrateContext {
        id: _,
        name,
        version,
        namespace: _,
        root_path,
        files: _,
        targets,
        // They are not read.
        same_root: _,
        features,
        // `packages` has where they lead.
        dependencies: _,
        dev_dependencies: _,
        // Which of these count here: what they give a name to is in the rows.
        tables: _,
        library_names,
        packages,
        unread_files,
        features_in_build,
        release,
        // `used` has it, if there is a record for it.
        std_version: _,
        used,
        workspace_path: _,
        // A target can have its own.
        edition: _,
        // It is made of the features, of what the script said, and of what is the same for all packages of a build. Which items it
        // leaves is in their rows.
        cfg: _,
        build_script,
        inputs_hash: _,
    } = context;
    let mut seen = vec![
        format!("package {name:?} {version:?} {release:?}"),
        format!("names {library_names:?}"),
        format!("build {features_in_build:?}"),
        format!("undecided {undecided:?}"),
        format!("std {:?}", used.std.as_ref().map(|std| &std.version)),
    ];
    let features = features.iter().sorted();
    seen.extend(features.map(|feature| format!("feature {feature:?}")));
    for target in targets {
        let TargetSpec {
            kind,
            name,
            root,
            // The macros of the package are read with it.
            edition,
        } = target;
        // Nobody can name the others.
        if *kind == TargetKind::Lib {
            let root = seen_from(root_path, root);
            seen.push(format!("library {name:?} {root} {edition:?}"));
        }
    }
    for package in packages.iter().flatten() {
        let Dependency {
            kind,
            name,
            package,
            requirement,
            locked,
            source,
            folder,
            is_optional,
            features,
        } = package;
        // Tests use it.
        if *kind == DependencyKind::Dev {
            continue;
        }
        let folder = match (source, folder) {
            (PackageSource::Path, Some(folder)) => seen_from(root_path, folder),
            // Other sources are in the folder of Cargo, and the version says which one it is.
            (_, folder) => folder.is_some().to_string(),
        };
        seen.push(format!(
            "dependency {name:?} {package:?} {requirement:?} {locked:?} {source:?} {folder} {is_optional} {features:?}"
        ));
    }
    for file in unread_files {
        let UnreadFile {
            path,
            // Its text can have the folder.
            error: _,
            lost,
        } = file;
        seen.push(format!("unread {lost:?} {}", seen_from(root_path, path)));
    }
    if let Some(script) = build_script {
        seen.push(format!("script {}", script.kind_str()));
        if let Some(run) = script.run() {
            let ScriptRun {
                settings,
                // `env!` is a `&str` with each value.
                variables: _,
                // What is used of its files gives rows.
                out_dir: _,
                output: _,
                // `kind_str` says it.
                doubt: _,
                differing,
            } = run;
            seen.push(format!("settings {settings:?} {differing:?}"));
        }
    }
    seen
}

/// The path of a file or folder from that of the package.
fn seen_from(root: &Path, path: &Path) -> String {
    let same = root.components().zip(path.components());
    let same = same.take_while(|(a, b)| a == b).count();
    let up = root.components().count() - same;
    let down: PathBuf = path.components().skip(same).collect();
    format!("{up} {:?}", down.display().to_string())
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
