//! All rows of a database as text.
//!
//! A table begins with `@`, its name, how many of its columns are the key, and the names of the columns. Then one row in
//! a line, its values with tabs between them. The file is compressed by `gzip`, and equal rows give an equal file.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufWriter, Write as _};
use std::path::Path;
use std::process::{Command, Stdio};

use cozo::{DataValue, Num};
use ploke_db::Database;
use sha2::{Digest, Sha256};

use crate::XtaskError;
use crate::compare_rustc::failed;

/// What a package has that is not stored, as if it were a table.
pub const LEFT_OUT: &str = "(left out)";
/// Longer values are cut, with a hash of the whole.
const LONGEST: usize = 200;

/// The hash of `crate_context` covers the code of ploke too, so it differs after each change of ploke.
const OF_PLOKE: &str = "inputs_hash";

/// Returns the number of rows.
pub fn write(
    db: &Database,
    left_out: &[String],
    package: &Path,
    file: &Path,
) -> Result<usize, XtaskError> {
    let error = |e: &dyn std::fmt::Display| failed(file.display(), e);
    let mut gzip = Command::new("gzip")
        .arg("-1nc")
        .stdin(Stdio::piped())
        .stdout(File::create(file).map_err(|e| error(&e))?)
        .spawn()
        .map_err(|e| failed("gzip", e))?;
    let input = gzip
        .stdin
        .take()
        .ok_or_else(|| failed("gzip", "no input"))?;
    let mut out = BufWriter::new(input);
    let package = package.display().to_string();

    let mut count = 0;
    let mut line = String::new();
    if !left_out.is_empty() {
        let _ = writeln!(line, "@{LEFT_OUT}\t1\ttext");
        for text in left_out {
            push_text(text, &package, &mut line);
            line.push('\n');
        }
    }
    let query = |script: &str| db.raw_query(script).map_err(|e| failed(script, e));
    for table in query("::relations")?.rows {
        let Some(name) = table[0].get_str().filter(|name| !name.contains(':')) else {
            continue;
        };
        let columns = query(&format!("::columns {name}"))?.rows;
        let is_key = |column: &&Vec<DataValue>| column[1] == DataValue::from(true);
        let (keys, values): (Vec<_>, Vec<_>) = columns.iter().partition(is_key);
        let has_time = keys.iter().any(|key| key[0].get_str() == Some("at"));
        let names = |columns: &[&Vec<DataValue>]| {
            let names = columns.iter().filter_map(|column| column[0].get_str());
            let names = names.filter(|name| *name != "at");
            names.map(str::to_string).collect::<Vec<_>>()
        };
        let (keys, values) = (names(&keys), names(&values));
        let all = [&keys[..], &values[..]].concat();
        let at = if has_time { " @ 'NOW'" } else { "" };
        let list = all.join(", ");
        let rows = query(&format!("?[{list}] := *{name}{{ {list}{at} }}"))?.rows;
        if rows.is_empty() {
            continue;
        }
        count += rows.len();
        let _ = writeln!(line, "@{name}\t{}\t{}", keys.len(), all.join("\t"));
        for row in &rows {
            for (at, value) in row.iter().enumerate() {
                if at > 0 {
                    line.push('\t');
                }
                match all[at] == OF_PLOKE {
                    true => line.push_str("(not compared)"),
                    false => push(value, &package, &mut line),
                }
            }
            line.push('\n');
            if line.len() > 1 << 16 {
                out.write_all(line.as_bytes()).map_err(|e| error(&e))?;
                line.clear();
            }
        }
    }
    out.write_all(line.as_bytes()).map_err(|e| error(&e))?;
    let input = out.into_inner().map_err(|e| error(&e))?;
    drop(input);
    let done = gzip.wait().map_err(|e| failed("gzip", e))?;
    match done.success() {
        true => Ok(count),
        false => Err(error(&format!("gzip: {done}"))),
    }
}

fn push(value: &DataValue, package: &str, line: &mut String) {
    let _ = match value {
        DataValue::Null => write!(line, "~"),
        DataValue::Bool(value) => write!(line, "{value}"),
        DataValue::Num(Num::Int(value)) => write!(line, "{value}"),
        DataValue::Num(Num::Float(value)) => write!(line, "{value}"),
        DataValue::Uuid(value) => write!(line, "{}", value.0),
        DataValue::Str(text) => return push_text(text, package, line),
        DataValue::Bytes(bytes) => return push_cut(&hex(bytes), line),
        DataValue::List(values) => {
            let mut text = String::from("[");
            for (at, value) in values.iter().enumerate() {
                if at > 0 {
                    text.push(',');
                }
                push(value, package, &mut text);
            }
            text.push(']');
            return push_cut(&text, line);
        }
        other => return push_text(&format!("{other:?}"), package, line),
    };
}

/// In one line, and the same wherever the package is.
fn push_text(text: &str, package: &str, line: &mut String) {
    let text = text.replace(package, "<package>");
    line.push('"');
    push_cut(&text.escape_debug().to_string(), line);
    line.push('"');
}

fn push_cut(text: &str, line: &mut String) {
    let Some((end, _)) = text.char_indices().nth(LONGEST) else {
        line.push_str(text);
        return;
    };
    let hash = hex(&Sha256::digest(text.as_bytes())[..8]);
    let _ = write!(line, "{}..{} bytes {hash}", &text[..end], text.len());
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}
