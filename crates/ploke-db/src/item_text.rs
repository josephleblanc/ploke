//! From rows of items to their texts.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use std::path::PathBuf;

use cozo::{DataValue, Db, MemStorage, ScriptMutability, UuidWrapper};
use ploke_core::{
    CallDoubt, CallPlace, EmbeddingData, IncludedPlace, ItemDocs, ItemText, MadeItem, TrackingHash,
    file_hash::FileHash,
};
use uuid::Uuid;

use crate::database::{to_string, to_string_list, to_usize, to_uuid};
use crate::macro_calls::Place;
use crate::multi_embedding::db_ext::{ABOVE_WANTED_RULES, COMPUTE_ONCE};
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
        ItemText::Docs(item) => Err(only_docs(&item)),
    }
}

fn only_docs(item: &ItemDocs) -> DbError {
    let file = item.file_path.display();
    let name = &item.name;
    DbError::QueryExecution(format!("search has only the docs of `{name}` in {file}"))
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
            ItemText::Docs(item) => return Err(only_docs(&item)),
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
    let script = r#"
wanted[item] <- $ids
made[item, call, made_span] := wanted[item],
    *item_of_call{ item_id: item, call_id: call, made_span @ 'NOW' }

# The row of a call has all the text that it made. So it is read once, and not for each item or rule
asked[call] := made[item, call, made_span]
asked[outer] := row_of[call, path, span, place, outer, outcome, is_include], is_null(span), !is_null(outer)
row_of[call, path, span, place, outer, outcome, is_include] := asked[call],
    *macro_call{ id: call, path, span, place, outer_id: outer, outcome, included_path @ 'NOW' },
    is_include = !is_null(included_path)

# From a call that another one made to that one, until one stands in the file
from[call, call] := made[item, call, made_span]
from[call, outer] := from[call, inner], row_of[inner, _, span, _, outer, _, _], is_null(span), !is_null(outer)

# Each call on this way can be in doubt, or be an `include!`
on_way[call, unique(outcome), or(is_include)] := from[call, other], row_of[other, _, _, _, _, outcome, is_include]

in_file[call, written, path, span, place] := from[call, written], row_of[written, path, span, place, _, _, _],
    !is_null(span)

?[item, call, made_span, written, path, span, outcomes, place, is_included] := made[item, call, made_span],
    in_file[call, written, path, span, place], on_way[call, outcomes, is_included]
"#;
    let script = format!("{script}{COMPUTE_ONCE}");
    let places = rows_of(db, &script, items.iter().copied())?;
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

    let from_files = places.iter().filter(|row| row[8] == DataValue::Bool(true));
    let starts = from_files.map(|row| {
        let (start, end) = two_numbers(&row[2])?;
        Ok((to_uuid(&row[0])?, (to_uuid(&row[1])?, Some(start..end))))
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
            is_derive: Place::read(&row[7])? == Place::Derive,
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
/// it made, which can be missing if that call is not the `include!`: see `macro_call.outer_span`. If a call in the file made that text, it is this call.
pub(crate) fn included_texts(
    db: &Db<MemStorage>,
    mut places: BTreeMap<Uuid, (Uuid, Option<Range<usize>>)>,
) -> Result<BTreeMap<Uuid, IncludedText>, DbError> {
    let mut found = BTreeMap::new();
    // From call to call up to the file
    while !places.is_empty() {
        let calls: BTreeSet<_> = places.values().map(|(call, _)| *call).collect();
        let rows = rows_of(
            db,
            r#"
wanted[id] <- $ids
?[id, outer_id, outer_span, included_path, made_text] := wanted[id],
    *macro_call{ id, outer_id, outer_span, included_path, made_text: text @ 'NOW' },
    made_text = if(is_null(included_path), null, text)
"#,
            calls.into_iter(),
        )?;
        let rows = rows.iter().map(|row| Ok((to_uuid(&row[0])?, row)));
        let rows = rows.collect::<Result<HashMap<_, _>, DbError>>()?;
        let brought = rows.iter().filter(|(_, row)| row[3] != DataValue::Null);
        let files = included_files(db, brought.map(|(call, _)| *call).collect())?;
        let mut above = BTreeMap::new();
        for (item, (call, bytes)) in places {
            let row = rows
                .get(&call)
                .ok_or_else(|| DbError::QueryExecution(format!("there is no macro call {call}")))?;
            if let Some(path) = row[3].get_str() {
                let all = to_string(&row[4])?;
                let text = bytes.clone().and_then(|bytes| all.get(bytes));
                let file = files.get(&call);
                let line = match (file, &bytes) {
                    (Some(file), Some(bytes)) => line_at(&file.lines, bytes.start)?,
                    _ => None,
                };
                let (Some(file), Some(line), Some(text)) = (file, line, text) else {
                    return Err(DbError::QueryExecution(format!(
                        "`{path}` has no bytes {bytes:?} of the call {call}"
                    )));
                };
                let place = IncludedPlace {
                    file_path: PathBuf::from(path),
                    line,
                    is_built: file.is_built,
                };
                let text = text.to_string();
                found.insert(item, IncludedText { place, text });
            } else if row[1] != DataValue::Null {
                above.insert(item, (to_uuid(&row[1])?, bytes_of(&row[2])?));
            }
        }
        places = above;
    }
    Ok(found)
}

struct IncludedFile {
    /// `included_file.lines`
    lines: DataValue,
    is_built: bool,
}

/// The files that these calls of `include!` bring.
fn included_files(
    db: &Db<MemStorage>,
    calls: BTreeSet<Uuid>,
) -> Result<HashMap<Uuid, IncludedFile>, DbError> {
    if calls.is_empty() {
        return Ok(HashMap::new());
    }
    let script = format!(
        r#"
asked[id, owner, path] := given[id], *macro_call{{ id, owner_id: owner, included_path: path @ 'NOW' }}
given[id] <- $ids
wanted[owner] := asked[_, owner, _]
{ABOVE_WANTED_RULES}
file_of[owner, file] := wanted[owner], *file_mod{{ owner_id: owner @ 'NOW' }}, file = owner
file_of[owner, file] := above[owner, file], *file_mod{{ owner_id: file @ 'NOW' }}
in_package[id, path, namespace] := asked[id, owner, path], file_of[owner, file],
    *file_mod{{ owner_id: file, namespace @ 'NOW' }}
folder_of[namespace, collect(folder)] := in_package[_, _, namespace],
    *build_script{{ id: namespace, out_dir: folder @ 'NOW' }}, !is_null(folder)
folders[namespace, all] := folder_of[namespace, all]
folders[namespace, all] := in_package[_, _, namespace], not folder_of[namespace, _], all = []
?[id, path, lines, all] := in_package[id, path, namespace], folders[namespace, all],
    *included_file{{ namespace, file_path: path, lines @ 'NOW' }}
{COMPUTE_ONCE}
"#
    );
    let rows = rows_of(db, &script, calls.into_iter())?;
    let rows = rows.iter().map(|row| {
        let path = PathBuf::from(to_string(&row[1])?);
        let folders = to_string_list(&row[3])?;
        let file = IncludedFile {
            lines: row[2].clone(),
            is_built: folders.iter().any(|folder| path.starts_with(folder)),
        };
        Ok((to_uuid(&row[0])?, file))
    });
    rows.collect()
}

/// The line of the file that a byte of the made text is from. `lines` is `included_file.lines`.
fn line_at(lines: &DataValue, byte: usize) -> Result<Option<usize>, DbError> {
    let mut found = None;
    for line in list_of(lines)? {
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

/// `None` if it is null.
pub(crate) fn bytes_of(span: &DataValue) -> Result<Option<Range<usize>>, DbError> {
    if *span == DataValue::Null {
        return Ok(None);
    }
    two_numbers(span).map(|(start, end)| Some(start..end))
}

pub(crate) fn list_of(value: &DataValue) -> Result<&[DataValue], DbError> {
    let list = value.get_slice();
    list.ok_or_else(|| DbError::Cozo(format!("expected a list, found {value:?}")))
}

pub(crate) fn two_numbers(span: &DataValue) -> Result<(usize, usize), DbError> {
    match span.get_slice() {
        Some([start, end]) => Ok((to_usize(start)?, to_usize(end)?)),
        _ => Err(DbError::Cozo(format!(
            "expected two numbers for a place, found {span:?}"
        ))),
    }
}
