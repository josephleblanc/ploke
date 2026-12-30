//! The docs of what search does not cover as a whole.
//!
//! The text of a file or of an impl is that of its items, and each of these is found by itself. What is left are the
//! docs at the top of the file (`//!`), and those above the impl. Word search finds them, and shows them with their
//! place and without the code below.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use cozo::DataValue;
use itertools::Itertools;
use ploke_core::{ItemDocs, ItemText, TrackingHash, file_hash::FileHash};
use uuid::Uuid;

use crate::database::{to_string, to_string_list, to_uuid};
use crate::get_by_id::NodePaths;
use crate::helpers::{Moment, TypeLabels};
use crate::item_text::two_numbers;
use crate::multi_embedding::db_ext::{ABOVE_WANTED_RULES, COMPUTE_ONCE};
use crate::result::Row;
use crate::{Database, DbError, QueryResult};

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
?[file_path, id, name, sign, docs, place, path, file_hash, namespace, self_type, trait_type] := wanted[id],
    *file_mod{ owner_id: id, file_docs: docs, file_path, file_hash, namespace @ 'NOW' },
    *module{ id, name, path @ 'NOW' },
    sign = '', place = null, self_type = null, trait_type = null
?[file_path, id, name, sign, docs, place, path, file_hash, namespace, self_type, trait_type] := wanted[id],
    *impl{ id, docstring: docs, span: place, is_negative, module_id, self_type, trait_type @ 'NOW' },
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
    let rows = db.raw_query(&docs_script!(""))?;
    let labels = read_labels(db, &rows)?;
    let docs = rows.row_refs().map(|row| Ok(read_docs(&row, &labels)?.0));
    docs.collect()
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
    let labels = read_labels(db, &rows)?;
    let docs = rows.row_refs().map(|row| {
        let (docs, canon) = read_docs(&row, &labels)?;
        let file = docs.file_path.display().to_string();
        Ok((docs.id, (ItemText::Docs(docs), NodePaths { file, canon })))
    });
    docs.collect()
}

/// The labels of the types and traits of all impls among the rows. One query for each takes longer than all the rest.
fn read_labels(db: &Database, rows: &QueryResult) -> Result<TypeLabels, DbError> {
    let mut types = BTreeSet::new();
    for row in rows.row_refs() {
        for column in ["self_type", "trait_type"] {
            let found = row.value(column)?;
            if *found != DataValue::Null {
                types.insert(to_uuid(found)?);
            }
        }
    }
    TypeLabels::read(Moment::now(db), types)
}

/// With the path of the module, or of the type that the impl is for, as methods have it.
fn read_docs(row: &Row<'_>, labels: &TypeLabels) -> Result<(ItemDocs, String), DbError> {
    let id = row.get::<Uuid>("id")?;
    let docs = row.get::<String>("docs")?;
    let mut path = to_string_list(row.value("path")?)?;
    let (name, text) = match row.value("name")? {
        DataValue::Null => {
            let self_type = row.value("self_type")?;
            path.push(labels.of(to_uuid(self_type)?)?);
            let label = labels.of_impl(self_type, row.value("trait_type")?)?;
            let name = format!("{}{label}", row.get::<String>("sign")?);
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
