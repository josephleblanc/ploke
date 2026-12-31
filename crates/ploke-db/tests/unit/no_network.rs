//! A query of `cozo` can read a file from the web. ploke never does, so that part is left out of the build.

use cozo::{DataValue, ScriptMutability};
use ploke_db::Database;

#[test]
fn a_query_that_reads_from_the_web_is_an_error() {
    let db = Database::init_with_schema().expect("database");
    for reader in ["JsonReader", "CsvReader"] {
        let types = if reader == "CsvReader" {
            "types: ['Int']"
        } else {
            "fields: ['a']"
        };
        // Nothing listens here, so that a build with this part does not reach out either
        let query = format!("?[a] <~ {reader}(url: 'http://127.0.0.1:9/a', {types})");
        let answer = db.run_script(&query, Default::default(), ScriptMutability::Immutable);
        let error = format!("{:?}", answer.expect_err("no answer"));
        assert!(error.contains("`requests` is not enabled"), "{error}");
    }
    let rows = db.run_script(
        "?[a] <- [[1]]",
        Default::default(),
        ScriptMutability::Immutable,
    );
    assert_eq!(rows.expect("rows").rows, vec![vec![DataValue::from(1)]]);
}
