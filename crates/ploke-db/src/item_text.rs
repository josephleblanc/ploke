//! From rows of items to their texts.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use std::path::PathBuf;

use cozo::{DataValue, Db, MemStorage, ScriptMutability, UuidWrapper};
use ploke_core::{
    CallDoubt, CallPlace, EmbeddingData, IncludedPlace, ItemText, MadeItem, TrackingHash,
    file_hash::FileHash,
};
use uuid::Uuid;

use crate::database::{to_usize, to_uuid};
use crate::result::{Row, get_pos};
use crate::{DbError, NodeType, QueryResult, TypedEmbedData};

/// The item of each row. The rows have the columns
/// `id`, `name`, `file_path`, `file_hash`, `hash`, `span` and `namespace`.
pub(crate) fn items_with_texts(
    db: &Db<MemStorage>,
    result: &QueryResult,
) -> Result<Vec<ItemText>, DbError> {
    let span_column = get_pos(&result.headers, "span")?;
    let mut without_place = BTreeSet::new();
    for row in result.row_refs() {
        if *row.data_value(span_column)? == DataValue::Null {
            without_place.insert(row.get::<Uuid>("id")?);
        }
    }
    let mut made = made_texts(db, &without_place)?;

    result
        .row_refs()
        .map(|row| match row.data_value(span_column)? {
            DataValue::Null => made_item(&row, &mut made).map(ItemText::Made),
            span => item_in_file(&row, two_numbers(span)?).map(ItemText::InFile),
        })
        .collect()
}

/// Like [`items_with_texts`], for what only a place in a file can do.
pub(crate) fn items_in_files(
    db: &Db<MemStorage>,
    result: &QueryResult,
) -> Result<Vec<EmbeddingData>, DbError> {
    let items = items_with_texts(db, result)?.into_iter();
    items.map(place_in_file).collect()
}

/// The place of the text in its file, or the reason why there is none.
pub fn place_in_file(item: ItemText) -> Result<EmbeddingData, DbError> {
    match item {
        ItemText::InFile(item) => Ok(item),
        ItemText::Made(item) => Err(DbError::MadeByMacro {
            name: item.name,
            call: Box::new(item.call),
        }),
    }
}

pub(crate) fn items_of_type(
    db: &Db<MemStorage>,
    result: &QueryResult,
    ty: NodeType,
) -> Result<TypedEmbedData, DbError> {
    let (mut v, mut made) = (Vec::new(), Vec::new());
    let items = items_with_texts(db, result)?;
    let last_id = items.last().map(ItemText::id);
    for item in items {
        match item {
            ItemText::InFile(item) => v.push(item),
            ItemText::Made(item) => made.push(item),
        }
    }
    Ok(TypedEmbedData {
        v,
        made,
        last_id,
        ty,
    })
}

fn item_in_file(row: &Row<'_>, place: (usize, usize)) -> Result<EmbeddingData, DbError> {
    Ok(EmbeddingData {
        id: row.get("id")?,
        name: row.get("name")?,
        file_path: PathBuf::from(row.get::<String>("file_path")?),
        file_hash: row.get::<FileHash>("file_hash")?,
        start_byte: place.0,
        end_byte: place.1,
        node_tracking_hash: TrackingHash(row.get::<Uuid>("hash")?),
        namespace: row.get("namespace")?,
    })
}

fn made_item(row: &Row<'_>, made: &mut HashMap<Uuid, MadeText>) -> Result<MadeItem, DbError> {
    let id = row.get::<Uuid>("id")?;
    let name = row.get::<String>("name")?;
    let found = made.remove(&id).ok_or_else(|| {
        DbError::QueryExecution(format!("`{name}` ({id}) has no text and no macro call"))
    })?;
    Ok(MadeItem {
        id,
        name,
        node_tracking_hash: TrackingHash(row.get::<Uuid>("hash")?),
        text: found.text,
        // A call and what it makes are in one file
        call: CallPlace {
            id: found.call,
            path: found.path,
            is_derive: found.is_derive,
            included: found.included,
            file_path: PathBuf::from(row.get::<String>("file_path")?),
            file_hash: row.get::<FileHash>("file_hash")?,
            start_byte: found.place.0,
            end_byte: found.place.1,
            namespace: row.get("namespace")?,
            doubt: found.doubt,
        },
    })
}

/// What a call made for one item, and the call that is written in the file.
struct MadeText {
    text: String,
    call: Uuid,
    path: String,
    is_derive: bool,
    included: Option<IncludedPlace>,
    place: (usize, usize),
    doubt: Option<CallDoubt>,
}

fn made_texts(
    db: &Db<MemStorage>,
    items: &BTreeSet<Uuid>,
) -> Result<HashMap<Uuid, MadeText>, DbError> {
    if items.is_empty() {
        return Ok(HashMap::new());
    }
    let places = rows_of(
        db,
        r#"
wanted[item] <- $ids
made[item, call, made_span] := wanted[item],
    *item_of_call{ item_id: item, call_id: call, made_span @ 'NOW' }

# From a call that another one made to that one, until one stands in the file
from[call, call] := made[item, call, made_span]
from[call, outer] := from[call, inner],
    *macro_call{ id: inner, span, outer_id: outer @ 'NOW' }, is_null(span), !is_null(outer)

# Each call on this way can be in doubt
outcomes_of[call, unique(outcome)] := from[call, other], *macro_call{ id: other, outcome @ 'NOW' }

?[item, call, made_span, written, path, span, outcomes, derives_on] := made[item, call, made_span],
    from[call, written], *macro_call{ id: written, path, span, derives_on @ 'NOW' }, !is_null(span),
    outcomes_of[call, outcomes]
"#,
        items.iter().copied(),
    )?;
    let calls = places.iter().map(|row| to_uuid(&row[1]));
    let calls = calls.collect::<Result<BTreeSet<_>, _>>()?;
    // A query of its own, so that the text of a call is not repeated for each of its items
    let texts = rows_of(
        db,
        r#"
wanted[id] <- $ids
?[id, made_text] := wanted[id], *macro_call{ id, made_text @ 'NOW' }
"#,
        calls.into_iter(),
    )?;
    let texts = texts.iter().map(|row| Ok((to_uuid(&row[0])?, &row[1])));
    let texts = texts.collect::<Result<HashMap<_, _>, DbError>>()?;

    let starts = places.iter().map(|row| {
        let (start, end) = two_numbers(&row[2])?;
        Ok((to_uuid(&row[0])?, (to_uuid(&row[1])?, start..end)))
    });
    let mut included = included_texts(db, starts.collect::<Result<_, DbError>>()?)?;

    let found = places.iter().map(|row| {
        let (start, end) = two_numbers(&row[2])?;
        let text = texts
            .get(&to_uuid(&row[1])?)
            .and_then(|text| text.get_str());
        let text = text.and_then(|text| text.get(start..end)).ok_or_else(|| {
            DbError::QueryExecution(format!("the call {} has no bytes {start}..{end}", row[1]))
        })?;
        let made = MadeText {
            text: text.to_string(),
            call: to_uuid(&row[3])?,
            path: row[4].get_str().unwrap_or_default().to_string(),
            is_derive: row[7] != DataValue::Null,
            included: included.remove(&to_uuid(&row[0])?).map(|text| text.place),
            place: two_numbers(&row[5])?,
            doubt: doubt_of(&row[6])?,
        };
        Ok((to_uuid(&row[0])?, made))
    });
    found.collect()
}

/// A text that stands in a file that `include!` has brought.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncludedText {
    pub place: IncludedPlace,
    pub text: String,
}

/// What a file that is brought has at some places of made texts. A place is given as a call and bytes in what
/// it made. If a call in the file made that text, it is this call.
pub(crate) fn included_texts(
    db: &Db<MemStorage>,
    mut places: BTreeMap<Uuid, (Uuid, Range<usize>)>,
) -> Result<BTreeMap<Uuid, IncludedText>, DbError> {
    let mut found = BTreeMap::new();
    // From call to call up to the file: `outer_span` is where a call stands in the text that `outer_id` made
    while !places.is_empty() {
        let calls: BTreeSet<_> = places.values().map(|(call, _)| *call).collect();
        let rows = rows_of(
            db,
            r#"
wanted[id] <- $ids
?[id, outer_id, outer_span, included_file, is_built, made_text, lines] := wanted[id],
    *macro_call{ id, outer_id, outer_span, included_file, is_built, made_text: text, included_lines: lines @ 'NOW' },
    made_text = if(is_null(included_file), null, text)
"#,
            calls.into_iter(),
        )?;
        let rows = rows.iter().map(|row| Ok((to_uuid(&row[0])?, row)));
        let rows = rows.collect::<Result<HashMap<_, _>, DbError>>()?;
        let mut above = BTreeMap::new();
        for (item, (call, bytes)) in places {
            let row = rows
                .get(&call)
                .ok_or_else(|| DbError::QueryExecution(format!("there is no macro call {call}")))?;
            if let Some(file) = row[3].get_str() {
                let all = row[5].get_str().unwrap_or_default();
                let line = line_at(&row[6], bytes.start)?;
                let (Some(line), Some(text)) = (line, all.get(bytes.clone())) else {
                    return Err(DbError::QueryExecution(format!(
                        "`{file}` has no bytes {bytes:?}"
                    )));
                };
                let place = IncludedPlace {
                    file_path: PathBuf::from(file),
                    line,
                    is_built: row[4].get_bool().unwrap_or_default(),
                };
                let text = text.to_string();
                found.insert(item, IncludedText { place, text });
            } else if row[1] != DataValue::Null {
                let (start, end) = two_numbers(&row[2])?;
                above.insert(item, (to_uuid(&row[1])?, start..end));
            }
        }
        places = above;
    }
    Ok(found)
}

/// The line of the file that a byte of the made text is from. `lines` is `macro_call.included_lines`.
fn line_at(lines: &DataValue, byte: usize) -> Result<Option<usize>, DbError> {
    let mut found = None;
    for line in lines.get_slice().unwrap_or_default() {
        let (made, line) = two_numbers(line)?;
        if made > byte {
            break;
        }
        found = Some(line);
    }
    Ok(found)
}

fn doubt_of(outcomes: &DataValue) -> Result<Option<CallDoubt>, DbError> {
    let outcomes = outcomes.get_slice().unwrap_or_default().iter();
    let doubts = outcomes.map(|outcome| match outcome.get_str() {
        Some("Expanded") => Ok(None),
        Some("ExpandedForFirstMount") => Ok(Some(CallDoubt::OtherTarget)),
        Some("ExpandedUnsure") => Ok(Some(CallDoubt::UnreadFile)),
        Some("ExpandedVersionGuess") => Ok(Some(CallDoubt::OtherVersion)),
        _ => Err(DbError::Cozo(format!(
            "no call that made items has the outcome {outcome:?}"
        ))),
    });
    let doubts = doubts.collect::<Result<Vec<_>, _>>()?;
    Ok(doubts.into_iter().flatten().next())
}

fn rows_of(
    db: &Db<MemStorage>,
    script: &str,
    ids: impl Iterator<Item = Uuid>,
) -> Result<Vec<Vec<DataValue>>, DbError> {
    let ids = ids.map(|id| DataValue::List(vec![DataValue::Uuid(UuidWrapper(id))]));
    let params = BTreeMap::from([("ids".to_string(), DataValue::List(ids.collect()))]);
    db.run_script(script, params, ScriptMutability::Immutable)
        .map(|result| result.rows)
        .map_err(DbError::from)
}

pub(crate) fn two_numbers(span: &DataValue) -> Result<(usize, usize), DbError> {
    match span.get_slice() {
        Some([start, end]) => Ok((to_usize(start)?, to_usize(end)?)),
        _ => Err(DbError::Cozo(format!(
            "expected two numbers for a place, found {span:?}"
        ))),
    }
}
