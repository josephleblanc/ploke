//! `cargo xtask compare-rustc --std <library>`: whether the record of `std` has each trait, type, impl, method, function
//! and const that rustdoc sees in the same source, and nothing else.
//!
//! rustdoc writes JSON here, which needs `RUSTC_BOOTSTRAP=1`: this is a check for the people who work on ploke, and ploke
//! itself does not do it. Only names are compared. What the types in a signature are is asked of rustc elsewhere.
//!
//! rustdoc sets `cfg(doc)`, which brings in Windows and all processors. So only files count that the compiled library was
//! made from; `StdSource::read` has checked them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use serde_json::Value;
use syn_parser::error::SynParserError;
use syn_parser::parser::ParsedCodeGraph;
use syn_parser::parser::std_source::{Compiler, StdSource, StdVersion};
use syn_parser::resolve::impls::{Impls, Member, OutsideLinks, StdRecord};
use syn_parser::resolve::module_tree::ModuleTree;

use super::{XtaskError, failed};

/// Traits that the compiler gives to types without an impl in the source. rustdoc has some of them, and the record has a
/// rule that a question about one of them is open.
const WITHOUT_SOURCE: [&str; 2] = ["StructuralPartialEq", "TrivialClone"];

/// Each difference whose cause is known, below its cause.
const EXPLAINED: &str = include_str!("standard.txt");

/// How often each line is there.
pub(super) type Lines = BTreeMap<String, usize>;

/// Where the record is kept.
const WORK: &str = "target/compare-rustc/std";

/// What the source of `std` says, if the questions are to be asked with it.
static WHOLE: OnceLock<StdRecord> = OnceLock::new();

/// From now on ploke knows all of `std`, not only the part that is written in `std_items.rs`. Needs `rust-src`.
pub fn use_whole() -> Result<(), XtaskError> {
    let error = |e: &dyn std::fmt::Display| XtaskError::new(e.to_string());
    let rustc = Path::new("rustc");
    let version = StdVersion::ask(rustc, None).map_err(|e| error(&e))?;
    let library = sysroot()?.join("lib/rustlib/src/rust/library");
    let source = source_of(rustc, &version, &library)?;
    let record = StdRecord::make(Path::new(WORK), &version, &source).map_err(|e| error(&e))?;
    let _ = WHOLE.set(record);
    Ok(())
}

/// The impls that each target can use.
pub fn impls_of_trees<'a>(
    graph: &'a ParsedCodeGraph,
    trees: &'a [ModuleTree],
) -> Result<Vec<Impls<'a>>, SynParserError> {
    // rustc is asked about the library as it is without tests.
    let package = Member::read(graph, trees, OutsideLinks::default())?.without_tests();
    match WHOLE.get() {
        Some(record) => package.impls_with(&[], record),
        None => package.impls(&[]),
    }
}

fn sysroot() -> Result<PathBuf, XtaskError> {
    let root = Command::new("rustc").arg("--print=sysroot").output();
    let root = root.map_err(|e| failed("rustc", e))?.stdout;
    let root = String::from_utf8(root).map_err(|e| failed("rustc", e))?;
    Ok(PathBuf::from(root.trim()))
}

fn source_of(rustc: &Path, version: &StdVersion, library: &Path) -> Result<StdSource, XtaskError> {
    let libraries = sysroot()?.join("lib/rustlib").join(&version.target);
    Ok(StdSource {
        folder: library.to_path_buf(),
        libraries: libraries.join("lib"),
        compiler: Compiler::ask(rustc, version).map_err(|e| XtaskError::new(e.to_string()))?,
    })
}

/// The source of `std` in `library`, for the installed `rustc`.
pub fn source_in(library: &Path) -> Result<(StdVersion, StdSource), XtaskError> {
    let rustc = Path::new("rustc");
    let version = StdVersion::ask(rustc, None).map_err(|e| failed("rustc", e))?;
    let source = source_of(rustc, &version, library)?;
    Ok((version, source))
}

pub fn run(library: &str) -> Result<(), XtaskError> {
    let library = Path::new(library);
    let work = Path::new(WORK);
    std::fs::create_dir_all(work).map_err(|e| failed(work.display(), e))?;
    let error = |e: &dyn std::fmt::Display| XtaskError::new(e.to_string());
    let (version, source) = source_in(library)?;
    let mut seen = Lines::new();
    for name in source.packages().map_err(|e| error(&e))? {
        let files = source.read(name).map_err(|e| error(&e))?.files;
        // Not each: `std` has the files of `backtrace` too.
        let is_root = |file: &&String| {
            let folder = file.strip_suffix("/src/lib.rs");
            let folder = folder.map(|path| path.strip_prefix("library/").unwrap_or(path));
            folder.is_some_and(|folder| folder == name || folder.starts_with(&format!("{name}-")))
        };
        let first = files.iter().find(is_root);
        let first = first.ok_or_else(|| XtaskError::new(format!("{name} has no root")))?;
        // `library/core/src/lib.rs`, or `hashbrown-0.17.1/src/lib.rs`.
        let folder = match first.strip_prefix("library/") {
            Some(_) => library
                .parent()
                .expect("it is called `library`")
                .to_path_buf(),
            None => library.join("vendor"),
        };
        let json = json_of(name, &folder, first, work, &source.libraries)?;
        add(&mut seen, lines_of(&json, &folder, Some(&files))?);
    }
    // Made anew each time: one that is there can come from another state of the reader.
    let record = StdRecord::make(work, &version, &source).map_err(|e| error(&e))?;
    let mut own = Lines::new();
    // rustdoc has no items without a name.
    add(
        &mut own,
        record.items().into_iter().filter(|line| line != "const _"),
    );
    let found = differences(&seen, &own);
    let unexplained = against(&found, EXPLAINED);
    let all: usize = seen.values().sum();
    println!(
        "rustdoc has {all} items. Different are {}, not explained {}",
        found.len(),
        unexplained.len()
    );
    unexplained.iter().for_each(|line| println!("{line}"));
    match unexplained.is_empty() {
        true => Ok(()),
        false => Err(XtaskError::new(
            "the record of `std` is not what rustdoc sees",
        )),
    }
}

/// What each package is built with, but for `core` and `alloc`, which need nothing: edition, `cfg`, other packages (with
/// the name that they have in the toolchain, if it is another).
fn built_with(name: &str) -> (&str, &[&str], &[&str]) {
    match name {
        "libc" => (
            "2021",
            &[
                "feature=\"rustc-dep-of-std\"",
                "feature=\"align\"",
                "libc_const_extern_fn",
            ],
            &["rustc_std_workspace_core=rustc_std_workspace_core"],
        ),
        "hashbrown" => (
            "2024",
            &[
                "feature=\"rustc-dep-of-std\"",
                "feature=\"nightly\"",
                "feature=\"core\"",
                "feature=\"alloc\"",
                "feature=\"rustc-internal-api\"",
            ],
            &[
                "core=rustc_std_workspace_core",
                "alloc=rustc_std_workspace_alloc",
            ],
        ),
        "std" => (
            "2024",
            &[
                "feature=\"backtrace\"",
                "feature=\"panic-unwind\"",
                "backtrace_in_libstd",
            ],
            &[
                "alloc",
                "core",
                "hashbrown",
                "libc",
                "cfg_if",
                "std_detect",
                "addr2line",
                "object",
                "miniz_oxide",
                "rustc_demangle",
                "unwind",
                "panic_unwind",
                "panic_abort",
            ],
        ),
        _ => ("2024", &[], &[]),
    }
}

/// `lib<name>-<hash>.rmeta`.
fn compiled(libraries: &Path, name: &str) -> Result<std::path::PathBuf, XtaskError> {
    let entries = std::fs::read_dir(libraries).map_err(|e| failed(libraries.display(), e))?;
    let start = format!("lib{name}-");
    let mut files = entries.flatten().map(|entry| entry.path()).filter(|path| {
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        file.starts_with(&start) && file.ends_with(".rmeta")
    });
    files
        .next()
        .ok_or_else(|| failed(libraries.display(), format!("it has no `{name}`")))
}

fn json_of(
    name: &str,
    folder: &Path,
    root: &str,
    work: &Path,
    libraries: &Path,
) -> Result<Value, XtaskError> {
    const OPTIONS: [&str; 7] = [
        "--crate-type=lib",
        "-Zunstable-options",
        "--output-format=json",
        "--document-private-items",
        "--document-hidden-items",
        "-Zforce-unstable-if-unmarked",
        "--cap-lints=allow",
    ];
    let (edition, names, packages) = built_with(name);
    let mut rustdoc = Command::new("rustdoc");
    rustdoc
        .env("RUSTC_BOOTSTRAP", "1")
        .env("STD_ENV_ARCH", std::env::consts::ARCH)
        .args(OPTIONS)
        .args(names.iter().map(|name| format!("--cfg={name}")))
        .args(["--edition", edition, "--crate-name", name, "-o"])
        .arg(work)
        .arg(folder.join(root));
    for used in packages {
        // Without a file it is looked for in the toolchain.
        rustdoc.arg(match used.split_once('=') {
            Some((as_name, package)) => {
                let file = compiled(libraries, package)?;
                format!("--extern={as_name}={}", file.display())
            }
            None => format!("--extern={used}"),
        });
    }
    let done = rustdoc.output().map_err(|e| failed("rustdoc", e))?;
    if !done.status.success() {
        let said = String::from_utf8_lossy(&done.stderr);
        let said = said.lines().take(20).collect::<Vec<_>>().join("\n");
        return Err(XtaskError::new(format!("rustdoc, {name}: {said}")));
    }
    let file = work.join(format!("{name}.json"));
    let text = std::fs::read(&file).map_err(|e| failed(file.display(), e))?;
    std::fs::remove_file(&file).map_err(|e| failed(file.display(), e))?;
    serde_json::from_slice(&text).map_err(|e| failed(file.display(), e))
}

pub(super) fn add(lines: &mut Lines, new: impl IntoIterator<Item = String>) {
    for line in new {
        *lines.entry(line).or_default() += 1;
    }
}

/// What only `seen` has is `missing`, and what only `own` has is `extra`.
pub(super) fn differences(seen: &Lines, own: &Lines) -> Vec<String> {
    let more = |what: &'static str, a: &Lines, b: &Lines| {
        let lines = a.iter().flat_map(move |(line, count)| {
            let other = b.get(line).copied().unwrap_or(0);
            std::iter::repeat_n(format!("{what} {line}"), count.saturating_sub(other))
        });
        lines.collect::<Vec<_>>()
    };
    let by_compiler = |line: &String| {
        let of_trait = line
            .strip_prefix("missing impl ")
            .and_then(|line| line.split_once(" for "));
        of_trait.is_some_and(|(name, _)| WITHOUT_SOURCE.contains(&name))
    };
    let mut found = more("missing", seen, own);
    found.retain(|line| !by_compiler(line));
    found.extend(more("extra", own, seen));
    found
}

/// The differences that have no cause in `explained`, and the lines of it that are no difference any more.
pub(super) fn against(found: &[String], explained: &str) -> Vec<String> {
    let lines = explained.lines();
    let mut left: Vec<_> = lines
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    let mut wrong = Vec::new();
    for line in found {
        match left.iter().position(|known| known == line) {
            Some(at) => {
                left.swap_remove(at);
            }
            None => wrong.push(line.clone()),
        }
    }
    wrong.extend(
        left.iter()
            .map(|line| format!("no difference any more: {line}")),
    );
    wrong
}

fn text<'v>(value: &'v Value, name: &str) -> &'v str {
    value[name].as_str().unwrap_or_default()
}

fn last(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}

/// The items of the package itself that are in one of `files`, or in any below `folder`, in the form of `StdRecord::items`.
pub(super) fn lines_of(
    json: &Value,
    folder: &Path,
    files: Option<&BTreeSet<String>>,
) -> Result<Vec<String>, XtaskError> {
    let index = json["index"].as_object();
    let index = index.ok_or_else(|| XtaskError::new("rustdoc wrote no items"))?;
    let of_id = |id: &Value| {
        let key = id.as_str().map_or_else(|| id.to_string(), str::to_string);
        index.get(&key)
    };
    let mut inside = std::collections::HashSet::new();
    let mut lines = Vec::new();
    let names = |ids: &Value| {
        let ids = ids.as_array().into_iter().flatten();
        let mut names: Vec<_> = ids
            .filter_map(of_id)
            .map(|item| text(item, "name"))
            .collect();
        names.sort_unstable();
        match names.is_empty() {
            true => String::new(),
            false => format!(" {{ {} }}", names.join(", ")),
        }
    };
    let is_compiled = |item: &Value| {
        let file = without_dots(Path::new(text(&item["span"], "filename")));
        let file = file.strip_prefix(folder).ok().and_then(Path::to_str);
        file.is_some_and(|file| files.is_none_or(|files| files.contains(file)))
    };
    let own = || index.values().filter(|item| item["crate_id"] == 0);
    for item in own() {
        for kind in ["impl", "trait"] {
            let ids = item["inner"][kind]["items"].as_array();
            inside.extend(ids.into_iter().flatten().map(Value::to_string));
        }
    }
    for item in own() {
        let name = text(item, "name");
        let Some((kind, of)) = item["inner"]
            .as_object()
            .and_then(|inner| inner.iter().next())
        else {
            continue;
        };
        if !is_compiled(item) {
            continue;
        }
        let is_free = !inside.contains(&item["id"].to_string());
        lines.push(match &kind[..] {
            "trait" => format!("trait {name}{}", names(&of["items"])),
            "struct" | "enum" | "union" => format!("type {name}"),
            "type_alias" => format!("alias {name}"),
            "function" if is_free => format!("fn {name}"),
            "constant" | "static" if is_free => format!("const {name}"),
            "impl" if of["is_synthetic"] == true || !of["blanket_impl"].is_null() => continue,
            "impl" => {
                let path = last(text(&of["trait"], "path"));
                let of_trait = match (path, of["is_negative"] == true) {
                    ("", _) => String::new(),
                    (path, true) => format!("!{path} for "),
                    (path, false) => format!("{path} for "),
                };
                let mut ty = &of["for"];
                while let Some(alias) = of_id(&ty["resolved_path"]["id"])
                    && let Some(behind) = alias["inner"].get("type_alias")
                {
                    ty = &behind["type"];
                }
                // The record has no value for `type Cast<T> = ..`, and a question about it stays open.
                let has_params = |id: &&Value| {
                    let item = of_id(id);
                    let params = item.and_then(|item| {
                        item["inner"]["assoc_type"]["generics"]["params"].as_array()
                    });
                    let is_time = |param: &Value| !param["kind"]["lifetime"].is_null();
                    params.is_some_and(|params| !params.iter().all(is_time))
                };
                // Only an impl from `derive(Eq)` has it. It does nothing, and the record leaves it out.
                let is_from_derive = |id: &&Value| {
                    of_id(id).is_some_and(|item| text(item, "name") == "assert_fields_are_eq")
                };
                let items = of["items"].as_array().into_iter().flatten();
                let items = items.filter(|id| !has_params(id) && !is_from_derive(id));
                let items = items.cloned().collect();
                format!("impl {of_trait}{}{}", head(ty), names(&Value::Array(items)))
            }
            _ => continue,
        });
    }
    Ok(lines)
}

/// `core/src/../../stdarch/a.rs` is `stdarch/a.rs`.
fn without_dots(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                plain.pop();
            }
            part => plain.push(part),
        }
    }
    plain
}

fn head(ty: &Value) -> String {
    let Some((kind, of)) = ty.as_object().and_then(|ty| ty.iter().next()) else {
        return "?".to_string();
    };
    match &kind[..] {
        "resolved_path" => last(text(of, "path")).to_string(),
        "primitive" if of == "never" => "!".to_string(),
        "primitive" => of.as_str().unwrap_or("?").to_string(),
        "generic" => "parameter".to_string(),
        "borrowed_ref" if of["is_mutable"] == true => "&mut".to_string(),
        "borrowed_ref" => "&".to_string(),
        "raw_pointer" if of["is_mutable"] == true => "*mut".to_string(),
        "raw_pointer" => "*const".to_string(),
        "slice" => "slice".to_string(),
        "array" => "array".to_string(),
        "tuple" => format!("tuple {}", of.as_array().map_or(0, Vec::len)),
        "function_pointer" => "fn".to_string(),
        "dyn_trait" => "dyn".to_string(),
        "qualified_path" => "projection".to_string(),
        _ => "?".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(all: &[&str]) -> Lines {
        let mut lines = Lines::new();
        add(&mut lines, all.iter().map(|line| line.to_string()));
        lines
    }

    #[test]
    fn a_planted_fault_is_found() {
        let source = [
            "impl Clone for Lamp { clone }",
            "impl Lamp { on, off }",
            "type Lamp",
            "impl TrivialClone for Lamp",
            "impl Drop for Guard { drop }",
        ];
        let explained = "# In the body of a function.\nmissing impl Drop for Guard { drop }\n";
        let judged = |own: &[&str]| against(&differences(&lines(&source), &lines(own)), explained);
        // The impl that the compiler gives is no fault, and the one in a body has a cause.
        assert_eq!(judged(&source[..3]), [""; 0]);
        assert_eq!(
            judged(&source[1..3]),
            ["missing impl Clone for Lamp { clone }"]
        );
        let without_method = [source[0], "impl Lamp { on }", source[2]];
        let expected = ["missing impl Lamp { on, off }", "extra impl Lamp { on }"];
        assert_eq!(judged(&without_method), expected);
        let twice = [source[0], source[0], source[1], source[2]];
        assert_eq!(judged(&twice), ["extra impl Clone for Lamp { clone }"]);
        let invented = [
            source[0],
            source[1],
            source[2],
            "impl TrivialClone for Desk",
        ];
        assert_eq!(judged(&invented), ["extra impl TrivialClone for Desk"]);
        let with_guard = [source[0], source[1], source[2], source[4]];
        let expected = ["no difference any more: missing impl Drop for Guard { drop }"];
        assert_eq!(judged(&with_guard), expected);
    }
}
