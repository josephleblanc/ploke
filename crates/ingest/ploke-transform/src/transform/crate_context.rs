use ploke_core::file_hash::{InputsHash, ParsedHash};
use std::path::PathBuf;
use tracing::instrument;

use syn_parser::discovery::CrateContext;

use crate::schema::crate_node::{BuildScriptSchema, CrateContextSchema};

use super::*;

/// Transforms a CrateContext into a node in the database using CrateContextSchema
#[instrument(skip_all)]
pub(super) fn transform_crate_context(
    db: &impl PutRow,
    crate_context: CrateContext,
) -> Result<(), TransformError> {
    let schema = &CrateContextSchema::SCHEMA;
    let crate_params = process_crate_context(&crate_context, schema)?;

    db.put_row(schema.relation, crate_params)
}

fn process_crate_context(
    ctx: &CrateContext,
    schema: &CrateContextSchema,
) -> Result<BTreeMap<String, DataValue>, TransformError> {
    let root_file = cozo_file(&ctx.root_path)?;

    // A name that is no text can only be one that no `mod` line has. `is_crate_current` then finds no such file.
    let files = ctx.files.iter().map(|file| file.to_string_lossy());
    let cozo_files = files.map(|file| DataValue::from(&*file)).collect();

    let ctx_params = BTreeMap::from([
        (
            schema.id().to_string(),
            DataValue::Uuid(cozo::UuidWrapper(ctx.namespace)),
        ),
        (
            schema.name().to_string(),
            DataValue::from(ctx.name.as_str()),
        ),
        (schema.version().to_string(), cozo_string(&ctx.version)),
        (
            schema.namespace().to_string(),
            DataValue::Uuid(cozo::UuidWrapper(ctx.namespace)),
        ),
        (schema.root_path().to_string(), DataValue::from(root_file)),
        (schema.files().to_string(), DataValue::List(cozo_files)),
        (
            schema.inputs_hash().to_string(),
            stored_inputs_hash(ctx.inputs_hash)
                .map_or(DataValue::Null, |hash| DataValue::Bytes(hash.0.to_vec())),
        ),
    ]);

    Ok(ctx_params)
}

/// `undecided`: see `ParsedCodeGraph::undecided_cfgs`.
pub(super) fn transform_build_script(
    db: &impl PutRow,
    crate_context: &CrateContext,
    undecided: &BTreeSet<String>,
) -> Result<(), TransformError> {
    let Some(script) = &crate_context.build_script else {
        return Ok(());
    };
    let schema = &BuildScriptSchema::SCHEMA;
    let run = script.run();
    let settings = run.into_iter().flat_map(|run| &run.settings);
    let settings = settings.map(|setting| DataValue::from(setting.to_string()));
    let output = run.map(|run| cozo_file(&run.output)).transpose()?;
    let out_dir = run.map(|run| cozo_file(&run.out_dir)).transpose()?;
    let undecided = undecided.iter().map(|name| cozo_string(name));
    let row = BTreeMap::from([
        (
            schema.id().to_string(),
            DataValue::Uuid(cozo::UuidWrapper(crate_context.namespace)),
        ),
        (schema.state().to_string(), script.kind_str().into()),
        (
            schema.problem().to_string(),
            text_or_null(&script.problem()),
        ),
        (
            schema.settings().to_string(),
            DataValue::List(settings.collect()),
        ),
        (
            schema.undecided().to_string(),
            DataValue::List(undecided.collect()),
        ),
        (
            schema.output().to_string(),
            output.map_or(DataValue::Null, DataValue::from),
        ),
        (
            schema.out_dir().to_string(),
            out_dir.map_or(DataValue::Null, DataValue::from),
        ),
    ]);
    db.put_row(schema.relation, row)
}

/// The hash stored with a crate: of its files, and of the code that turned them into rows.
pub fn stored_inputs_hash(inputs: Option<InputsHash>) -> Option<ParsedHash> {
    let hash = inputs?;
    Some(hash.read_by(env!("INGEST_CODE_HASH")))
}

#[allow(clippy::ptr_arg)]
fn cozo_file(file: &PathBuf) -> Result<&str, TransformError> {
    let f = file
        .as_os_str()
        .to_str()
        .ok_or_else(|| TransformError::Transformation("Could not parse root file".to_string()))?;
    Ok(f)
}

fn cozo_string(s: &str) -> DataValue {
    DataValue::from(s)
}

#[cfg(test)]
mod test {
    use cozo::{Db, MemStorage};
    use ploke_test_utils::test_run_phases_and_collect;
    use syn_parser::parser::ParsedCodeGraph;

    use crate::schema::crate_node::CrateContextSchema;

    use super::transform_crate_context;

    #[test]
    fn test_transform_crate_context() -> Result<(), Box<dyn std::error::Error>> {
        let _ = env_logger::builder()
            .is_test(true)
            .format_timestamp(None) // Disable timestamps
            .try_init();

        // Setup printable nodes
        let successful_graphs = test_run_phases_and_collect("fixture_nodes");
        let merged = ParsedCodeGraph::merge_new(successful_graphs).expect("Failed to merge graph");

        let db = Db::new(MemStorage::default()).expect("Failed to create database");
        db.initialize().expect("Failed to initialize database");

        // create and insert union schema
        CrateContextSchema::create_and_insert_schema(&db)?;

        let crate_ctx = merged
            .crate_context
            .expect("Crate context should be preserved in main graph");

        transform_crate_context(&db, crate_ctx)?;
        Ok(())
    }
}
