use std::collections::BTreeMap;

use cozo::{DataValue, Db, MemStorage, ScriptMutability};

use crate::error::TransformError;

/// A fingerprint of what is stored for a small package, one for each format so far, the current one last.
///
/// A saved database of another format is refused, and its user has to index again. The test
/// `the_data_format_is_known` in `ploke-db` compares the last line and tells what to do when it differs. Never
/// remove a line: the number of a format is its place here.
const FORMATS: &[&str] = &[
    // 1 and 2 were written on `wren/run` only.
    "d88414ff-0e47-51ea-b446-1951dadd71ef",
    "82158a33-cc0f-57bc-9285-c9bfbd166439",
    "5196b47a-e421-52a1-8d5c-cbc596689cad",
    "3b91777f-ce7e-5cc7-aae0-02db8b2c24c4",
    "320152a7-9f71-5189-8a7e-9d07b0d51faf",
    "09dbf972-2b90-5539-ba5b-d0c07aa446a5",
    "347f32e2-89ab-54b2-b1dd-9b215a7ab556",
];

/// What the stored rows mean, IDs and values. Tables and columns are compared by themselves.
pub const DATA_FORMAT: i64 = FORMATS.len() as i64;

/// The fingerprint of the current format.
pub const FINGERPRINT: &str = FORMATS[FORMATS.len() - 1];

/// The table with the number of the format, one row.
pub const DATA_FORMAT_TABLE: &str = "data_format";

/// Creates the table with its row. Every database has it at the same time, 0, so that copying adds no history.
pub(super) fn create_data_format(db: &Db<MemStorage>) -> Result<(), TransformError> {
    let script = format!(
        "?[format, at] <- [[$format, [0, true]]]
         :create {DATA_FORMAT_TABLE} {{ format: Int, at: Validity }}"
    );
    let params = BTreeMap::from([("format".to_string(), DataValue::from(DATA_FORMAT))]);
    db.run_script(&script, params, ScriptMutability::Mutable)?;
    Ok(())
}
