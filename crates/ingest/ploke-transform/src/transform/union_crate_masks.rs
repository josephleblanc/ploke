//! Union crate ingest: one merged graph + transform, then structural CU masks per target.

use cozo::{Db, MemStorage};
use ploke_core::CompilationUnitKey;
use syn_parser::compilation_unit::{
    CompilationUnitDimensionRequest, build_structural_compilation_unit_slices,
    compilation_unit_keys_for_targets, default_target_triple,
};
use syn_parser::parser::visitor::ActiveCfg;
use syn_parser::{ParsedCodeGraph, ParsedFiles};

use crate::error::TransformError;

use super::replace_crate::{CrateChange, CrateUpdate, ParsedRows, compare_crate};
use super::{insert_structural_compilation_unit_slice, write_graph};

/// Merge all Cargo target roots with [`ParsedCodeGraph::merge_targets`], write the graph
/// once, then persist one structural [`syn_parser::compilation_unit::StructuralCompilationUnitSlice`]
/// per discovered target (same triple/profile/features baseline).
pub fn transform_union_crate_and_structural_masks(
    db: &Db<MemStorage>,
    parsed_files: impl Into<ParsedFiles>,
    compilation_units: Option<Vec<CompilationUnitKey>>,
) -> Result<CrateChange, TransformError> {
    compare_union_crate_and_structural_masks(db, parsed_files, compilation_units)?.write(db)
}

/// The same without writing it yet.
pub fn compare_union_crate_and_structural_masks(
    db: &Db<MemStorage>,
    parsed_files: impl Into<ParsedFiles>,
    compilation_units: Option<Vec<CompilationUnitKey>>,
) -> Result<CrateUpdate, TransformError> {
    let files: ParsedFiles = parsed_files.into();
    let context = files
        .context()
        .map_err(|e| TransformError::Transformation(e.to_string()))?;
    let (namespace, targets) = (context.namespace, context.targets.clone());
    let cfg = context.cfg.clone();

    let parsed_for_masks = files.graphs.clone();
    let (mut merged, trees) = ParsedCodeGraph::merge_targets(files)
        .map_err(|e| TransformError::Transformation(e.to_string()))?;
    let skipped_targets = std::mem::take(&mut merged.skipped_targets);
    let build_script_problem = merged.build_script_problem();
    let context = merged.crate_context.as_ref();
    let unread_files = context.map_or_else(Vec::new, |context| context.unread_files.clone());
    let unnamed_files = context.map_or_else(Vec::new, |context| context.unnamed_files.clone());
    let unread_items = merged.graph.unread_items.clone();
    let unused_files = merged.unused_files();
    let parsed = ParsedRows::new()?;
    write_graph(&parsed, merged, &trees)?;

    let mut keys = compilation_units.unwrap_or_else(|| {
        let dims = CompilationUnitDimensionRequest::from_env_or_default();
        if dims.target_triples.len() == 1
            && dims.profiles.len() == 1
            && dims.feature_sets.len() == 1
        {
            // Keep existing fast path shape for a single dimension tuple.
            compilation_unit_keys_for_targets(
                namespace,
                &targets,
                dims.target_triples
                    .first()
                    .cloned()
                    .unwrap_or_else(default_target_triple),
                dims.profiles
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "dev".to_string()),
                dims.feature_sets.first().cloned().unwrap_or_default(),
            )
        } else {
            syn_parser::compilation_unit::enumerate_compilation_unit_keys(
                namespace, &targets, &dims,
            )
        }
    });
    keys.retain(|key| {
        skipped_targets
            .iter()
            .all(|target| target.root != key.target_root)
    });
    let slices = build_structural_compilation_unit_slices(parsed_for_masks.clone(), &keys)
        .map_err(|e| TransformError::Transformation(e.to_string()))?;
    let partition = ParsedCodeGraph::partition_by_selected_roots(parsed_for_masks)
        .map_err(|e| TransformError::Transformation(e.to_string()))?;
    for slice in &slices {
        let merged_for_slice = partition
            .merge_for_root(&slice.key.target_root)
            .map_err(|e| TransformError::Transformation(e.to_string()))?;
        let active_cfg = ActiveCfg::from_compilation_unit_key(&slice.key)
            .map_err(|e| TransformError::Transformation(e.to_string()))?
            .with_script_of(&cfg);
        let cfg_refined = syn_parser::compilation_unit::filter_structural_slice_by_cfg(
            &merged_for_slice,
            slice,
            &active_cfg,
        );
        insert_structural_compilation_unit_slice(&parsed, &cfg_refined)?;
    }
    let mut update = compare_crate(db, parsed)?;
    update.change.skipped_targets = skipped_targets;
    update.change.build_script_problem = build_script_problem;
    update.change.unread_files = unread_files;
    update.change.unnamed_files = unnamed_files;
    update.change.unread_items = unread_items;
    update.change.unused_files = unused_files;
    Ok(update)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use cozo::{DataValue, Db, MemStorage, ScriptMutability};
    use ploke_test_utils::test_run_phases_and_collect;
    use syn_parser::compilation_unit::{
        build_structural_compilation_unit_slices, compilation_unit_key_from_target,
        default_target_triple, filter_structural_slice_by_cfg,
    };
    use syn_parser::discovery::TargetKind;
    use syn_parser::parser::ParsedCodeGraph;
    use syn_parser::parser::visitor::ActiveCfg;

    use crate::schema::create_schema_all;

    use super::transform_union_crate_and_structural_masks;

    #[test]
    fn persists_cfg_refined_masks_per_compilation_unit() {
        let db = Db::new(MemStorage::default()).expect("db");
        db.initialize().expect("init");
        create_schema_all(&db).expect("schema");

        let parsed_graphs = test_run_phases_and_collect("fixture_cfg_cu");
        let partition =
            ParsedCodeGraph::partition_by_selected_roots(parsed_graphs.clone()).expect("partition");
        let root = partition.selected_root_paths[0].clone();
        let ctx = parsed_graphs
            .iter()
            .find_map(|g| g.crate_context.as_ref())
            .expect("ctx");
        let key_with = compilation_unit_key_from_target(
            ctx.namespace,
            TargetKind::Lib,
            ctx.name.clone(),
            root.clone(),
            default_target_triple(),
            "dev".to_string(),
            vec!["foo".to_string()],
        );
        let key_without = compilation_unit_key_from_target(
            ctx.namespace,
            TargetKind::Lib,
            ctx.name.clone(),
            root,
            default_target_triple(),
            "dev".to_string(),
            vec![],
        );
        let keys = vec![key_with.clone(), key_without.clone()];

        transform_union_crate_and_structural_masks(&db, parsed_graphs.clone(), Some(keys.clone()))
            .expect("transform");

        let structural = build_structural_compilation_unit_slices(parsed_graphs.clone(), &keys)
            .expect("structural slices");
        let expected_counts = structural
            .iter()
            .map(|slice| {
                let partition = ParsedCodeGraph::partition_by_selected_roots(parsed_graphs.clone())
                    .expect("partition");
                let merged = partition
                    .merge_for_root(&slice.key.target_root)
                    .expect("merged");
                let refined = filter_structural_slice_by_cfg(
                    &merged,
                    slice,
                    &ActiveCfg::from_compilation_unit_key(&slice.key).expect("known target"),
                );
                (slice.cu_id, refined.enabled_node_ids.len() as i64)
            })
            .collect::<HashMap<_, _>>();

        let rows = db
            .run_script(
                "?[cu_id, node_id] := *compilation_unit_enabled_node{cu_id, node_id}",
                Default::default(),
                ScriptMutability::Immutable,
            )
            .expect("query");
        let mut observed_counts: HashMap<uuid::Uuid, i64> = HashMap::new();
        for row in rows.rows {
            let cu_id = match &row[0] {
                cozo::DataValue::Uuid(v) => v.0,
                other => panic!("expected uuid cu_id, got {other:?}"),
            };
            match &row[1] {
                DataValue::Uuid(_) => {
                    *observed_counts.entry(cu_id).or_insert(0) += 1;
                }
                other => panic!("expected uuid node_id, got {other:?}"),
            };
        }

        assert_eq!(observed_counts, expected_counts);
        assert!(expected_counts.contains_key(&key_with.compilation_unit_id()));
        assert!(expected_counts.contains_key(&key_without.compilation_unit_id()));
    }

    // The masks are built from the files of each target, also of tests, and a broken one has none.
    #[test]
    fn a_unit_with_a_test_enables_only_what_is_stored() {
        let dir = tempfile::tempdir().expect("temporary folder");
        let files = [
            (
                "Cargo.toml",
                "[package]\nname = \"units\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            ),
            (
                "src/lib.rs",
                "pub fn product() {}\n#[cfg(probed)]\npub fn probed() {}\n",
            ),
            (
                "build.rs",
                "fn main() { println!(\"cargo:rustc-cfg=probed\"); }\n",
            ),
            ("tests/good.rs", "mod common;\nfn good() {}\n"),
            ("tests/common/mod.rs", "pub fn help() {}\n"),
            ("tests/bad.rs", "fn broken( {}\n"),
            ("tests/unused/mod.rs", "fn unused() {}\n"),
        ];
        for (file, text) in files {
            let file = dir.path().join(file);
            std::fs::create_dir_all(file.parent().expect("a folder")).expect("folder");
            std::fs::write(file, text).expect("source file");
        }
        let done = std::process::Command::new("cargo")
            .args(["check", "--offline", "--lib"])
            .current_dir(dir.path())
            .env_remove("RUSTFLAGS")
            .output()
            .expect("cargo runs");
        assert!(done.status.success(), "{done:?}");
        let mut parsed =
            syn_parser::try_run_phases_union_for_crate(dir.path()).expect("the package parses");
        let files = parsed.extract_parsed_graphs_for_masks().expect("files");
        let units = parsed.extract_compilation_units();

        let db = Db::new(MemStorage::default()).expect("db");
        db.initialize().expect("init");
        create_schema_all(&db).expect("schema");
        let change = transform_union_crate_and_structural_masks(&db, files, units)
            .expect("the package is stored");
        assert_eq!(change.skipped_targets.len(), 1);

        let query = "?[root, name] := *compilation_unit{id: cu_id, target_root: root},
            *compilation_unit_enabled_node{cu_id, node_id}, *function{id: node_id, name @ 'NOW'}";
        let rows = db.run_script(query, Default::default(), ScriptMutability::Immutable);
        let rows = rows.expect("query").rows;
        let mut enabled: Vec<_> = rows
            .iter()
            .map(|row| {
                let root = row[0].get_str().expect("a path");
                let root = root.rsplit('/').next().unwrap_or_default();
                (
                    root.to_string(),
                    row[1].get_str().expect("a name").to_string(),
                )
            })
            .collect();
        enabled.sort();
        let expected = [
            ("good.rs", "good"),
            ("good.rs", "help"),
            ("lib.rs", "probed"),
            ("lib.rs", "product"),
        ];
        assert_eq!(
            enabled,
            expected.map(|(root, name)| (root.to_string(), name.to_string()))
        );
    }
}
