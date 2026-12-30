use crate::schema::primary_nodes_multi::TraitNodeSchema;
use tracing::instrument;

use crate::{
    macro_traits::CommonFields,
    transform::impls::{put_method, transform_assoc_consts, transform_assoc_types},
};

use super::*;

#[instrument(skip_all)]
pub(super) fn transform_traits(
    db: &impl PutRow,
    traits: Vec<TraitNode>,
    parents: &Parents,
) -> Result<(), TransformError> {
    // ANCHOR: transform_traits_methods
    // trait->trayt (rust keywords)
    for trayt in traits.into_iter() {
        // let schema = &FUNCTION_NODE_SCHEMA;
        let schema = &TraitNodeSchema::SCHEMA;
        let trayt_any_id = trayt.id.as_any();
        let mut trayt_params = trayt.cozo_btree();

        // Add attributes
        let attr_schema = AttributeNodeSchema::SCHEMA;
        for (i, attr) in trayt.attributes.iter().enumerate() {
            let attr_params = process_attributes(trayt.id.as_any(), i, attr);

            db.put_row(attr_schema.relation, attr_params)?;
        }

        let mut method_ids: Vec<DataValue> = Vec::new();
        for method in trayt.methods.into_iter() {
            method_ids.push(method.cozo_id());
            put_method(db, trayt_any_id, method)?;
        }
        transform_assoc_consts(db, trayt.id.into(), trayt.assoc_consts)?;
        transform_assoc_types(db, trayt.id.into(), trayt.assoc_types)?;
        put_generic_params(db, trayt_any_id, trayt.generic_params)?;
        let cozo_methods = if method_ids.is_empty() {
            DataValue::Null
        } else {
            DataValue::List(method_ids)
        };
        trayt_params.insert(schema.methods().to_string(), cozo_methods);
        trayt_params.insert(schema.is_unsafe().to_string(), trayt.is_unsafe.into());
        trayt_params.insert(schema.is_auto().to_string(), trayt.is_auto.into());
        trayt_params.insert(
            schema.module_id().to_string(),
            parents.module_of(trayt.id.to_pid())?,
        );
        db.put_row(schema.relation, trayt_params)?;
    }

    Ok(())
    // ANCHOR_END: transform_traits_methods
}

#[cfg(test)]
mod tests {

    use cozo::{Db, MemStorage};
    use ploke_test_utils::test_run_phases_and_collect;
    use syn_parser::parser::ParsedCodeGraph;

    use crate::schema::{
        assoc_nodes::{AssocConstNodeSchema, AssocTypeNodeSchema, MethodNodeSchema},
        create_and_insert_generic_schema,
        primary_nodes::TraitNodeSchema,
        secondary_nodes::{AttributeNodeSchema, ParamNodeSchema},
    };

    use super::transform_traits;
    #[test]
    fn test_transform_traits() -> Result<(), Box<dyn std::error::Error>> {
        let _ = env_logger::builder()
            .is_test(true)
            .format_timestamp(None) // Disable timestamps
            .try_init();

        // Setup printable nodes
        let successful_graphs = test_run_phases_and_collect("fixture_nodes");
        let merged = ParsedCodeGraph::merge_new(successful_graphs).expect("Failed to merge graph");
        let parents = super::Parents::new(&merged.graph.relations)?;

        let db = Db::new(MemStorage::default()).expect("Failed to create database");
        db.initialize().expect("Failed to initialize database");

        // create and insert attribute schema
        AttributeNodeSchema::create_and_insert_schema(&db)?;
        create_and_insert_generic_schema(&db)?;
        ParamNodeSchema::create_and_insert_schema(&db)?;
        // create and insert method schema
        MethodNodeSchema::create_and_insert_schema(&db)?;
        AssocConstNodeSchema::create_and_insert_schema(&db)?;
        AssocTypeNodeSchema::create_and_insert_schema(&db)?;
        // create and insert trait schema
        TraitNodeSchema::create_and_insert_schema(&db)?;

        // transform and insert impls into cozo
        transform_traits(&db, merged.graph.traits, &parents)?;

        Ok(())
    }
}
