//! Whether a line of the list about `std` names something that exists, asked of rustc.
//!
//! The check does not read `std` itself, so nothing showed that `std::intrinsics::abort` was renamed `abort_immediate` in
//! 1.101: `reach/doors.rs` printed it without a look, and the name is there, as `std::process::abort`. So the whole path is asked
//! of rustc: a small crate names each path in a function, and is compiled to metadata only, which links nothing and runs nothing.
//! `E0425`, `E0433` and `E0599` say that the path is not there. Any other answer says that it is: no error, `E0423` for a module,
//! a type or a macro, `E0282` for a generic function, `E0658` for an item of nightly Rust. Where it is defined is not asked here:
//! `reach/doors.rs` names each line with a real path for `--binary`.

use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;
use std::sync::{Mutex, OnceLock};

use crate::XtaskError;
use crate::compare_rustc::failed;

/// What rustc says of a path that is not there.
const NOT_THERE: [&str; 3] = ["E0425", "E0433", "E0599"];

/// What was asked of rustc so far, by path: whether it is not there.
fn asked() -> &'static Mutex<BTreeMap<String, bool>> {
    static ASKED: OnceLock<Mutex<BTreeMap<String, bool>>> = OnceLock::new();
    ASKED.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// Of each line about `std`, those that name nothing.
pub fn missing(lines: &[&str]) -> Result<Vec<String>, XtaskError> {
    let mut known = asked()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let todo: BTreeSet<&str> = lines
        .iter()
        .filter_map(|line| line.strip_prefix("std::").map(|_| *line))
        .filter(|line| !known.contains_key(*line))
        .collect();
    for (line, lost) in rustc_says(&todo)? {
        let was = known.get(&line).copied().unwrap_or(false);
        known.insert(line, was || lost);
    }
    Ok(lines
        .iter()
        .filter(|line| line.starts_with("std::") && known.get(**line) == Some(&true))
        .map(|line| format!("{line}: rustc has no such path, so it protects nothing"))
        .collect())
}

/// Compiles a crate that names each path, and tells of each path that rustc speaks of whether it is not there. Of the others it
/// speaks not: they are there.
fn rustc_says(lines: &BTreeSet<&str>) -> Result<Vec<(String, bool)>, XtaskError> {
    if lines.is_empty() {
        return Ok(Vec::new());
    }
    let folder = tempfile::tempdir().map_err(|e| failed("a folder for rustc", e))?;
    let mut text = String::from("#![allow(unused)]\n");
    for (number, line) in lines.iter().enumerate() {
        text += &format!("fn _{number}() {{ let _ = {line}; }}\n");
    }
    let file = folder.path().join("named.rs");
    std::fs::write(&file, text).map_err(|e| failed(file.display(), e))?;
    let output = Command::new("rustc")
        .args([
            "--edition",
            "2021",
            "--crate-type",
            "lib",
            "--emit=metadata",
        ])
        .arg("--out-dir")
        .arg(folder.path())
        .arg(&file)
        // Started here and not in `folder`: by the folder rustup decides which rustc it is.
        .output()
        .map_err(|e| failed("rustc", e))?;
    let said = String::from_utf8_lossy(&output.stderr);
    let mut lost = Vec::new();
    let mut code = None;
    for line in said.lines() {
        if let Some(found) = line.strip_prefix("error[") {
            code = found.split_once(']').map(|(code, _)| code.to_string());
        } else if let Some((_, place)) = line.trim().split_once("named.rs:")
            && let Some(number) = place
                .split(':')
                .next()
                .and_then(|number| number.parse::<usize>().ok())
        {
            // The first line of the file is the `allow`, so entry `n` is on line `n + 2`.
            let entry = number
                .checked_sub(2)
                .and_then(|number| lines.iter().nth(number).copied());
            let Some(entry) = entry else {
                return Err(failed(
                    file.display(),
                    format!("rustc speaks of line {number}: {line}"),
                ));
            };
            lost.push((
                entry.to_string(),
                code.as_deref()
                    .is_some_and(|code| NOT_THERE.contains(&code)),
            ));
            code = None;
        }
    }
    // A path that rustc does not speak of is there.
    Ok(lost)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_that_rustc_knows_is_there_also_when_it_is_of_nightly() {
        let lines = [
            "std::fs::File::lock",
            "std::arch",
            "std::arch::asm",
            "std::thread::Builder",
            "std::os::unix::fs::FileExt",
            "std::process::Command",
            "std::net::ToSocketAddrs",
            "std::intrinsics::abort_immediate",
            "std::thread::add_spawn_hook",
        ];
        assert_eq!(
            missing(&lines).expect("rustc answers"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_path_that_names_nothing_is_found_even_where_the_name_is() {
        let lines = [
            "std::fs::File::lock",
            "std::intrinsics::abort",
            "std::fs::lok",
            "std::arch::asmx",
        ];
        let missing = missing(&lines).expect("rustc answers");
        let lost: Vec<_> = missing.iter().map(String::as_str).collect();
        assert_eq!(
            lost,
            [
                "std::intrinsics::abort: rustc has no such path, so it protects nothing",
                "std::fs::lok: rustc has no such path, so it protects nothing",
                "std::arch::asmx: rustc has no such path, so it protects nothing"
            ]
        );
    }

    #[test]
    fn a_line_about_something_else_is_not_asked() {
        assert_eq!(
            missing(&["rayon::scope", "std", "duct"]).expect("rustc answers"),
            Vec::<String>::new()
        );
    }
}
