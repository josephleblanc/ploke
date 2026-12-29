use super::*;
use crate::schema::macro_calls::{ItemOfCallSchema, MacroCallSchema};

fn cozo_id(id: impl Into<AnyNodeId>) -> DataValue {
    id.into().to_cozo_uuid()
}

pub(super) fn transform_macro_calls(
    db: &impl PutRow,
    calls: Vec<MacroCall>,
) -> Result<(), TransformError> {
    let schema = &MacroCallSchema::SCHEMA;
    for call in calls {
        let gap = match &call.outcome {
            CallOutcome::Gap(gap) => gap.to_string().into(),
            CallOutcome::Expanded
            | CallOutcome::ExpandedForFirstMount
            | CallOutcome::ExpandedUnsure => DataValue::Null,
        };
        let cfgs = call.cfgs.into_iter().map(DataValue::from).collect();
        let outer = call.outer.map(cozo_id);
        let definition = call.definition.map(cozo_id);
        let row = BTreeMap::from([
            (schema.id().to_string(), cozo_id(call.id)),
            (schema.path().to_string(), call.path.join("::").into()),
            (schema.owner_id().to_string(), cozo_id(call.owner)),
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
            (schema.gap().to_string(), gap),
            (
                schema.made_text().to_string(),
                text_or_null(&call.made_text),
            ),
        ]);
        db.put_row(schema.relation, row)?;
    }
    Ok(())
}

pub(super) fn transform_item_of_call(
    db: &impl PutRow,
    item: AnyNodeId,
    span: ItemSpan,
) -> Result<(), TransformError> {
    let Some(call) = span.call() else {
        return Ok(());
    };
    let made_span = match span {
        ItemSpan::Written { .. } => DataValue::Null,
        ItemSpan::Made { start, end, .. } => {
            DataValue::List(vec![i64::from(start).into(), i64::from(end).into()])
        }
    };
    let schema = &ItemOfCallSchema::SCHEMA;
    let row = BTreeMap::from([
        (schema.item_id().to_string(), cozo_id(item)),
        (schema.call_id().to_string(), cozo_id(call)),
        (schema.made_span().to_string(), made_span),
    ]);
    db.put_row(schema.relation, row)
}
