use crate::schema::primary_nodes_multi::TypeAliasNodeSchema;
use tracing::instrument;

use crate::macro_traits::CommonFields;

use super::*;

#[instrument(skip_all)]
pub(super) fn transform_type_aliases(
    db: &impl PutRow,
    type_aliases: Vec<TypeAliasNode>,
    parents: &Parents,
) -> Result<(), TransformError> {
    for type_alias in type_aliases.into_iter() {
        // let schema = &FUNCTION_NODE_SCHEMA;
        let schema = &TypeAliasNodeSchema::SCHEMA;
        let mut type_alias_params = type_alias.cozo_btree();

        let cozo_ty_id = type_alias.type_id.to_cozo_uuid();

        type_alias_params.insert(schema.ty_id().to_string(), cozo_ty_id);

        type_alias_params.insert(
            schema.module_id().to_string(),
            parents.module_of(type_alias.id.to_pid())?,
        );
        db.put_row(schema.relation, type_alias_params)?;

        put_generic_params(db, type_alias.id.as_any(), type_alias.generic_params)?;

        // Add attributes
        let attr_schema = AttributeNodeSchema::SCHEMA;
        for (i, attr) in type_alias.attributes.iter().enumerate() {
            let attr_params = process_attributes(type_alias.id.as_any(), i, attr);

            db.put_row(attr_schema.relation, attr_params)?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {

    use cozo::{Db, MemStorage};
    use ploke_test_utils::test_run_phases_and_collect;
    use syn_parser::parser::{
        ParsedCodeGraph,
        nodes::{TypeAliasNode, TypeDefNode},
    };

    use crate::schema::{
        create_and_insert_generic_schema, primary_nodes::TypeAliasNodeSchema,
        secondary_nodes::AttributeNodeSchema,
    };

    use super::transform_type_aliases;
    #[test]
    fn test_transform_type_aliases() -> Result<(), Box<dyn std::error::Error>> {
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
        TypeAliasNodeSchema::create_and_insert_schema(&db)?;

        // transform and insert impls into cozo
        let graph = merged.graph;
        let type_alias_nodes: Vec<TypeAliasNode> = graph
            .defined_types
            .into_iter()
            .filter_map(|node| match node {
                TypeDefNode::TypeAlias(node) => Some(node),
                _ => None,
            })
            .collect();
        transform_type_aliases(&db, type_alias_nodes, &parents)?;

        Ok(())
    }
}
