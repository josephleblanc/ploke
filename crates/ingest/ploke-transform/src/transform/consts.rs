use crate::schema::primary_nodes_multi::ConstNodeSchema;
use tracing::instrument;

use crate::macro_traits::CommonFields;

use super::*;

/// Transforms value nodes into the values relation
#[instrument(skip_all)]
pub(super) fn transform_consts(
    db: &impl PutRow,
    consts: Vec<ConstNode>,
    parents: &Parents,
) -> Result<(), TransformError> {
    for consta in consts.into_iter() {
        let schema = &ConstNodeSchema::SCHEMA;
        let mut consta_params = consta.cozo_btree();

        let value_cozo = consta
            .value
            .map_or(DataValue::Null, |v| DataValue::Str(v.into()));
        let cozo_ty_id = consta.type_id.to_cozo_uuid();

        consta_params.insert(schema.value().to_string(), value_cozo);
        consta_params.insert(schema.ty_id().to_string(), cozo_ty_id);

        consta_params.insert(
            schema.module_id().to_string(),
            parents.module_of(consta.id.to_pid())?,
        );
        db.put_row(schema.relation, consta_params)?;

        // Add attributes
        let attr_schema = AttributeNodeSchema::SCHEMA;
        for (i, attr) in consta.attributes.iter().enumerate() {
            let attr_params = process_attributes(consta.id.as_any(), i, attr);

            db.put_row(attr_schema.relation, attr_params)?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {

    use cozo::{Db, MemStorage};
    use ploke_test_utils::test_run_phases_and_collect;
    use syn_parser::parser::ParsedCodeGraph;

    use crate::{
        error::TransformError,
        schema::{primary_nodes::ConstNodeSchema, secondary_nodes::AttributeNodeSchema},
    };

    use super::transform_consts;
    #[test]
    fn test_transform_consts() -> Result<(), Box<TransformError>> {
        // init_test_tracing(Level::TRACE);
        // let _ = env_logger::builder()
        //     .is_test(true)
        //     .format_timestamp(None) // Disable timestamps
        //     .try_init();

        // Setup printable nodes
        let successful_graphs = test_run_phases_and_collect("fixture_nodes");
        let merged = ParsedCodeGraph::merge_new(successful_graphs).expect("Failed to merge graph");
        let parents = super::Parents::new(&merged.graph.relations)?;

        let db = Db::new(MemStorage::default()).expect("Failed to create database");
        db.initialize().expect("Failed to initialize database");

        let const_schema = ConstNodeSchema::SCHEMA;
        tracing::info!("identity script:\n{}", const_schema.script_identity());
        tracing::info!("create script:\n{}", const_schema.script_create());
        const_schema.create_and_insert(&db).inspect_err(|e| {
            tracing::error!("{e}");
        })?;

        let attribute_schema = &AttributeNodeSchema::SCHEMA;
        attribute_schema.create_and_insert(&db)?;

        // transform and insert impls into cozo
        transform_consts(&db, merged.graph.consts, &parents)?;

        Ok(())
    }
}
