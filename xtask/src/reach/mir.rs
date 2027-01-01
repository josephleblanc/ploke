//! `--mir`: rustc as the judge. It writes down every call and every drop of a function, also those that nobody wrote. If all of
//! them in a `clear` function lead to code that is `clear` too, then nothing forbidden is reached.
//!
//! The text that rustc writes is made for people, and can change with its version.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::process::Command;

use itertools::Itertools;

use super::facts::{Facts, PieceKind};
use super::lists::{Forbidden, Guard};
use super::spread::{Verdict, spread};
use crate::XtaskError;
use crate::compare_rustc::failed;

const FOLDER: &str = "target/reach-mir";

/// A function as rustc sees it.
pub(crate) struct Body {
    pub(crate) name: String,
    pub(crate) file: String,
    pub(crate) line: usize,
    pub(crate) calls: Vec<String>,
    /// The file and line of each of them.
    pub(crate) places: Vec<Option<(String, usize)>>,
    /// An overflow, an index or a division that is checked while it runs.
    pub(crate) can_panic: bool,
}

impl Body {
    /// The line of its impl: `m::<impl at src/lib.rs:3:1: 3:7>::go`. A derive has its impl after the methods before it in
    /// the file. 0 for a function that is in none.
    pub(crate) fn header(&self) -> usize {
        let header = self.name.rsplit_once("<impl at ");
        let line = header.and_then(|(_, place)| place.split(':').nth(1)?.parse().ok());
        line.unwrap_or_default()
    }
}

pub fn run(packages: &[String], forbidden: &Forbidden) -> Result<(), XtaskError> {
    if packages.is_empty() {
        return Err(XtaskError::new(super::USAGE));
    }
    let facts = super::facts_of(Path::new("."), forbidden)?;
    let spread = spread(&facts, forbidden, &Guard::none(&facts));
    let verdict = |piece: usize| spread.reach[piece].verdict;
    let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
    for (number, piece) in facts.pieces.iter().enumerate() {
        by_name.entry(last(&piece.path)).or_default().push(number);
    }
    for package in packages {
        let bodies = bodies(package)?;
        let of_package = package.split('+').next().unwrap_or_default();
        let of_package = of_package.replace('-', "_");
        let mut with_body = vec![false; facts.pieces.len()];
        let own = facts
            .pieces
            .iter()
            .filter(|piece| piece.package == of_package);
        let own = own.filter_map(|piece| piece.path.trim_start_matches('<').split("::").nth(1));
        let ours: HashSet<_> = own
            .chain(facts.pieces.iter().map(|piece| &piece.package[..]))
            .collect();
        let (mut unknown, mut looked_at, mut panics) = (0, 0, 0);
        let mut open = HashSet::new();
        let mut sources: HashMap<&str, String> = HashMap::new();
        let mut missing = std::collections::BTreeSet::new();
        let mut compared: BTreeMap<Verdict, usize> = BTreeMap::new();
        let mut faults: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        for body in &bodies {
            let Some(piece) = piece_of(&facts, &by_name, body) else {
                unknown += 1;
                let text = sources
                    .entry(&body.file)
                    .or_insert_with(|| std::fs::read_to_string(&body.file).unwrap_or_default());
                if is_written_at(text, body) {
                    missing.insert((&body.file[..], body.line, last(&body.name)));
                }
                continue;
            };
            if !with_body[piece] {
                *compared.entry(verdict(piece)).or_default() += 1;
            }
            with_body[piece] = true;
            let is_judged = verdict(piece) == Verdict::Clear;
            if is_judged {
                looked_at += body.calls.len();
            }
            if is_judged && body.can_panic {
                panics += 1;
                if !spread.reach[piece].can_panic {
                    println!(
                        "\ncan panic, and check-reach does not say so: {}",
                        facts.pieces[piece].path
                    );
                }
            }
            for call in &body.calls {
                let kind = forbidden.kind_of(call);
                let named = by_name
                    .get(last(call))
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let path_of = |one: usize| &facts.pieces[one].path[..];
                let named = named.iter().copied();
                let mut named: Vec<_> = named
                    .filter(|one| is_named(path_of(*one), call, &ours))
                    .collect();
                // Impls don't overlap, so the one for this type is the one that runs.
                if named.iter().any(|one| is_for_type(path_of(*one), call)) {
                    named.retain(|one| is_for_type(path_of(*one), call));
                }
                let is_clear =
                    !named.is_empty() && named.iter().all(|one| verdict(*one) == Verdict::Clear);
                if kind.is_none() && (is_clear || is_builtin(call)) {
                    continue;
                }
                open.insert(piece);
                if is_judged {
                    let word = if kind.is_some() { "FORBIDDEN " } else { "" };
                    faults
                        .entry(format!("{word}{call}"))
                        .or_default()
                        .push(&facts.pieces[piece].path);
                }
            }
        }
        let clear = facts.pieces.iter().enumerate().filter(|(number, piece)| {
            let is_function = matches!(piece.kind, PieceKind::Function | PieceKind::Method);
            is_function
                && !piece.is_test
                && piece.package == of_package
                && verdict(*number) == Verdict::Clear
        });
        let (seen, unseen): (Vec<_>, Vec<_>) = clear.partition(|(number, _)| with_body[*number]);
        println!(
            "\n{package}: {} functions and closures in the MIR, {unknown} that no piece of code fits",
            bodies.len()
        );
        println!(
            "  functions written in the source without a piece: {}. The graph lacks them, or has them at a macro call. What they call was not compared",
            missing.len()
        );
        for (file, line, name) in missing {
            println!("    without a piece: {name} {file}:{line}");
        }
        let compared = compared
            .iter()
            .map(|(verdict, count)| format!("{} {count}", verdict.label()));
        println!("  pieces with a body there: {}", compared.format(", "));
        println!(
            "  clear functions: {} compared, {} not in the MIR",
            seen.len(),
            unseen.len()
        );
        for (_, piece) in unseen {
            println!(
                "    not compared: {} {}:{}",
                piece.path, piece.file, piece.line
            );
        }
        println!(
            "  {looked_at} calls and drops in clear functions, of which lead to code that is not clear: {}",
            faults.len()
        );
        println!("  clear functions with a check that can panic: {panics}");
        let unclear = (0..with_body.len())
            .filter(|piece| with_body[*piece] && verdict(*piece) == Verdict::CannotTell);
        let (found, harmless): (Vec<_>, Vec<_>) = unclear.partition(|piece| open.contains(piece));
        println!(
            "  the same question for `can't tell`: {} have such a call, {} have none and could be clear",
            found.len(),
            harmless.len()
        );
        for (call, callers) in &faults {
            println!("    {:>4}  {call}   in {}", callers.len(), callers[0]);
        }
    }
    Ok(())
}

/// `package` can have features: `ploke-core+json`. Without them it is built with its default ones, not with those that the
/// rest of the workspace turns on.
pub(super) fn bodies(package: &str) -> Result<Vec<Body>, XtaskError> {
    let (package, features) = package.split_once('+').unwrap_or((package, ""));
    let folder = std::path::absolute(FOLDER).map_err(|e| failed(FOLDER, e))?;
    std::fs::create_dir_all(&folder).map_err(|e| failed(FOLDER, e))?;
    let file = folder.join(format!("{package}.mir"));
    let output = Command::new("cargo")
        .args([
            "rustc",
            "--locked",
            "--quiet",
            "-p",
            package,
            "--lib",
            "--target-dir",
        ])
        .arg(&folder)
        .args(["--features", &features.replace('+', ",")])
        .arg("--")
        .arg(format!("--emit=mir={}", file.display()))
        .args([
            "-Zmir-opt-level=0",
            "-Zmir-include-spans=on",
            "-Ztrim-diagnostic-paths=no",
        ])
        // Only the text is needed, and debug information takes gigabytes.
        .env("RUSTC_BOOTSTRAP", "1")
        .envs([("CARGO_PROFILE_DEV_DEBUG", "0"), ("CARGO_INCREMENTAL", "0")])
        .output()
        .map_err(|e| failed("cargo", e))?;
    if !output.status.success() {
        return Err(failed(package, String::from_utf8_lossy(&output.stderr)));
    }
    let text = std::fs::read_to_string(&file).map_err(|e| failed(file.display(), e))?;
    Ok(read(&text))
}

pub(crate) fn read(text: &str) -> Vec<Body> {
    let mut bodies = Vec::new();
    let mut types: HashMap<&str, &str> = HashMap::new();
    let mut now: Option<Body> = None;
    for line in text.lines() {
        if let Some(header) = line.strip_prefix("fn ") {
            let end = header
                .find("(_1: ")
                .or_else(|| header.find("() -> "))
                .unwrap_or(header.len());
            types.clear();
            types.extend(parts(&header[end..]).filter_map(|part| part.split_once(": ")));
            now = Some(Body {
                name: header[..end].to_string(),
                file: String::new(),
                line: 0,
                calls: Vec::new(),
                places: Vec::new(),
                can_panic: false,
            });
        } else if line == "}" {
            bodies.extend(now.take());
        }
        let Some(body) = &mut now else { continue };
        let (code, comment) = line.split_once(" // ").unwrap_or((line, ""));
        let code = code.trim();
        let place = comment.split_once(" at ").map(|(_, place)| {
            let mut parts = place.split(':');
            let file = parts.next().unwrap_or_default().to_string();
            let line = parts.next().and_then(|line| line.parse().ok());
            (file, line.unwrap_or_default())
        });
        if body.file.is_empty()
            && let Some((file, line)) = place.clone()
        {
            (body.file, body.line) = (file, line);
        }
        if let Some((name, of)) = code
            .strip_prefix("let ")
            .and_then(|code| code.split_once(": "))
        {
            types.insert(name.trim_start_matches("mut "), of.trim_end_matches(';'));
        } else if code.starts_with("assert(") {
            // rustc's own checks of pointers in debug builds are not of the code
            let of_pointers = [
                "misaligned pointer dereference",
                "null pointer dereference occurred",
                "null reference produced",
            ];
            body.can_panic |= !of_pointers.iter().any(|text| code.contains(text));
        } else if let Some(dropped) = code.strip_prefix("drop(") {
            let what = dropped
                .split_once(") -> ")
                .map_or(dropped, |(what, _)| what);
            body.calls
                .push(format!("drop of {}", type_of(what, &types)));
            body.places.push(place);
        } else if let Some((_, value)) = code.split_once(" = ")
            && (code.contains(") -> [") || code.contains(") -> unwind") || code.contains(") -> bb"))
        {
            let called = callee(value);
            // A name that holds one function has a type that says which: `fn(u8) -> u8 {m::go}`.
            let local = called
                .strip_prefix("move ")
                .or(called.strip_prefix("copy "));
            let named = local
                .and_then(|name| types.get(name)?.strip_suffix('}')?.rsplit_once(" {"))
                .filter(|(ty, _)| ty.contains("fn("));
            let called = named.map_or(called, |(_, name)| name);
            body.calls.push(without_generics(called));
            body.places.push(place);
        }
    }
    bodies
}

/// `(_1: u8, _2: Map<A, B>) -> ..` is `_1: u8` and `_2: Map<A, B>`.
fn parts(header: &str) -> impl Iterator<Item = &str> {
    let mut parts = Vec::new();
    let (mut depth, mut start, mut before) = (0, 1, ' ');
    for (at, letter) in header.char_indices() {
        match letter {
            '(' | '<' | '[' | '{' => depth += 1,
            '>' if before == '-' => {}
            ')' | '>' | ']' | '}' => {
                depth -= 1;
                if depth == 0 {
                    parts.push(&header[start..at]);
                    break;
                }
            }
            ',' if depth == 1 => {
                parts.push(&header[start..at]);
                start = at + 1;
            }
            _ => {}
        }
        before = letter;
    }
    parts.into_iter().map(str::trim)
}

/// The type of `_3`, `(_3.1: Vec<u8>)`, or `(*_3)`.
fn type_of<'t>(place: &'t str, types: &HashMap<&str, &'t str>) -> &'t str {
    if let Some(known) = types.get(place) {
        return known;
    }
    let inner = place
        .strip_prefix('(')
        .and_then(|place| place.strip_suffix(')'));
    let Some(inner) = inner else { return place };
    if let Some(of) = inner.strip_prefix('*') {
        let of = type_of(of, types).trim_start_matches(['&', '*']);
        return of.trim_start_matches("mut ").trim_start_matches("const ");
    }
    let mut depth = 0;
    let mut found = place;
    for (at, letter) in inner.char_indices() {
        match letter {
            '(' => depth += 1,
            ')' => depth -= 1,
            ':' if depth == 0 && inner[at..].starts_with(": ") => {
                found = &inner[at + 2..];
                break;
            }
            _ => {}
        }
    }
    found
}

/// `std::mem::swap::<T>(move _1, move _2) -> [..]` is `std::mem::swap::<T>`.
fn callee(value: &str) -> &str {
    let mut depth = 0;
    let mut before = ' ';
    for (at, letter) in value.char_indices() {
        match letter {
            '<' => depth += 1,
            '>' if before != '-' => depth -= 1,
            '(' if depth == 0 => return &value[..at],
            _ => {}
        }
        before = letter;
    }
    value
}

/// `Vec::<T>::new` is `Vec::new`. `<T as Trait>::f` stays, without what is in `Trait<..>`.
pub(crate) fn without_generics(path: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    let mut before = ' ';
    for (at, letter) in path.char_indices() {
        let is_open = letter == '<' && at != 0;
        if is_open {
            depth += 1;
        }
        if depth == 0 {
            out.push(letter);
        }
        if letter == '>' && before != '-' && depth > 0 {
            depth -= 1;
        }
        before = letter;
    }
    out.replace("::::", "::").trim_end_matches("::").to_string()
}

pub(crate) fn last(path: &str) -> &str {
    path.rsplit("::")
        .find(|part| !part.starts_with("{closure"))
        .unwrap_or(path)
}

/// The function that was written there: the last one with this name that starts before the first line of the body. A closure
/// counts as part of the function around it.
pub(super) fn piece_of(
    facts: &Facts,
    by_name: &HashMap<&str, Vec<usize>>,
    body: &Body,
) -> Option<usize> {
    let header = body.header();
    let named = by_name.get(last(&body.name))?.iter().copied();
    let fitting = named.filter(|number| {
        let piece = &facts.pieces[*number];
        let is_function = matches!(piece.kind, PieceKind::Function | PieceKind::Method);
        is_function
            && body.file.ends_with(&piece.file)
            && (header..=body.line).contains(&piece.line)
    });
    fitting.max_by_key(|number| facts.pieces[*number].line)
}

/// Whether the function has its own words at that place, unlike one that a derive or macro made. A closure does not count.
fn is_written_at(text: &str, body: &Body) -> bool {
    let start = format!("fn {}", last(&body.name));
    // The place is that of the result, which can stand some lines below the name.
    let before = text.lines().take(body.line).collect::<Vec<_>>();
    let near = before.iter().rev().take(12);
    !body.name.contains("{closure")
        && near.into_iter().any(|line| {
            let rest = line.split_once(&start).map(|(_, rest)| rest);
            rest.is_some_and(|rest| rest.starts_with(['(', '<']))
        })
}

/// `<a::B as c::D>::e` is `(a::B, Some(c::D))`, and `a::B::e` is `(a::B, None)`.
pub(crate) fn type_and_trait(path: &str) -> (&str, Option<&str>) {
    let before = |path| path_before(path).unwrap_or_default();
    match path
        .strip_prefix('<')
        .and_then(|path| path.split_once(" as "))
    {
        Some((of, rest)) => (of, Some(before(rest).trim_end_matches('>'))),
        None => (before(path), None),
    }
}

pub(super) fn path_before(path: &str) -> Option<&str> {
    path.rsplit_once("::").map(|(before, _)| before)
}

pub(super) fn first(path: &str) -> &str {
    path.trim_start_matches(['&', '<', ' '])
        .split("::")
        .next()
        .unwrap_or_default()
}

/// Whether a call can mean the piece `path`. `ours` are the first names of paths that lead to code that was read: rustc leaves out
/// the package if it is its own. For a trait every impl of it counts, whatever the type.
pub(super) fn is_named(path: &str, call: &str, ours: &HashSet<&str>) -> bool {
    let (of, by) = type_and_trait(call);
    if !ours.contains(first(of))
        && !by.is_some_and(|by| ours.contains(first(by)))
        && call.contains("::")
    {
        return false;
    }
    let short = |path: &str| path.rsplit("::").next().unwrap_or_default().to_string();
    let own = type_and_trait(path).0;
    by.is_some()
        || short(of) == short(own)
        || path_before(of).is_none()
        // For some methods rustc says only the module of the type
        || path_before(own).is_some_and(|module| short(of) == short(module))
}

/// Whether the piece `path` is in the impl of a trait for the type that the call names.
fn is_for_type(path: &str, call: &str) -> bool {
    match (type_and_trait(path), type_and_trait(call)) {
        ((own, Some(_)), (of, Some(_))) => {
            // A name alone can be a parameter
            path_before(of).is_some() && path_before(own).is_some() && last(own) == last(of)
        }
        _ => false,
    }
}

/// Operators between numbers and references to them, which are functions for rustc.
pub(super) fn is_builtin(call: &str) -> bool {
    let of = call
        .strip_prefix('<')
        .and_then(|call| call.split_once(" as std::"));
    of.is_some_and(|(of, name)| {
        let of = of.trim_start_matches(['&', ' ']);
        let is_number =
            super::source::NUMBERS.contains(&of) || matches!(of, "bool" | "char" | "str");
        // `?` on an `Option` only returns. On a `Result` it can run a `From`.
        let is_option = of == "std::option::Option"
            && matches!(
                name,
                "ops::Try>::branch" | "ops::FromResidual>::from_residual"
            );
        is_option || is_number && (name.starts_with("ops::") || name.starts_with("cmp::"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_impl_for_a_type_is_known_by_its_name() {
        let call = "<tools::Lamp as tools::Tool>::name";
        assert!(is_for_type("<ours::tools::Lamp as Tool>::name", call));
        assert!(!is_for_type("<ours::tools::Cup as Tool>::name", call));
        assert!(!is_for_type("<T as Tool>::name", call));
        assert!(!is_for_type(
            "<ours::T as Tool>::name",
            "<T as tools::Tool>::name"
        ));
    }

    #[test]
    fn calls_and_drops_are_read() {
        let text = "\
fn m::<impl at src/lib.rs:3:1: 3:7>::go(_1: Map<u8, u8>, _3: (Lamp, u8)) -> () {
    let mut _0: ();              // return place in scope 0 at src/lib.rs:4:5: 4:9
    let mut _2: std::string::String; // in scope 0 at src/lib.rs:5:9: 5:10
    bb0: {
        _2 = std::iter::once::<fn(u8) -> u8>(move _1) -> [return: bb1, unwind continue]; // scope 0 at src/lib.rs:5:9: 5:20
        _3 = <T as std::convert::From<u8>>::from(const 1_u8) -> [return: bb1, unwind continue]; // scope 0 at src/lib.rs:5:9: 5:20
        assert(!move (_4.1: bool), \"attempt to add\") -> [success: bb1, unwind continue]; // scope 0 at src/lib.rs:5:9: 5:20
        _4 = Add(copy _5, const 1_u8); // scope 0 at src/lib.rs:5:9: 5:20
        drop(_2) -> [return: bb2, unwind continue]; // scope 0 at src/lib.rs:6:5: 6:6
        drop(_1) -> [return: bb2, unwind continue]; // scope 0 at src/lib.rs:6:5: 6:6
        drop((_3.0: Lamp)) -> [return: bb2, unwind continue]; // scope 0 at src/lib.rs:6:5: 6:6
    }
}
";
        let bodies = read(text);
        assert_eq!(bodies.len(), 1);
        assert!(bodies[0].can_panic);
        assert_eq!((&bodies[0].file[..], bodies[0].line), ("src/lib.rs", 4));
        assert_eq!(last(&bodies[0].name), "go");
        assert_eq!(
            bodies[0].calls,
            [
                "std::iter::once",
                "<T as std::convert::From>::from",
                "drop of std::string::String",
                "drop of Map<u8, u8>",
                "drop of Lamp"
            ]
        );
    }
}
