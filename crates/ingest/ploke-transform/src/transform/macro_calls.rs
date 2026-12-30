use super::*;
use crate::schema::macro_calls::{ItemOfCallSchema, MacroCallSchema, MacroGapSchema};

fn cozo_id(id: impl Into<AnyNodeId>) -> DataValue {
    id.into().to_cozo_uuid()
}

pub(super) fn transform_macro_calls(
    db: &impl PutRow,
    calls: Vec<MacroCall>,
) -> Result<(), TransformError> {
    let schema = &MacroCallSchema::SCHEMA;
    for call in calls {
        if let CallOutcome::Gap(gap) = &call.outcome {
            transform_gap(db, call.id, gap)?;
        }
        let owner = cozo_id(call.owner());
        let cfgs = call.cfgs.into_iter().map(DataValue::from).collect();
        let outer = call.outer.map(cozo_id);
        let derives_on = call.derives_on.map(cozo_id);
        let definition = call.definition.map(cozo_id);
        let (place, made_type) = match call.place {
            CallPlace::Items(_) => ("Items", None),
            CallPlace::Type { made, .. } => ("Type", made),
        };
        let made_type = made_type.map(|id| id.to_cozo_uuid());
        let row = BTreeMap::from([
            (schema.id().to_string(), cozo_id(call.id)),
            (schema.path().to_string(), call.path.join("::").into()),
            (schema.owner_id().to_string(), owner),
            (schema.place().to_string(), place.into()),
            (
                schema.type_id().to_string(),
                made_type.unwrap_or(DataValue::Null),
            ),
            (
                schema.derives_on().to_string(),
                derives_on.unwrap_or(DataValue::Null),
            ),
            (
                schema.outer_id().to_string(),
                outer.unwrap_or(DataValue::Null),
            ),
            (
                schema.macro_id().to_string(),
                definition.unwrap_or(DataValue::Null),
            ),
            (schema.span().to_string(), cozo_span(call.span)),
            (schema.cfgs().to_string(), DataValue::List(cfgs)),
            (schema.outcome().to_string(), call.outcome.kind_str().into()),
            (
                schema.macro_package().to_string(),
                text_or_null(&call.package),
            ),
            (
                schema.made_text().to_string(),
                text_or_null(&call.made_text),
            ),
        ]);
        db.put_row(schema.relation, row)?;
    }
    Ok(())
}

fn transform_gap(
    db: &impl PutRow,
    call: MacroCallNodeId,
    gap: &CallGap,
) -> Result<(), TransformError> {
    let schema = &MacroGapSchema::SCHEMA;
    let GapDetail { package, detail } = gap.detail();
    let row = BTreeMap::from([
        (schema.call_id().to_string(), cozo_id(call)),
        (schema.cause().to_string(), gap.kind_str().into()),
        (
            schema.package().to_string(),
            package.map_or(DataValue::Null, DataValue::from),
        ),
        (
            schema.detail().to_string(),
            detail.map_or(DataValue::Null, |detail| DataValue::from(&*detail)),
        ),
    ]);
    db.put_row(schema.relation, row)
}

pub(super) fn transform_item_of_call(
    db: &impl PutRow,
    item: AnyNodeId,
    span: ItemSpan,
) -> Result<(), TransformError> {
    let Some(call) = span.call() else {
        return Ok(());
    };
    let schema = &ItemOfCallSchema::SCHEMA;
    let row = BTreeMap::from([
        (schema.item_id().to_string(), cozo_id(item)),
        (schema.call_id().to_string(), cozo_id(call)),
        (schema.made_span().to_string(), cozo_made_span(span)),
    ]);
    db.put_row(schema.relation, row)
}

/// Its bytes in what the call made. Null if its text is in the file.
pub(super) fn cozo_made_span(span: ItemSpan) -> DataValue {
    match span {
        ItemSpan::Written { .. } => DataValue::Null,
        ItemSpan::Made { start, end, .. } => {
            DataValue::List(vec![i64::from(start).into(), i64::from(end).into()])
        }
    }
}
