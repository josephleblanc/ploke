use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::sync_channel;

use cozo::{DataValue, Db, MemStorage, ScriptMutability};
use itertools::Itertools;
use ploke_core::WorkspaceId;
use syn_parser::{
    ModuleTree, ParsedCodeGraph, ParsedCrate, ParsedWorkspace,
    discovery::workspace::WorkspaceMetadataSection, in_parallel, parser::code::Code,
    resolve::impls::take_codes,
};

use crate::error::TransformError;
use crate::schema::crate_node::{CrateContextSchema, WorkspaceMetadataSchema};
use tracing::instrument;
use uuid::Uuid;

use super::typed::{Typed, read_codes};
use super::{CrateChange, CrateUpdate, compare_typed_graph, link_packages, remove_crate};

/// Transforms workspace metadata into a database row and then transforms each parsed crate graph.
#[instrument(skip_all, fields(crate_count = parsed_workspace.crates.len()))]
pub fn transform_parsed_workspace(
    db: &Db<MemStorage>,
    parsed_workspace: ParsedWorkspace,
) -> Result<Vec<CrateChange>, TransformError> {
    store_parsed_workspace(db, parsed_workspace, |update| update.write_unlinked(db))
}

/// Reads the crates together, so that types can come from one another. Stores each with `write`, which leaves the links between
/// them to this, and then the row of the workspace.
///
/// If one of them fails, the crates that are new here are removed again and the row stays as it was. So the open workspace
/// can still be worked with, also if this was another one. A crate that was stored before is up to date then, or as it was.
pub fn store_parsed_workspace(
    db: &Db<MemStorage>,
    parsed_workspace: ParsedWorkspace,
    write: impl Fn(CrateUpdate) -> Result<CrateChange, TransformError>,
) -> Result<Vec<CrateChange>, TransformError> {
    let ParsedWorkspace {
        crates: parsed,
        workspace,
    } = parsed_workspace;
    let (crates, codes) = without_code(parsed)?;
    let parsed = crates
        .iter()
        .map(|(graph, trees)| (graph, &trees[..]))
        .collect_vec();
    let typed = read_codes(&parsed, codes, &[])?;
    give_memory_back();
    store_typed(db, crates, typed, &workspace, write)
}

/// The same for packages whose code was read before, so that their rows are `typed`, in the order of the crates: see
/// `Together::typed_of`. Their code is not read again.
pub fn store_typed_workspace(
    db: &Db<MemStorage>,
    parsed_workspace: ParsedWorkspace,
    typed: Vec<Typed>,
    write: impl Fn(CrateUpdate) -> Result<CrateChange, TransformError>,
) -> Result<Vec<CrateChange>, TransformError> {
    let ParsedWorkspace {
        crates: parsed,
        workspace,
    } = parsed_workspace;
    let (crates, _codes) = without_code(parsed)?;
    give_memory_back();
    store_typed(db, crates, typed, &workspace, write)
}

/// The packages without the code that is not stored, and that code.
type WithoutCode = (Vec<(ParsedCodeGraph, Vec<ModuleTree>)>, Vec<Vec<Arc<Code>>>);

fn without_code(parsed: Vec<ParsedCrate>) -> Result<WithoutCode, TransformError> {
    let (mut crates, mut codes) = (Vec::new(), Vec::new());
    for parsed_crate in parsed {
        let mut parser_output = parsed_crate.parser_output;
        let mut merged_graph = parser_output.extract_merged_graph().ok_or_else(|| {
            TransformError::Transformation(
                "ParsedWorkspace crate was missing its merged graph".to_string(),
            )
        })?;
        codes.push(take_codes(&mut merged_graph));
        crates.push((merged_graph, parser_output.extract_module_trees()));
    }
    Ok((crates, codes))
}

fn store_typed(
    db: &Db<MemStorage>,
    crates: Vec<(ParsedCodeGraph, Vec<ModuleTree>)>,
    typed: Vec<Typed>,
    workspace: &WorkspaceMetadataSection,
    write: impl Fn(CrateUpdate) -> Result<CrateChange, TransformError>,
) -> Result<Vec<CrateChange>, TransformError> {
    let before = stored_crates(db)?;
    if crates.len() != typed.len() {
        return Err(TransformError::Transformation(format!(
            "of {} parsed crates {} were read",
            crates.len(),
            typed.len()
        )));
    }
    let crates = crates.into_iter().zip(typed).enumerate().collect();
    let mut changes = Vec::new();
    // One thread writes while the others make rows. They wait for it, so that few of the rows are there twice.
    let stored = std::thread::scope(|threads| {
        let (send, updates) = sync_channel(0);
        let compared = threads.spawn(move || {
            in_parallel(crates, |(at, ((graph, trees), typed))| {
                let update = compare_typed_graph(db, graph, &trees, typed);
                // Nobody waits for it any more if another crate was refused.
                let _ = send.send((at, update));
            })
        });
        let write_all = || {
            // In the order of the crates, so that those before one that is refused are always stored.
            let mut early = BTreeMap::new();
            for (at, update) in updates {
                early.insert(at, update);
                while let Some(update) = early.remove(&changes.len()) {
                    changes.push(write(update?)?);
                }
            }
            Ok(())
        };
        let written = write_all();
        let compared = compared.join().expect("no panic while rows are made");
        let compared = compared.map_err(|e| TransformError::Transformation(e.to_string()));
        written.and(compared.map(drop))
    });
    // Also if a crate is refused, since those before it are stored.
    give_memory_back();
    let linked = link_packages(db, &changes, &BTreeSet::new());
    give_memory_back();
    let stored = stored.and(linked);
    let stored = stored.and_then(|_| transform_workspace_metadata(db, workspace));
    if let Err(error) = stored {
        return Err(match remove_new_crates(db, &before) {
            Ok(()) => error,
            Err(left) => TransformError::Transformation(format!(
                "{error}. What was stored of the workspace could not be removed: {left}"
            )),
        });
    }
    Ok(changes)
}

/// The root of each stored crate, by its namespace.
pub(super) fn stored_crates(db: &Db<MemStorage>) -> Result<BTreeMap<Uuid, String>, TransformError> {
    let script = format!(
        "?[id, root_path] := *{} {{ id, root_path @ 'NOW' }}",
        CrateContextSchema::SCHEMA.relation
    );
    let found = db.run_script(&script, BTreeMap::new(), ScriptMutability::Immutable)?;
    let crates = found.rows.iter().map(|row| match &row[..] {
        [DataValue::Uuid(id), DataValue::Str(root)] => Ok((id.0, root.to_string())),
        other => Err(TransformError::Database(format!(
            "expected the ID and the root of a crate, found {other:?}"
        ))),
    });
    crates.collect()
}

/// Removes the crates that are not in `before`. A renamed package has a new ID in its old folder, and stays.
fn remove_new_crates(
    db: &Db<MemStorage>,
    before: &BTreeMap<Uuid, String>,
) -> Result<(), TransformError> {
    let roots: BTreeSet<_> = before.values().collect();
    for (namespace, root) in stored_crates(db)? {
        if !before.contains_key(&namespace) && !roots.contains(&root) {
            remove_crate(db, namespace)?;
        }
    }
    Ok(())
}

pub(super) fn transform_workspace_metadata(
    db: &Db<MemStorage>,
    workspace: &WorkspaceMetadataSection,
) -> Result<(), TransformError> {
    let schema = &WorkspaceMetadataSchema::SCHEMA;
    let workspace_params = process_workspace_metadata(workspace, schema)?;

    // Writing the row again would add a step to its history in which nothing changed
    let columns = workspace_params.keys().join(", ");
    let stored = format!(
        "?[{columns}] := id = $id, *{} {{ {columns} @ 'NOW' }}",
        schema.relation
    );
    let id = schema.id().to_string();
    let id = BTreeMap::from([(id.clone(), workspace_params[&id].clone())]);
    let stored = db.run_script(&stored, id, ScriptMutability::Immutable)?;
    if stored
        .rows
        .iter()
        .any(|row| row.iter().eq(workspace_params.values()))
    {
        return Ok(());
    }

    let script = schema.script_put(&workspace_params);
    db.run_script(&script, workspace_params, ScriptMutability::Mutable)
        .inspect_err(|e| {
            tracing::error!(target: "transform_workspace",
                "WorkspaceMetadataSection: {}\n\tcreate schema: {}\n\tput script: {}",
                e,
                schema.script_create(),
                script
            );
        })?;

    Ok(())
}

fn process_workspace_metadata(
    workspace: &WorkspaceMetadataSection,
    schema: &WorkspaceMetadataSchema,
) -> Result<BTreeMap<String, DataValue>, TransformError> {
    let workspace_id = WorkspaceId::from_root_path(&workspace.path);
    let root_path = cozo_file(&workspace.path)?;
    let members = DataValue::List(
        workspace
            .members
            .iter()
            .map(cozo_file_value)
            .collect::<Result<Vec<_>, _>>()?,
    );
    let exclude = workspace
        .exclude
        .as_ref()
        .map(|paths| {
            paths
                .iter()
                .map(cozo_file_value)
                .collect::<Result<Vec<_>, _>>()
                .map(DataValue::List)
        })
        .transpose()?
        .unwrap_or(DataValue::Null);
    let resolver = workspace
        .resolver
        .as_deref()
        .map(DataValue::from)
        .unwrap_or(DataValue::Null);
    let package_version = workspace
        .package_version()
        .map(DataValue::from)
        .unwrap_or(DataValue::Null);

    Ok(BTreeMap::from([
        (
            schema.id().to_string(),
            DataValue::Uuid(cozo::UuidWrapper(workspace_id.uuid())),
        ),
        (
            schema.namespace().to_string(),
            DataValue::Uuid(cozo::UuidWrapper(workspace_id.uuid())),
        ),
        (
            schema.root_path().to_string(),
            DataValue::from(root_path.to_string()),
        ),
        (schema.resolver().to_string(), resolver),
        (schema.members().to_string(), members),
        (schema.exclude().to_string(), exclude),
        (schema.package_version().to_string(), package_version),
        // The whole workspace was read.
        (schema.left_out().to_string(), DataValue::List(Vec::new())),
    ]))
}

fn cozo_file(path: &Path) -> Result<&str, TransformError> {
    path.as_os_str()
        .to_str()
        .ok_or_else(|| TransformError::Transformation("Could not parse workspace path".to_string()))
}

fn cozo_file_value(path: &PathBuf) -> Result<DataValue, TransformError> {
    cozo_file(path).map(DataValue::from)
}

#[cfg(test)]
mod tests {
    use cozo::{DataValue, Db, MemStorage, ScriptMutability, UuidWrapper};
    use ploke_common::workspace_root;
    use ploke_core::WorkspaceId;
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use syn_parser::{discovery::workspace::WorkspaceMetadataSection, parse_workspace};

    use crate::{
        schema::{crate_node::WorkspaceMetadataSchema, create_schema_all},
        transform::transform_parsed_workspace,
    };

    use super::transform_workspace_metadata;

    #[test]
    fn test_transform_workspace_metadata() -> Result<(), Box<dyn std::error::Error>> {
        let db = Db::new(MemStorage::default()).expect("Failed to create database");
        db.initialize().expect("Failed to initialize database");
        WorkspaceMetadataSchema::create_and_insert_schema(&db)?;

        let mut workspace = WorkspaceMetadataSection {
            path: PathBuf::from("/tmp/ploke-workspace"),
            exclude: Some(vec![PathBuf::from("/tmp/ploke-workspace/ignored")]),
            resolver: Some("2".to_string()),
            members: vec![PathBuf::from("/tmp/ploke-workspace/crate_a")],
            package: None,
        };

        // The resolver of every row ever written, oldest first
        let history = || {
            let script = "?[at, resolver] := *workspace_metadata { at, resolver } :order -at";
            let rows = db.run_script(script, BTreeMap::new(), ScriptMutability::Immutable);
            let rows = rows.expect("history").rows.into_iter();
            rows.map(|row| row[1].clone()).collect::<Vec<_>>()
        };
        transform_workspace_metadata(&db, &workspace)?;
        transform_workspace_metadata(&db, &workspace)?;
        assert_eq!(history(), [DataValue::from("2")]);

        workspace.resolver = Some("3".to_string());
        transform_workspace_metadata(&db, &workspace)?;
        assert_eq!(history(), [DataValue::from("2"), DataValue::from("3")]);
        Ok(())
    }

    #[test]
    fn transform_parsed_workspace_persists_workspace_metadata_fields_from_committed_fixture()
    -> Result<(), Box<dyn std::error::Error>> {
        let fixture_workspace_root = workspace_root().join("tests/fixture_workspace/ws_fixture_01");
        let parsed_workspace = parse_workspace(&fixture_workspace_root, None)?;

        let db = Db::new(MemStorage::default()).expect("Failed to create database");
        db.initialize().expect("Failed to initialize database");
        create_schema_all(&db)?;

        transform_parsed_workspace(&db, parsed_workspace)?;

        let workspace_rows = db.run_script(
            "?[id, namespace, root_path, resolver, members, exclude, package_version] := \
             *workspace_metadata { id, namespace, root_path, resolver, members, exclude, package_version }",
            BTreeMap::new(),
            cozo::ScriptMutability::Immutable,
        )?;

        assert_eq!(workspace_rows.rows.len(), 1);
        let row = &workspace_rows.rows[0];
        let expected_workspace_id = WorkspaceId::from_root_path(&fixture_workspace_root).uuid();
        let expected_members = vec![
            DataValue::from(
                fixture_workspace_root
                    .join("member_root")
                    .display()
                    .to_string(),
            ),
            DataValue::from(
                fixture_workspace_root
                    .join("nested/member_nested")
                    .display()
                    .to_string(),
            ),
        ];

        assert_eq!(row[0], DataValue::Uuid(UuidWrapper(expected_workspace_id)));
        assert_eq!(row[1], DataValue::Uuid(UuidWrapper(expected_workspace_id)));
        assert_eq!(
            row[2],
            DataValue::from(fixture_workspace_root.display().to_string())
        );
        assert_eq!(row[3], DataValue::from("2"));
        assert_eq!(row[4], DataValue::List(expected_members));
        assert_eq!(row[5], DataValue::Null);
        assert_eq!(row[6], DataValue::from("0.2.0"));

        Ok(())
    }
}

/// Gives the system what the allocator keeps of freed memory. The parsed code of a whole workspace needs several times the memory
/// of its rows, and glibc returns next to nothing of it by itself. It takes about a fifth of a second.
fn give_memory_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> std::ffi::c_int;
        }
        // SAFETY: glibc has the function with this signature. It has no conditions, and other threads can allocate meanwhile.
        unsafe { malloc_trim(0) };
    }
}
