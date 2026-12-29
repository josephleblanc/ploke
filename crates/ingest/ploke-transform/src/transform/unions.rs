use crate::schema::primary_nodes_multi::UnionNodeSchema;
use tracing::instrument;

use crate::{macro_traits::CommonFields, schema::secondary_nodes::FieldNodeSchema};

use super::{secondary_nodes::process_fields, *};

#[instrument(skip_all)]
pub(super) fn transform_unions(
    db: &impl PutRow,
    unions: Vec<UnionNode>,
    parents: &Parents,
) -> Result<(), TransformError> {
    // union->onion (rust keywords)
    for onion in unions.into_iter() {
        let union_any_id = onion.any_id();
        // let schema = &FUNCTION_NODE_SCHEMA;
        let schema = &UnionNodeSchema::SCHEMA;
        let mut onion_params = onion.cozo_btree();

        onion_params.insert(
            schema.module_id().to_string(),
            parents.module_of(onion.id.to_pid())?,
        );
        db.put_row(schema.relation, onion_params)?;

        let field_schema = &FieldNodeSchema::SCHEMA;
        // Add function parameters
        for (i, field) in onion.fields.iter().enumerate() {
            let field_params = process_fields(union_any_id, field_schema, i, field);
            db.put_row(field_schema.relation, field_params)?;
            put_attributes(db, field.id.as_any(), &field.attributes)?;
        }

        // Add generic parameters
        for (i, generic_param) in onion.generic_params.into_iter().enumerate() {
            let (table, row) = process_generic_params(union_any_id, i as i64, generic_param);
            db.put_row(table, row)?;
        }

        // Add attributes
        let attr_schema = AttributeNodeSchema::SCHEMA;
        for (i, attr) in onion.attributes.iter().enumerate() {
            let attr_params = process_attributes(onion.id.as_any(), i, attr);

            db.put_row(attr_schema.relation, attr_params)?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod test {
    use cozo::{Db, MemStorage};
    use ploke_test_utils::test_run_phases_and_collect;
    use syn_parser::parser::{
        ParsedCodeGraph,
        nodes::{TypeDefNode, UnionNode},
    };

    use crate::schema::{
        create_and_insert_generic_schema,
        primary_nodes::UnionNodeSchema,
        secondary_nodes::{AttributeNodeSchema, FieldNodeSchema},
    };

    use super::transform_unions;

    #[test]
    fn test_transform_unions() -> Result<(), Box<dyn std::error::Error>> {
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

        // create and insert union schema
        UnionNodeSchema::create_and_insert_schema(&db)?;
        // create and insert attribute schema
        AttributeNodeSchema::create_and_insert_schema(&db)?;
        // create and insert generic schema
        create_and_insert_generic_schema(&db)?;
        // create and insert field schema
        FieldNodeSchema::create_and_insert_schema(&db)?;

        let mut union_nodes: Vec<UnionNode> = Vec::new();
        for union_node in merged.graph.defined_types.into_iter() {
            if let TypeDefNode::Union(onion) = union_node {
                union_nodes.push(onion);
            }
        }
        transform_unions(&db, union_nodes, &parents)?;
        Ok(())
    }
}
