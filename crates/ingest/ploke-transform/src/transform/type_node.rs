use tracing::instrument;

use crate::schema::edges::int_list;
use crate::schema::types::*;
use syn_parser::parser::type_nodes::{
    ConstText, LifetimeName, PathPart, SegmentArguments, TypePath,
};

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
                let params = BTreeMap::from([
                    (schema.type_id().to_string(), type_node.id().to_cozo_uuid()),
                    (schema.path().to_string(), cozo_path(&node.path)),
                    (
                        schema.global().to_string(),
                        DataValue::Bool(node.path.global),
                    ),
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
                let cozo_size = node.size.as_ref().map_or(DataValue::Null, |size| {
                    size.parse::<i64>()
                        .map_or(DataValue::Null, |parsed| DataValue::Num(Num::Int(parsed)))
                });
                let params = BTreeMap::from([
                    (schema.type_id().to_string(), type_node.id().to_cozo_uuid()),
                    (
                        schema.element_type().to_string(),
                        node.element.to_cozo_uuid(),
                    ),
                    (schema.size().to_string(), cozo_size),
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
                let params = BTreeMap::from([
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
                    (schema.type_id().to_string(), type_node.id().to_cozo_uuid()),
                    (
                        schema.dyn_token().to_string(),
                        DataValue::Bool(node.dyn_token),
                    ),
                    (
                        schema.trait_bounds().to_string(),
                        cozo_type_list(node.bounds.iter().copied()),
                    ),
                ]);
                (schema.relation, params)
            }
            TypeNode::ImplTrait(node) => {
                let schema = ImplTraitTypeSchema::SCHEMA;
                let params = BTreeMap::from([
                    (schema.type_id().to_string(), type_node.id().to_cozo_uuid()),
                    (
                        schema.trait_bounds().to_string(),
                        cozo_type_list(node.bounds.iter().copied()),
                    ),
                ]);
                (schema.relation, params)
            }
            TypeNode::TraitBound(node) => {
                let schema = TraitBoundTypeSchema::SCHEMA;
                let params = BTreeMap::from([
                    (schema.type_id().to_string(), type_node.id().to_cozo_uuid()),
                    (schema.path().to_string(), cozo_path(&node.path)),
                    (
                        schema.global().to_string(),
                        DataValue::Bool(node.path.global),
                    ),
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
                ]);
                (schema.relation, params)
            }
        };

        db.put_row(table, row)?;
        match &type_node {
            TypeNode::Named(node) => put_path_arguments(db, &type_node, &node.path)?,
            TypeNode::TraitBound(node) => put_path_arguments(db, &type_node, &node.path)?,
            _ => {}
        }
    }

    Ok(())
}

fn cozo_type_list<T>(ids: impl IntoIterator<Item = T>) -> DataValue
where
    T: ToCozoUuid,
{
    DataValue::List(ids.into_iter().map(ToCozoUuid::to_cozo_uuid).collect())
}

fn cozo_path(path: &TypePath) -> DataValue {
    let names = path.segments.iter();
    let names = names.map(|segment| DataValue::Str((&segment.name).into()));
    DataValue::List(names.collect())
}

/// See [`PathArgumentSchema`].
fn put_path_arguments(
    db: &impl PutRow,
    node: &TypeNode,
    path: &TypePath,
) -> Result<(), TransformError> {
    let schema = PathArgumentSchema::SCHEMA;
    let mut result = Ok(());
    path.visit_arguments(&mut |place, part| {
        let (kind, name, text) = match part {
            PathPart::Child(..) | PathPart::Segment(SegmentArguments::None) => return,
            // `Vec<T>` shows by the row of `T`, but nothing else shows that `Vec<>` has brackets.
            PathPart::Segment(SegmentArguments::Angle(arguments)) => match arguments.is_empty() {
                true => ("Angle", None, None),
                false => return,
            },
            PathPart::Segment(SegmentArguments::Paren { .. }) => ("Paren", None, None),
            PathPart::Lifetime(LifetimeName(name)) => ("Lifetime", Some(name.as_str()), None),
            PathPart::Const(ConstText(text)) => ("Const", None, Some(text)),
            PathPart::AssocType(name) => ("AssocType", Some(name), None),
            PathPart::AssocConst(name, ConstText(text)) => ("AssocConst", Some(name), Some(text)),
            PathPart::AssocBound(name) => ("AssocBound", Some(name), None),
            PathPart::LifetimeBound(LifetimeName(name)) => {
                ("LifetimeBound", Some(name.as_str()), None)
            }
        };
        if result.is_err() {
            return;
        }
        let row = BTreeMap::from([
            (schema.type_id().to_string(), node.id().to_cozo_uuid()),
            (schema.place().to_string(), int_list(place)),
            (schema.kind().to_string(), DataValue::from(kind)),
            (
                schema.name().to_string(),
                name.map_or(DataValue::Null, DataValue::from),
            ),
            (
                schema.text().to_string(),
                text.map_or(DataValue::Null, |text| DataValue::from(text.as_str())),
            ),
        ]);
        result = db.put_row(schema.relation, row);
    });
    result
}
