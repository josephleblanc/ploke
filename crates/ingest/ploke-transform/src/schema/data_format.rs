use std::collections::BTreeMap;

use cozo::{DataValue, Db, MemStorage, ScriptMutability};

use crate::error::TransformError;

/// A fingerprint of what is stored for some small packages and of the columns of all tables, one for each format so far, the current one last.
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
    "53cbf0f6-08be-535c-8fb5-6037fea60b0b",
    "d52cd31e-8f85-51f5-9df4-f3afeb68e115",
    "d7bedf96-1bb4-5eb5-8c59-16ee048d2e55",
    "c502aedf-9ee6-5e11-a079-851b4b882c7e",
    // `crate_feature.in_build`. From here on also of the columns of all tables, and of two packages with links.
    "f46e08a1-9444-51ad-a8aa-f15bf58b0c40",
    // `open_code_at` and `open_code_total`
    "0d5bc325-761f-5d30-9c3d-29f00a31e715",
    // The code of derives of `std`, and why it is missing. A trait of `std` in a path is no type.
    "5056a942-cbd0-5c91-af87-af4e8940ac65",
    // An answer about code is not whole if nothing says which release of Rust the package is for.
    "78032437-1b57-5187-92c3-ef7b7617a3e6",
    // A member has the features of the build around it. `crate_feature.in_tests`
    "3369da91-cfed-528d-9e0a-9e95f136cb23",
    // Types in code can come from other packages: `signatures`, `typed_with`, `exported_member`
    "6ba7c215-dd94-56b6-8b00-671c3399a0c4",
    // What calls of methods, operators and `Drop` lead to, by the types in the code; a call into `std` has the item there. Open is
    // what an item under an attribute macro says, and what a file that is switched off has.
    "0c828073-9b66-534c-8132-a3c032786eb1",
    // An import leads past a file that no build has. The packages here have such a file now.
    "9993e843-aac4-505e-bbca-5bba11a3b3de",
    // An operator leads to the method that it runs, and there are rows for `*` that is added (`Deref`) and for drops (`Drop`).
    "e92e8e05-b309-5f9d-9437-71483110a4b5",
    // A conversion is looked at when both types are known, also if that is later in the code: fewer `Deref` are open.
    // `quiet` is a new answer: an impl of `std` that runs nothing else, as `Clone` of `u8`.
    // An item that is written in code is an item of its own (`CodeItem`), and the code around it has nothing of it any more.
    "bfed6c4a-ba93-5f09-a5c7-c490e9ce8161",
    // `$crate` of another package is the first word of a path, where the empty word of `::` was.
    "6c2f0972-1cbc-5b80-a603-46a5e2767838",
    // So is `$crate` for the paths that derives of `std` and serde write. A path that a macro of another edition wrote has a first
    // word that says where it starts.
    "ac0cb5a2-2771-56f6-976f-5cb28532580f",
];

/// What the stored rows mean, IDs and values, and which columns there are. Tables and columns are also compared by themselves.
///
/// Negative without the feature `body_uses`, which is on by default. Each build would open a database of the other kind,
/// and then fail each time it stores a crate, because the tables that `crate_ids` lists are not those it has.
pub const DATA_FORMAT: i64 = match cfg!(feature = "body_uses") {
    true => FORMATS.len() as i64,
    false => -(FORMATS.len() as i64),
};

/// The fingerprint of the current format, with the default features.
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
