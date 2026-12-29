use tracing::instrument;

use crate::schema::edges::{TypeContainsSchema, int_list};
use crate::schema::types::*;
use syn_parser::parser::nodes::AnyTypeId;
use syn_parser::parser::type_nodes::{
    Abi, Bound, Captured, ConstText, LifetimeName, MacroBrackets, SegmentArguments, TypePart,
    TypePath,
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
                let ConstText(length) = &node.length;
                let params = BTreeMap::from([
                    (schema.type_id().to_string(), type_node.id().to_cozo_uuid()),
                    (
                        schema.element_type().to_string(),
                        node.element.to_cozo_uuid(),
                    ),
                    (
                        schema.length().to_string(),
                        DataValue::from(length.as_str()),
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
                let (is_extern, abi) = cozo_abi(&node.abi);
                let params = BTreeMap::from([
                    (schema.type_id().to_string(), type_node.id().to_cozo_uuid()),
                    (
                        schema.is_unsafe().to_string(),
                        DataValue::Bool(node.is_unsafe),
                    ),
                    (schema.is_extern().to_string(), is_extern),
                    (schema.abi().to_string(), abi),
                    (schema.binder().to_string(), cozo_binder(&node.binder)),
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
                        cozo_type_list(node.bounds.iter().filter_map(Bound::trait_id)),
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
                        cozo_type_list(node.bounds.iter().filter_map(Bound::trait_id)),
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
                    (
                        schema.is_paren().to_string(),
                        DataValue::Bool(node.is_paren),
                    ),
                    (
                        schema.is_tilde_const().to_string(),
                        DataValue::Bool(node.is_tilde_const),
                    ),
                    (
                        schema.is_maybe().to_string(),
                        DataValue::Bool(node.is_maybe),
                    ),
                    (schema.binder().to_string(), cozo_binder(&node.binder)),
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
                        schema.brackets().to_string(),
                        DataValue::from(match node.brackets {
                            MacroBrackets::Paren => "Paren",
                            MacroBrackets::Brace => "Brace",
                            MacroBrackets::Bracket => "Bracket",
                        }),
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
        put_parts(db, &type_node)?;
    }

    Ok(())
}

fn cozo_type_list<T>(ids: impl IntoIterator<Item = T>) -> DataValue
where
    T: ToCozoUuid,
{
    DataValue::List(ids.into_iter().map(ToCozoUuid::to_cozo_uuid).collect())
}

/// The columns `is_extern` and `abi`.
pub(super) fn cozo_abi(abi: &Abi) -> (DataValue, DataValue) {
    match abi {
        Abi::Rust => (false.into(), DataValue::Null),
        Abi::ExternDefault => (true.into(), DataValue::Null),
        Abi::Named(name) => (true.into(), name.as_str().into()),
    }
}

pub(super) fn cozo_binder(names: &[LifetimeName]) -> DataValue {
    let names = names.iter();
    let names = names.map(|LifetimeName(name)| DataValue::from(name.as_str()));
    DataValue::List(names.collect())
}

fn cozo_path(path: &TypePath) -> DataValue {
    let names = path.segments.iter();
    let names = names.map(|segment| DataValue::Str((&segment.name).into()));
    DataValue::List(names.collect())
}

/// See [`TypeContainsSchema`] and [`TypePartSchema`].
fn put_parts(db: &impl PutRow, node: &TypeNode) -> Result<(), TransformError> {
    let schema = TypePartSchema::SCHEMA;
    let type_id = node.id().to_cozo_uuid();
    let mut result = Ok(());
    node.visit_parts(&mut |place, part| {
        if result.is_err() {
            return;
        }
        let (kind, name, text) = match part {
            TypePart::Child(kind, child) => {
                let child = AnyTypeId::from(child).to_cozo_uuid();
                let parent = type_id.clone();
                result = TypeContainsSchema::insert_relation(db, parent, child, kind, place);
                return;
            }
            TypePart::Segment(SegmentArguments::None) => return,
            // `Vec<T>` shows by the row of `T`, but nothing else shows that `Vec<>` has brackets.
            TypePart::Segment(SegmentArguments::Angle(arguments)) => match arguments.is_empty() {
                true => ("Angle", None, None),
                false => return,
            },
            TypePart::Segment(SegmentArguments::Paren { .. }) => ("Paren", None, None),
            TypePart::Lifetime(LifetimeName(name)) => ("Lifetime", Some(name.as_str()), None),
            TypePart::Const(ConstText(text)) => ("Const", None, Some(text)),
            TypePart::AssocType(name) => ("AssocType", Some(name), None),
            TypePart::AssocConst(name, ConstText(text)) => ("AssocConst", Some(name), Some(text)),
            TypePart::AssocBound(name) => ("AssocBound", Some(name), None),
            TypePart::LifetimeBound(LifetimeName(name)) => {
                ("LifetimeBound", Some(name.as_str()), None)
            }
            TypePart::Captures => ("Captures", None, None),
            TypePart::Captured(Captured::Lifetime(LifetimeName(name))) => {
                ("CapturedLifetime", Some(name.as_str()), None)
            }
            TypePart::Captured(Captured::Param(name)) => {
                ("CapturedParam", Some(name.as_str()), None)
            }
            TypePart::ParamName(name) => ("ParamName", Some(name), None),
            TypePart::Variadic(name) => ("Variadic", name, None),
        };
        let row = BTreeMap::from([
            (schema.type_id().to_string(), type_id.clone()),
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
