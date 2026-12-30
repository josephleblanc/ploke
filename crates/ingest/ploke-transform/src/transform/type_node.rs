use syn_parser::parser::type_nodes::ParamNames;
use tracing::instrument;

use crate::schema::types::*;

use super::*;

#[instrument(skip_all)]
pub(super) fn transform_types(
    db: &impl PutRow,
    type_nodes: Vec<TypeNode>,
) -> Result<(), TransformError> {
    for type_node in type_nodes {
        let (table, row) = match &type_node {
            TypeNode::Named(node) => {
                let schema = NamedTypeSchema::SCHEMA;
                let cozo_path = DataValue::List(
                    node.path
                        .iter()
                        .map(|segment| DataValue::Str(segment.into()))
                        .collect(),
                );
                let params = BTreeMap::from([
                    (schema.type_id().to_string(), type_node.id().to_cozo_uuid()),
                    (schema.path().to_string(), cozo_path),
                ]);
                (schema.relation, params)
            }
            TypeNode::Reference(node) => {
                let schema = ReferenceTypeSchema::SCHEMA;
                let cozo_lifetime = node
                    .lifetime
                    .as_ref()
                    .map(|lifetime| DataValue::Str(lifetime.into()))
                    .unwrap_or(DataValue::Null);
                let params = BTreeMap::from([
                    (schema.type_id().to_string(), type_node.id().to_cozo_uuid()),
                    (schema.lifetime().to_string(), cozo_lifetime),
                    (
                        schema.is_mutable().to_string(),
                        DataValue::Bool(node.is_mutable),
                    ),
                    (
                        schema.references_type().to_string(),
                        node.referenced.to_cozo_uuid(),
                    ),
                ]);
                (schema.relation, params)
            }
            TypeNode::Slice(node) => {
                let schema = SliceTypeSchema::SCHEMA;
                let params = BTreeMap::from([
                    (schema.type_id().to_string(), type_node.id().to_cozo_uuid()),
                    (
                        schema.element_type().to_string(),
                        node.element.to_cozo_uuid(),
                    ),
                ]);
                (schema.relation, params)
            }
            TypeNode::Array(node) => {
                let schema = ArrayTypeSchema::SCHEMA;
                let params = BTreeMap::from([
                    (schema.type_id().to_string(), type_node.id().to_cozo_uuid()),
                    (
                        schema.element_type().to_string(),
                        node.element.to_cozo_uuid(),
                    ),
                    (
                        schema.length().to_string(),
                        DataValue::from(node.length.as_str()),
                    ),
                ]);
                (schema.relation, params)
            }
            TypeNode::Tuple(node) => {
                let schema = TupleTypeSchema::SCHEMA;
                let params = BTreeMap::from([
                    (schema.type_id().to_string(), type_node.id().to_cozo_uuid()),
                    (
                        schema.element_types().to_string(),
                        cozo_type_list(node.elements.iter().copied()),
                    ),
                ]);
                (schema.relation, params)
            }
            TypeNode::Function(node) => {
                let schema = FunctionTypeSchema::SCHEMA;
                let cozo_abi = node
                    .abi
                    .as_ref()
                    .map(|abi| DataValue::Str(abi.into()))
                    .unwrap_or(DataValue::Null);
                let ParamNames {
                    parameters,
                    variadic,
                } = &node.names;
                let text = |name: &Option<String>| {
                    name.as_deref().map_or(DataValue::Null, DataValue::from)
                };
                let params = BTreeMap::from([
                    (
                        schema.param_names().to_string(),
                        DataValue::List(parameters.iter().map(text).collect()),
                    ),
                    (schema.variadic_name().to_string(), text(variadic)),
                    (
                        schema.for_lifetimes().to_string(),
                        cozo_names(&node.for_lifetimes),
                    ),
                    (
                        schema.is_variadic().to_string(),
                        DataValue::Bool(node.is_variadic),
                    ),
                    (schema.type_id().to_string(), type_node.id().to_cozo_uuid()),
                    (
                        schema.is_unsafe().to_string(),
                        DataValue::Bool(node.is_unsafe),
                    ),
                    (
                        schema.is_extern().to_string(),
                        DataValue::Bool(node.is_extern),
                    ),
                    (schema.abi().to_string(), cozo_abi),
                ]);
                (schema.relation, params)
            }
            TypeNode::Never(_) => {
                let schema = NeverTypeSchema::SCHEMA;
                let params =
                    BTreeMap::from([(schema.type_id().to_string(), type_node.id().to_cozo_uuid())]);
                (schema.relation, params)
            }
            TypeNode::Inferred(_) => {
                let schema = InferredTypeSchema::SCHEMA;
                let params =
                    BTreeMap::from([(schema.type_id().to_string(), type_node.id().to_cozo_uuid())]);
                (schema.relation, params)
            }
            TypeNode::RawPointer(node) => {
                let schema = RawPointerTypeSchema::SCHEMA;
                let params = BTreeMap::from([
                    (schema.type_id().to_string(), type_node.id().to_cozo_uuid()),
                    (
                        schema.is_mutable().to_string(),
                        DataValue::Bool(node.is_mutable),
                    ),
                    (schema.points_to().to_string(), node.pointee.to_cozo_uuid()),
                ]);
                (schema.relation, params)
            }
            TypeNode::TraitObject(node) => {
                let schema = TraitObjectTypeSchema::SCHEMA;
                let params = BTreeMap::from([
                    (schema.lifetimes().to_string(), cozo_names(&node.lifetimes)),
                    (schema.type_id().to_string(), type_node.id().to_cozo_uuid()),
                    (
                        schema.dyn_token().to_string(),
                        DataValue::Bool(node.dyn_token),
                    ),
                    (
                        schema.trait_bounds().to_string(),
                        cozo_type_list(node.bounds.iter().map(|bound| bound.trait_ref)),
                    ),
                ]);
                (schema.relation, params)
            }
            TypeNode::ImplTrait(node) => {
                let schema = ImplTraitTypeSchema::SCHEMA;
                let params = BTreeMap::from([
                    (
                        schema.captures().to_string(),
                        node.captures.as_deref().map_or(DataValue::Null, cozo_names),
                    ),
                    (schema.lifetimes().to_string(), cozo_names(&node.lifetimes)),
                    (schema.type_id().to_string(), type_node.id().to_cozo_uuid()),
                    (
                        schema.trait_bounds().to_string(),
                        cozo_type_list(node.bounds.iter().map(|bound| bound.trait_ref)),
                    ),
                ]);
                (schema.relation, params)
            }
            TypeNode::TraitRef(node) => {
                let schema = TraitRefTypeSchema::SCHEMA;
                let cozo_path = DataValue::List(
                    node.path
                        .iter()
                        .map(|segment| DataValue::Str(segment.into()))
                        .collect(),
                );
                let params = BTreeMap::from([
                    (schema.type_id().to_string(), type_node.id().to_cozo_uuid()),
                    (schema.path().to_string(), cozo_path),
                ]);
                (schema.relation, params)
            }
            TypeNode::Paren(node) => {
                let schema = ParenTypeSchema::SCHEMA;
                let params = BTreeMap::from([
                    (schema.type_id().to_string(), type_node.id().to_cozo_uuid()),
                    (schema.inner_type().to_string(), node.inner.to_cozo_uuid()),
                ]);
                (schema.relation, params)
            }
            TypeNode::Macro(node) => {
                let schema = MacroTypeSchema::SCHEMA;
                let params = BTreeMap::from([
                    (schema.type_id().to_string(), type_node.id().to_cozo_uuid()),
                    (
                        schema.name().to_string(),
                        DataValue::Str((&node.name).into()),
                    ),
                    (
                        schema.tokens().to_string(),
                        DataValue::Str((&node.tokens).into()),
                    ),
                    (
                        schema.brackets().to_string(),
                        DataValue::from(node.brackets.as_str()),
                    ),
                ]);
                (schema.relation, params)
            }
        };

        db.put_row(table, row)?;
    }

    Ok(())
}

fn cozo_type_list<T>(ids: impl IntoIterator<Item = T>) -> DataValue
where
    T: ToCozoUuid,
{
    DataValue::List(ids.into_iter().map(ToCozoUuid::to_cozo_uuid).collect())
}

fn cozo_names(names: &[String]) -> DataValue {
    DataValue::List(names.iter().map(|name| name.as_str().into()).collect())
}
