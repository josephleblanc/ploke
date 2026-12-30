//! The docs of what search does not cover as a whole.
//!
//! The text of a file or of an impl is that of its items, and each of these is found by itself. What is left are the
//! docs at the top of the file (`//!`), and those above the impl. Word search finds them, and shows them with their
//! place and without the code below.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

use cozo::DataValue;
use itertools::Itertools;
use ploke_core::{ItemDocs, ItemText, TrackingHash, file_hash::FileHash};
use uuid::Uuid;

use crate::database::{to_string, to_string_list};
use crate::get_by_id::NodePaths;
use crate::helpers::Moment;
use crate::item_text::two_numbers;
use crate::multi_embedding::db_ext::{ABOVE_WANTED_RULES, COMPUTE_ONCE};
use crate::neighbors::Labels;
use crate::result::{QueryResult, Row};
use crate::{Database, DbError};

/// `$from` limits the files and impls. The query must define it, or leave it empty for all.
macro_rules! docs_script {
    ($from:literal) => {
        [
            concat!(
                "wanted[id] := ",
                $from,
                "*file_mod{ owner_id: id, file_docs @ 'NOW' }, file_docs != null\n",
                "wanted[id] := ",
                $from,
                "*impl{ id, docstring @ 'NOW' }, docstring != null\n",
            ),
            ABOVE_WANTED_RULES,
            r#"
?[file_path, id, name, sign, docs, place, path, file_hash, namespace] := wanted[id],
    *file_mod{ owner_id: id, file_docs: docs, file_path, file_hash, namespace @ 'NOW' },
    *module{ id, name, path @ 'NOW' },
    sign = '', place = null
?[file_path, id, name, sign, docs, place, path, file_hash, namespace] := wanted[id],
    *impl{ id, docstring: docs, span: place, is_negative, module_id @ 'NOW' },
    *module{ id: module_id, path @ 'NOW' },
    above[id, file],
    *file_mod{ owner_id: file, file_path, file_hash, namespace @ 'NOW' },
    name = null, sign = if(is_negative, '!', '')
:order file_path, id
"#,
            COMPUTE_ONCE,
        ]
        .concat()
    };
}

/// The docs of every file and every impl that has some.
pub(crate) fn all_docs(db: &Database) -> Result<Vec<ItemDocs>, DbError> {
    let docs = read_docs(db, &db.raw_query(&docs_script!(""))?)?;
    Ok(docs.into_iter().map(|(docs, _)| docs).collect())
}

/// The docs of those among `ids` that are a file or an impl and have some.
pub(crate) fn docs_of(
    db: &Database,
    ids: &BTreeSet<Uuid>,
) -> Result<HashMap<Uuid, (ItemText, NodePaths)>, DbError> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let script = format!("asked[id] <- $ids\n{}", docs_script!("asked[id], "));
    let rows = db.raw_query_params(&script, Database::ids_param(ids))?;
    let docs = read_docs(db, &rows)?.into_iter().map(|(docs, canon)| {
        let file = docs.file_path.display().to_string();
        (docs.id, (ItemText::Docs(docs), NodePaths { file, canon }))
    });
    Ok(docs.collect())
}

/// Each with the path of the module, or of the type that the impl is for, as methods have it.
fn read_docs(db: &Database, rows: &QueryResult) -> Result<Vec<(ItemDocs, String)>, DbError> {
    let mut impls = BTreeSet::new();
    for row in rows.row_refs() {
        if *row.value("name")? == DataValue::Null {
            impls.insert(row.get::<Uuid>("id")?);
        }
    }
    // At once: a query for each impl costs more than all else here
    let labels = Labels::of(Moment::now(db), &impls)?;
    let docs = rows.row_refs().map(|row| read_row(&labels, &row));
    docs.collect()
}

fn read_row(labels: &Labels, row: &Row<'_>) -> Result<(ItemDocs, String), DbError> {
    let id = row.get::<Uuid>("id")?;
    let docs = row.get::<String>("docs")?;
    let mut path = to_string_list(row.value("path")?)?;
    let (name, text) = match row.value("name")? {
        DataValue::Null => {
            let label = |of: &BTreeMap<Uuid, String>| of.get(&id).cloned().ok_or(DbError::NotFound);
            path.push(label(&labels.owners)?);
            let name = format!("{}{}", row.get::<String>("sign")?, label(&labels.impls)?);
            let text = format!("{}\nimpl {name}", with_marks("///", &docs));
            (name, text)
        }
        name => (to_string(name)?, with_marks("//!", &docs)),
    };
    let start_byte = match row.value("place")? {
        DataValue::Null => None,
        place => Some(two_numbers(place)?.0),
    };
    let docs = ItemDocs {
        id,
        name,
        node_tracking_hash: TrackingHash(Uuid::new_v5(&Uuid::NAMESPACE_OID, text.as_bytes())),
        text,
        file_path: PathBuf::from(row.get::<String>("file_path")?),
        file_hash: row.get::<FileHash>("file_hash")?,
        namespace: row.get("namespace")?,
        start_byte,
    };
    Ok((docs, path.join("::")))
}

fn with_marks(mark: &str, docs: &str) -> String {
    let lines = docs.lines().map(|line| format!("{mark} {line}"));
    lines.map(|line| line.trim_end().to_string()).join("\n")
}
