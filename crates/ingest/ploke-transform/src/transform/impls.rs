use crate::schema::primary_nodes_multi::ImplNodeSchema;
use tracing::instrument;

use crate::{
    macro_traits::CommonFields,
    schema::assoc_nodes::{AssocConstNodeSchema, AssocTypeNodeSchema, MethodNodeSchema},
    schema::secondary_nodes::ParamNodeSchema,
};

use super::*;

/// Transforms impl nodes into the impls relation
#[instrument(skip_all)]
pub(super) fn transform_impls(
    db: &impl PutRow,
    impls: Vec<ImplNode>,
) -> Result<(), TransformError> {
    // ANCHOR: transform_impls_methods
    for imple in impls.into_iter() {
        let imple_any_id = imple.any_id();
        // let schema = &FUNCTION_NODE_SCHEMA;
        let schema = &ImplNodeSchema::SCHEMA;
        let mut imple_params: BTreeMap<String, DataValue> = process_impl(&imple);

        // Add enum variants
        // using vec for now, switch to iterator later.
        let mut method_ids: Vec<DataValue> = Vec::new();
        for method in imple.methods.into_iter() {
            method_ids.push(method.cozo_id());
            put_method(db, imple_any_id, method)?;
        }

        transform_assoc_consts(db, imple.id.into(), imple.assoc_consts)?;
        transform_assoc_types(db, imple.id.into(), imple.assoc_types)?;

        imple_params.insert(schema.methods().to_string(), DataValue::List(method_ids));
        db.put_row(schema.relation, imple_params)?;

        // Add generic parameters
        for (i, generic_param) in imple.generic_params.into_iter().enumerate() {
            let (table, row) = process_generic_params(imple_any_id, i as i64, generic_param);
            db.put_row(table, row)?;
        }

        // TODO: Add attributes
        //
        // let attr_schema = AttributeNodeSchema::SCHEMA;
        // for (i, attr) in imple.attributes.iter().enumerate() {
        //     let attr_params = process_attributes(imple.id.as_any(), i, attr);
        //
        //     let script = attr_schema.script_put(&attr_params);
        //     tracing::trace!("  {} {} {:?}", "attr put:".log_step(), script, attr_params);
        //     db.run_script(&script, attr_params, ScriptMutability::Mutable)?;
        // }
    }
    Ok(())
    // ANCHOR_END: transform_impls_methods
}

fn process_impl(imple: &ImplNode) -> BTreeMap<String, DataValue> {
    let cozo_id = imple.id.as_any().to_cozo_uuid();
    let cozo_self_ty = imple.self_type.to_cozo_uuid();

    let span_start = DataValue::Num(Num::Int(imple.span.0 as i64));
    let span_end = DataValue::Num(Num::Int(imple.span.1 as i64));
    let cozo_span = DataValue::List(Vec::from([span_start, span_end]));

    let cozo_trait_id_ty = imple
        .trait_type
        .map_or(DataValue::Null, |t| t.to_cozo_uuid());
    let cfgs_vec: Vec<DataValue> = imple
        .cfgs
        .iter()
        .map(|s| DataValue::from(s.as_str()))
        .collect();
    let cozo_cfgs = DataValue::List(cfgs_vec);

    let schema = ImplNodeSchema::SCHEMA;
    BTreeMap::from([
        (schema.id().to_string(), cozo_id),
        (
            schema.is_negative().to_string(),
            DataValue::Bool(imple.is_negative),
        ),
        (schema.self_type().to_string(), cozo_self_ty),
        (schema.span().to_string(), cozo_span),
        (schema.trait_type().to_string(), cozo_trait_id_ty),
        (schema.cfgs().to_string(), cozo_cfgs),
    ])
}

/// Stores a method of an impl or a trait, with its parameters, generic parameters and attributes.
pub(super) fn put_method(
    db: &impl PutRow,
    owner_id: AnyNodeId,
    method: MethodNode,
) -> Result<(), TransformError> {
    let method_id = method.id.as_any();
    let param_schema = &ParamNodeSchema::SCHEMA;
    for (i, param) in method.parameters.iter().enumerate() {
        let row = process_params(method_id, param_schema, i, param);
        db.put_row(param_schema.relation, row)?;
    }
    put_attributes(db, method_id, &method.attributes)?;
    put_generic_params(db, method_id, method.generic_params.clone())?;
    let relation = MethodNodeSchema::SCHEMA.relation;
    db.put_row(relation, process_methods(owner_id, method))
}

fn process_methods(imple_any_id: AnyNodeId, method: MethodNode) -> BTreeMap<String, DataValue> {
    let schema = &MethodNodeSchema::SCHEMA;
    let mut params = method.cozo_btree();
    let cozo_body = method
        .body
        .as_ref()
        .map(|s| DataValue::from(s.as_str()))
        .unwrap_or(DataValue::Null);
    params.insert(schema.body().to_string(), cozo_body);
    params.insert(schema.owner_id().to_string(), imple_any_id.to_cozo_uuid());
    params
}

/// Stores the consts of one impl or trait.
pub(super) fn transform_assoc_consts(
    db: &impl PutRow,
    owner: AssociatedItemOwnerId,
    consts: Vec<AssocConstNode>,
) -> Result<(), TransformError> {
    let schema = &AssocConstNodeSchema::SCHEMA;
    for node in consts {
        let mut params = node.cozo_btree();
        let value = node
            .value
            .as_deref()
            .map_or(DataValue::Null, DataValue::from);
        params.insert(schema.value().to_string(), value);
        params.insert(schema.ty_id().to_string(), node.type_id.to_cozo_uuid());
        params.insert(schema.owner_id().to_string(), owner.as_any().to_cozo_uuid());
        db.put_row(schema.relation, params)?;
        put_attributes(db, node.id.as_any(), &node.attributes)?;
    }
    Ok(())
}

/// Stores the types of one impl or trait.
pub(super) fn transform_assoc_types(
    db: &impl PutRow,
    owner: AssociatedItemOwnerId,
    types: Vec<AssocTypeNode>,
) -> Result<(), TransformError> {
    let schema = &AssocTypeNodeSchema::SCHEMA;
    for node in types {
        let mut params = node.cozo_btree();
        let ty_id = node.type_id.map_or(DataValue::Null, |id| id.to_cozo_uuid());
        params.insert(schema.ty_id().to_string(), ty_id);
        params.insert(schema.owner_id().to_string(), owner.as_any().to_cozo_uuid());
        db.put_row(schema.relation, params)?;
        put_attributes(db, node.id.as_any(), &node.attributes)?;
        put_generic_params(db, node.id.as_any(), node.generic_params)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{
        schema::{
            assoc_nodes::{AssocConstNodeSchema, AssocTypeNodeSchema, MethodNodeSchema},
            create_and_insert_generic_schema,
            primary_nodes::ImplNodeSchema,
            secondary_nodes::{AttributeNodeSchema, ParamNodeSchema},
        },
        transform::impls::transform_impls,
    };
    use cozo::{Db, MemStorage};
    use ploke_test_utils::test_run_phases_and_collect;
    use syn_parser::parser::ParsedCodeGraph;

    #[test]
    fn test_transform_impls() -> Result<(), Box<dyn std::error::Error>> {
        let _ = env_logger::builder()
            .is_test(true)
            .format_timestamp(None) // Disable timestamps
            .try_init();

        // Setup printable nodes
        let successful_graphs = test_run_phases_and_collect("fixture_nodes");
        let merged = ParsedCodeGraph::merge_new(successful_graphs).expect("Failed to merge graph");

        let db = Db::new(MemStorage::default()).expect("Failed to create database");
        db.initialize().expect("Failed to initialize database");

        // create and insert attribute schema
        AttributeNodeSchema::create_and_insert_schema(&db)?;
        // create and insert generic schema
        create_and_insert_generic_schema(&db)?;
        ParamNodeSchema::create_and_insert_schema(&db)?;
        // create and insert method schema
        MethodNodeSchema::create_and_insert_schema(&db)?;
        AssocConstNodeSchema::create_and_insert_schema(&db)?;
        AssocTypeNodeSchema::create_and_insert_schema(&db)?;
        // create and insert impl schema
        ImplNodeSchema::create_and_insert_schema(&db)?;

        // transform and insert impls into cozo
        transform_impls(&db, merged.graph.impls)?;

        Ok(())
    }
}
