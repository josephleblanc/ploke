//! The two lists: what is forbidden, and which code is protected. Both are text files for people.

use std::path::Path;

use super::facts::{Facts, PieceKind};
use crate::XtaskError;
use crate::compare_rustc::failed;

/// The kinds in `forbidden.txt`, each with a line `[kind]` above its functions.
#[derive(Debug, Default)]
pub struct Forbidden {
    pub kinds: Vec<String>,
    entries: Vec<Entry>,
}

#[derive(Debug)]
struct Entry {
    path: String,
    kind: usize,
}

/// `core` and `alloc` are parts of `std`, and the prelude is only another way to its names.
pub fn plain(path: &str) -> String {
    let (first, rest) = path.split_once("::").unwrap_or((path, ""));
    let rest = rest.strip_prefix("prelude::v1::").unwrap_or(rest);
    match first {
        "core" | "alloc" | "std" => format!("std::{rest}"),
        _ => path.to_string(),
    }
}

impl Forbidden {
    pub fn read(file: &Path) -> Result<Self, XtaskError> {
        let text = std::fs::read_to_string(file).map_err(|e| failed(file.display(), e))?;
        let list = Self::parse(&text).map_err(|e| failed(file.display(), e))?;
        // The kinds are bits of a number.
        match list.kinds.len() {
            1..=32 => Ok(list),
            count => Err(failed(
                file.display(),
                format!("{count} kinds, 1 to 32 are possible"),
            )),
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let mut list = Self::default();
        for line in lines(text) {
            if let Some(kind) = line
                .strip_prefix('[')
                .and_then(|line| line.strip_suffix(']'))
            {
                list.kinds.push(kind.to_string());
            } else if list.kinds.is_empty() {
                return Err(format!("`{line}` stands before the first [kind]"));
            } else if line.contains([' ', '*', '(']) {
                return Err(format!("`{line}` is not a path"));
            } else {
                list.entries.push(Entry {
                    path: plain(line),
                    kind: list.kinds.len() - 1,
                });
            }
        }
        Ok(list)
    }

    /// The kind of a function that is on the list, or is below a path that is. The longest path decides.
    pub fn kind_of(&self, path: &str) -> Option<usize> {
        let path = plain(path);
        let fits = |entry: &&Entry| {
            let rest = path.strip_prefix(&entry.path[..]);
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
        };
        let found = self.entries.iter().filter(fits);
        found
            .max_by_key(|entry| entry.path.len())
            .map(|entry| entry.kind)
    }

    /// Kind and path of each entry.
    pub fn entries(&self) -> impl Iterator<Item = (&str, &str)> {
        let entries = self.entries.iter();
        entries.map(|entry| (&self.kinds[entry.kind][..], &entry.path[..]))
    }
}

fn lines(text: &str) -> impl Iterator<Item = &str> {
    let lines = text
        .lines()
        .map(|line| line.split('#').next().unwrap_or("").trim());
    lines.filter(|line| !line.is_empty())
}

/// For each piece, by its number.
#[derive(Debug, Default)]
pub struct Guard {
    pub is_protected: Vec<bool>,
    pub is_entry: Vec<bool>,
    pub lines: usize,
}

impl Guard {
    /// Nothing is protected.
    pub fn none(facts: &Facts) -> Self {
        let none = vec![false; facts.pieces.len()];
        Self {
            is_protected: none.clone(),
            is_entry: none,
            lines: 0,
        }
    }

    /// `protect a::b` is `a::b` and all below it. `enter a::b::f` is one function there that others may call. A line that
    /// fits nothing is an error, and so is an entry that fits two functions: a list that is wrong must not look like a strict one.
    pub fn read(file: &Path, facts: &Facts) -> Result<Self, XtaskError> {
        let text = std::fs::read_to_string(file).map_err(|e| failed(file.display(), e))?;
        Self::parse(&text, facts).map_err(|e| failed(file.display(), e))
    }

    pub fn parse(text: &str, facts: &Facts) -> Result<Self, String> {
        let mut guard = Self::none(facts);
        let mut wrong = Vec::new();
        for line in lines(text) {
            guard.lines += 1;
            let (word, path) = line.split_once(' ').unwrap_or((line, ""));
            let path = path.trim();
            let mut fitting = Vec::new();
            for (number, piece) in facts.pieces.iter().enumerate() {
                let fits = match word {
                    "protect" => is_below(&piece.path, path),
                    "enter" => piece.path == path && piece.kind != PieceKind::Closure,
                    _ => return Err(format!("`{line}`: a line starts with `protect` or `enter`")),
                };
                if fits {
                    fitting.push(number);
                }
            }
            match (word, &fitting[..]) {
                (_, []) => wrong.push(format!("`{line}` fits nothing")),
                ("enter", [_, _, ..]) => {
                    wrong.push(format!("`{line}` fits {} functions", fitting.len()))
                }
                ("enter", [one]) if !guard.is_protected[*one] => {
                    wrong.push(format!("`{line}` is not in protected code"));
                }
                ("enter", _) => guard.is_entry[fitting[0]] = true,
                _ => fitting
                    .iter()
                    .for_each(|number| guard.is_protected[*number] = true),
            }
        }
        match wrong.is_empty() {
            true => Ok(guard),
            false => Err(wrong.join("\n")),
        }
    }
}

/// `<a::B as T>::f` is below `a` and `a::B`, as its code stands there.
pub fn is_below(piece: &str, path: &str) -> bool {
    [piece, piece.trim_start_matches('<')].iter().any(|piece| {
        let rest = piece.strip_prefix(path);
        rest.is_some_and(|rest| {
            rest.is_empty() || rest.starts_with("::") || rest.starts_with(" as ")
        })
    })
}
