use super::*;
use crate::schema::macro_calls::{
    GapAtSchema, IncludedFileSchema, ItemOfCallSchema, MacroCallSchema, MacroGapSchema,
    UsedMacroSchema,
};

fn cozo_id(id: impl Into<AnyNodeId>) -> DataValue {
    id.into().to_cozo_uuid()
}

/// In the order of the IDs, so that equal lists are equal rows.
fn cozo_ids<T: Into<AnyNodeId>>(ids: Vec<T>) -> DataValue {
    let mut ids: Vec<AnyNodeId> = ids.into_iter().map(Into::into).collect();
    ids.sort_unstable_by_key(|id| id.uuid());
    DataValue::List(ids.into_iter().map(cozo_id).collect())
}

/// The items that came through each call.
pub(super) type ItemsOfCalls = BTreeMap<MacroCallNodeId, Vec<AnyNodeId>>;

pub(super) fn transform_macro_calls(
    db: &impl PutRow,
    calls: Vec<MacroCall>,
    mut items: ItemsOfCalls,
    namespace: uuid::Uuid,
) -> Result<(), TransformError> {
    transform_used_macros(db, &calls, namespace)?;
    transform_included_files(db, &calls, namespace)?;
    let includes = calls.iter().filter(|call| call.included.is_some());
    let includes: BTreeSet<_> = includes.map(|call| call.id).collect();
    let mut inner = BTreeMap::<_, Vec<_>>::new();
    for call in &calls {
        if let Some(outer) = call.outer {
            inner.entry(outer).or_default().push(call.id);
        }
    }
    let schema = &MacroCallSchema::SCHEMA;
    for call in calls {
        if let CallOutcome::Gap(gap) = &call.outcome {
            transform_gap(db, call.id, gap)?;
            let schema = &GapAtSchema::SCHEMA;
            let owner = Some(cozo_id(call.owner()));
            let items: BTreeSet<_> = [owner, call.place.on().map(cozo_id)]
                .into_iter()
                .flatten()
                .collect();
            for item in items {
                let row = [
                    (schema.item_id(), item),
                    (schema.call_id(), cozo_id(call.id)),
                ];
                db.put_row(schema.relation, row)?;
            }
        }
        let owner = cozo_id(call.owner());
        let cfgs = call.cfgs.into_iter().map(DataValue::from).collect();
        let outer = call.outer.map(cozo_id);
        let on = call.place.on().map(cozo_id);
        let definition = call.definition.map(|used| cozo_id(used.id));
        let written = call.written.iter().map(|piece| {
            let WrittenPiece { made, file } = piece;
            let bytes = [made.start, made.end, file.start, file.end];
            DataValue::List(bytes.map(|byte| (byte as i64).into()).to_vec())
        });
        let is_included = call.outer.is_some_and(|outer| includes.contains(&outer));
        let outer_span = match is_included {
            true => cozo_made_span(call.span),
            false => DataValue::Null,
        };
        let included = call.included.map(|file| file.path.display().to_string());
        let made_type = match call.place {
            CallPlace::Type { made, .. } => made,
            CallPlace::Items(_) | CallPlace::Derive { .. } | CallPlace::Attribute { .. } => None,
        };
        let made_type = made_type.map(|id| id.to_cozo_uuid());
        let row = BTreeMap::from([
            (schema.id().to_string(), cozo_id(call.id)),
            (schema.path().to_string(), call.path.join("::").into()),
            (schema.owner_id().to_string(), owner),
            (schema.place().to_string(), call.place.kind_str().into()),
            (
                schema.type_id().to_string(),
                made_type.unwrap_or(DataValue::Null),
            ),
            (schema.on_id().to_string(), on.unwrap_or(DataValue::Null)),
            (
                schema.outer_id().to_string(),
                outer.unwrap_or(DataValue::Null),
            ),
            (
                schema.macro_id().to_string(),
                definition.unwrap_or(DataValue::Null),
            ),
            (schema.span().to_string(), cozo_span(call.span)),
            (schema.outer_span().to_string(), outer_span),
            (schema.cfgs().to_string(), DataValue::List(cfgs)),
            (schema.outcome().to_string(), call.outcome.kind_str().into()),
            (
                schema.macro_package().to_string(),
                text_or_null(&call.package),
            ),
            (schema.included_path().to_string(), text_or_null(&included)),
            (
                schema.made_text().to_string(),
                text_or_null(&call.made_text),
            ),
            (
                schema.written().to_string(),
                DataValue::List(written.collect()),
            ),
            (
                schema.item_ids().to_string(),
                cozo_ids(items.remove(&call.id).unwrap_or_default()),
            ),
            (
                schema.inner_ids().to_string(),
                cozo_ids(inner.remove(&call.id).unwrap_or_default()),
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

/// One row for each macro that is used, with its calls.
fn transform_used_macros(
    db: &impl PutRow,
    calls: &[MacroCall],
    namespace: uuid::Uuid,
) -> Result<(), TransformError> {
    let mut used = BTreeMap::<_, (&UsedMacro, Vec<MacroCallNodeId>)>::new();
    for call in calls {
        let Some(macro_used) = &call.definition else {
            continue;
        };
        let entry = used.entry((macro_used.id, &macro_used.root));
        entry.or_insert((macro_used, Vec::new())).1.push(call.id);
    }
    let schema = &UsedMacroSchema::SCHEMA;
    let uuid = |id| DataValue::Uuid(cozo::UuidWrapper(id));
    for ((id, root), (UsedMacro { hash, file, .. }, calls)) in used {
        let row = BTreeMap::from([
            (schema.namespace().to_string(), uuid(namespace)),
            (schema.macro_id().to_string(), cozo_id(id)),
            (
                schema.package_root().to_string(),
                root.display().to_string().into(),
            ),
            (schema.macro_hash().to_string(), uuid(hash.0)),
            (
                schema.file_path().to_string(),
                file.path.display().to_string().into(),
            ),
            (
                schema.file_hash().to_string(),
                DataValue::Bytes(file.hash.0.to_vec()),
            ),
            (schema.call_ids().to_string(), cozo_ids(calls)),
        ]);
        db.put_row(schema.relation, row)?;
    }
    Ok(())
}

/// One row for each file, also if several calls include it.
fn transform_included_files(
    db: &impl PutRow,
    calls: &[MacroCall],
    namespace: uuid::Uuid,
) -> Result<(), TransformError> {
    let files = calls.iter().filter_map(|call| call.included.as_ref());
    let files: BTreeMap<_, _> = files.map(|file| (&file.path, file)).collect();
    let schema = &IncludedFileSchema::SCHEMA;
    for (path, IncludedFile { hash, lines, .. }) in files {
        let lines = lines.iter().map(|(made, line)| {
            DataValue::List(vec![(*made as i64).into(), (*line as i64).into()])
        });
        let row = BTreeMap::from([
            (
                schema.namespace().to_string(),
                DataValue::Uuid(cozo::UuidWrapper(namespace)),
            ),
            (
                schema.file_path().to_string(),
                path.display().to_string().into(),
            ),
            (
                schema.file_hash().to_string(),
                hash.map_or(DataValue::Null, |hash| DataValue::Bytes(hash.0.to_vec())),
            ),
            (schema.lines().to_string(), DataValue::List(lines.collect())),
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
