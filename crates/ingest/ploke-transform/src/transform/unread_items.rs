use super::macro_calls::cozo_made_span;
use super::*;
use crate::schema::unread_items::UnreadItemSchema;

pub(super) fn transform_unread_items(
    db: &impl PutRow,
    items: &[UnreadItem],
) -> Result<(), TransformError> {
    let schema = &UnreadItemSchema::SCHEMA;
    let mut counts = BTreeMap::<AnyNodeId, i64>::new();
    for item in items {
        // `CrateChange` has the file, which the module around the item has too. Which traits a `use` may bring is asked before.
        let UnreadItem {
            text,
            file: _,
            owner,
            span,
            cfgs,
            cause,
            perhaps_used: _,
        } = item;
        let owner = AnyNodeId::from(*owner);
        let count = counts.entry(owner).or_default();
        let cfgs = cfgs.iter().map(|text| text.as_str().into()).collect();
        let call = span.call().map(AnyNodeId::from);
        let row = BTreeMap::from([
            (schema.owner_id().to_string(), owner.to_cozo_uuid()),
            (schema.index().to_string(), (*count).into()),
            (schema.text().to_string(), text.as_str().into()),
            (schema.cause().to_string(), cause.kind_str().into()),
            (schema.cfgs().to_string(), DataValue::List(cfgs)),
            (schema.span().to_string(), cozo_span(*span)),
            (
                schema.call_id().to_string(),
                call.map_or(DataValue::Null, |call| call.to_cozo_uuid()),
            ),
            (schema.made_span().to_string(), cozo_made_span(*span)),
        ]);
        *count += 1;
        db.put_row(schema.relation, row)?;
    }
    Ok(())
}
