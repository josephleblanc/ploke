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
    // 3 to 6 were written on `wren/m-save` only, before it had all other lanes.
    "450476de-58cc-578a-8ff8-acb3f2885187",
    "baae2d14-6803-51cd-89a5-0b4a161684ab",
    "de6eb91c-852b-584f-9249-325565c54b13",
    "2a4021ad-d93b-53a2-9308-bced9f761155",
    "34a553b4-f005-566c-b2a3-9268a5e86be7",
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
