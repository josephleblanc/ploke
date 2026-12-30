use std::path::Path;

use ploke_error::DiagnosticInfo;
use ploke_transform::transform::CrateChange;
use serde::{Deserialize, Serialize};
use syn_parser::{
    SkippedTarget, UnparsedFile,
    error::SynParserError,
    parser::UnreadFile,
    parser::nodes::{ItemSpan, UnreadCause, UnreadItem},
};

const PARSE_NEXT_STEPS: &str = "Next steps:\n\
- Run the `cargo` tool call in the crate root (e.g., `cargo check`) to surface syntax or manifest issues.\n\
- Use `read_file` to inspect the failing files, then `non_semantic_patch` to fix them.\n\
- Paths must be absolute or workspace-root-relative (e.g., `crates/my-crate/src/lib.rs`).\n\
- Re-run parsing/indexing after fixes.";

pub fn format_parse_failure(target_dir: &Path, err: &SynParserError) -> String {
    format!(
        "Parse failed for crate: {target}\nReason: {error}\nSemantic tools (request_code_context/apply_code_edit) are unavailable until parsing succeeds.\n\n{next_steps}",
        target = target_dir.display(),
        error = err,
        next_steps = PARSE_NEXT_STEPS
    )
}

/// What to tell the user about the parts of a crate that are not in the database.
pub fn format_left_out(change: &CrateChange) -> Vec<String> {
    let targets = change.skipped_targets.iter().map(format_skipped_target);
    let items = change.unread_items.iter().map(format_unread_item);
    let script = change.build_script_problem.clone();
    let unread = change.unread_files.iter().map(format_unread_file);
    let unused = change.unused_files.iter().map(format_unused_file);
    let unnamed = change.unnamed_files.iter();
    let unnamed = unnamed.map(|path| format_unnamed_file(path));
    let others = script.into_iter().chain(unread).chain(unused);
    let others = others.chain(unnamed);
    targets.chain(items).chain(others).collect()
}

/// Without the name of the crate, so that it is the same for all crates of a workspace.
fn format_unread_file(file: &UnreadFile) -> String {
    format!(
        "Cannot read {path}: {error}\nUntil this is solved, ploke guesses which versions and features of other packages are used. Their macros and links to their items can be wrong or missing.",
        path = file.path.display(),
        error = file.error.trim_end(),
    )
}

fn format_unused_file(file: &UnparsedFile) -> String {
    format!(
        "Left out {path}, because no `mod` line leads to it and it is no list of Rust items.\nReason: {error}\nThis is right for a file that `include!` reads as a value. Else add a `mod` line and correct the file.",
        path = file.path.display(),
        error = file.error,
    )
}

fn format_unnamed_file(path: &str) -> String {
    format!(
        "Left out {path}, because its name is not UTF-8.\nNo `mod` line can name it, so Rust does not read it either. Rename it if it belongs to the crate."
    )
}

fn format_unread_item(item: &UnreadItem) -> String {
    let origin = match item.span {
        ItemSpan::Written { .. } => "",
        ItemSpan::Made { .. } => " that a macro call makes",
    };
    let lost = match item.cause {
        UnreadCause::Syntax => "It",
        UnreadCause::NoFile => "What should be in it",
    };
    format!(
        "Left out an item{origin} in {file}, because {cause}: {text}\n{lost} cannot be found or edited by name. The rest of the crate is up to date.",
        file = item.file.display(),
        cause = item.cause,
        text = item.text,
    )
}

/// What to tell the user about a test, example or bench that is not in the database.
fn format_skipped_target(target: &SkippedTarget) -> String {
    format!(
        "Left out {root}\nReason: {error}\nIts items cannot be found or edited by name until this is solved. The rest of the crate is up to date.",
        root = target.root.display(),
        error = target.error,
    )
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ParserDiagnosticField {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FlattenedParserDiagnostic {
    pub diagnostic_path: String,
    pub depth: usize,
    pub kind: String,
    pub summary: String,
    pub detail: Option<String>,
    pub source_path: Option<std::path::PathBuf>,
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub end_line: Option<usize>,
    pub end_column: Option<usize>,
    pub start: Option<usize>,
    pub end: Option<usize>,
    pub context: Vec<ParserDiagnosticField>,
    pub emission_site_file: Option<String>,
    pub emission_site_line: Option<u32>,
    pub emission_site_column: Option<u32>,
    pub backtrace: Option<String>,
}

pub fn extract_nested_parser_diagnostics(err: &SynParserError) -> Vec<FlattenedParserDiagnostic> {
    let mut diagnostics = Vec::new();
    flatten_parser_diagnostics(err, "root".to_string(), 0, &mut diagnostics);
    diagnostics
}

fn flatten_parser_diagnostics(
    err: &SynParserError,
    diagnostic_path: String,
    depth: usize,
    out: &mut Vec<FlattenedParserDiagnostic>,
) {
    let span = err.diagnostic_span();
    let emission_site = err.diagnostic_emission_site();
    out.push(FlattenedParserDiagnostic {
        diagnostic_path: diagnostic_path.clone(),
        depth,
        kind: err.diagnostic_kind().to_string(),
        summary: err.diagnostic_summary(),
        detail: err.diagnostic_detail(),
        source_path: err.diagnostic_source_path().map(|path| path.to_path_buf()),
        line: span.and_then(|span| span.line()),
        column: span.and_then(|span| span.column()),
        end_line: span.and_then(|span| span.end_line()),
        end_column: span.and_then(|span| span.end_column()),
        start: span.and_then(|span| span.start()),
        end: span.and_then(|span| span.end()),
        context: err
            .diagnostic_context()
            .into_iter()
            .map(|field| ParserDiagnosticField {
                key: field.key.to_string(),
                value: field.value,
            })
            .collect(),
        emission_site_file: emission_site.map(|site| site.file.to_string()),
        emission_site_line: emission_site.map(|site| site.line),
        emission_site_column: emission_site.map(|site| site.column),
        backtrace: err.diagnostic_backtrace().map(ToString::to_string),
    });

    match err {
        SynParserError::MultipleErrors(errors) => {
            for (idx, child) in errors.iter().enumerate() {
                flatten_parser_diagnostics(
                    child,
                    format!("{diagnostic_path}.errors[{idx}]"),
                    depth + 1,
                    out,
                );
            }
        }
        SynParserError::PartialParsing { errors, .. } => {
            for (idx, child) in errors.iter().enumerate() {
                flatten_parser_diagnostics(
                    child,
                    format!("{diagnostic_path}.partial_errors[{idx}]"),
                    depth + 1,
                    out,
                );
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod left_out_tests {
    use ploke_db::Database;

    use super::format_left_out;
    use crate::parser::parse_and_store_crate;

    const LIB: &str = "pub struct Bus;
impl Bus {
    /// Docs.
    #[given(later)]
    const LIMIT: u8;
}
macro_rules! short { ($name:ident) => { trait $name = Send; } }
short!(Quick);
mod lost;
";

    #[test]
    fn the_user_is_told_what_is_not_stored() {
        let folder = tempfile::tempdir().expect("a folder");
        let manifest = "[package]\nname = \"signals\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
        let files = [
            ("Cargo.toml", manifest),
            ("src/lib.rs", LIB),
            ("tests/bad.rs", "fn broken( {}\n"),
            ("src/table.rs", "[1, 2]\n"),
            // Files that are wrong on purpose are often here, so only the log has them.
            ("tests/ui/wrong.rs", "fn wrong( {}\n"),
        ];
        for (file, text) in files {
            let file = folder.path().join(file);
            std::fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
            std::fs::write(file, text).expect("a file");
        }
        let db = Database::init_with_schema().expect("a database");
        let change = parse_and_store_crate(&db, &Default::default(), folder.path())
            .expect("the package is stored");
        let messages = format_left_out(&change);
        assert_eq!(messages.len(), 5, "{messages:#?}");
        let bad = folder.path().join("tests/bad.rs");
        let target = format!("Left out {}\n", bad.display());
        assert!(messages[0].starts_with(&target), "{}", messages[0]);
        let expected = [
            "Left out an item in src/lib.rs, because its syntax is not known: \
             # [given (later)] const LIMIT : u8 ;",
            "Left out an item that a macro call makes in src/lib.rs, because its syntax is not known: \
             trait Quick = Send ;",
            "Left out an item in src/lib.rs, because the package has no file for it: mod lost ;",
        ];
        let lost = ["It", "It", "What should be in it"];
        for ((message, first), lost) in messages[1..].iter().zip(expected).zip(lost) {
            let rest = "cannot be found or edited by name. The rest of the crate is up to date.";
            assert_eq!(*message, format!("{first}\n{lost} {rest}"));
        }
        let table = folder.path().join("src/table.rs");
        let unused = format!(
            "Left out {}, because no `mod` line leads to it",
            table.display()
        );
        assert!(messages[4].starts_with(&unused), "{}", messages[4]);
    }

    /// Whether such a file could be read makes no difference: Rust has no way to name it.
    #[cfg(unix)]
    #[test]
    fn the_user_is_told_about_a_file_without_a_usable_name() {
        use std::os::unix::ffi::OsStrExt as _;
        let folder = tempfile::tempdir().expect("a folder");
        let root = folder.path();
        let manifest = "[package]\nname = \"signals\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
        for name in ["src", "tests"] {
            std::fs::create_dir_all(root.join(name)).expect("a folder");
        }
        std::fs::write(root.join("Cargo.toml"), manifest).expect("a file");
        std::fs::write(root.join("src/lib.rs"), "pub fn found() {}\n").expect("a file");
        let named = |bytes: &[u8]| root.join(std::ffi::OsStr::from_bytes(bytes));
        std::fs::write(named(b"src/caf\xe9.rs"), "pub fn lost() {}\n").expect("a file");
        std::fs::write(named(b"tests/t\xe9.rs"), "pub fn broken( {}\n").expect("a file");
        std::fs::create_dir_all(root.join("src/bin")).expect("a folder");
        std::fs::write(named(b"src/bin/b\xe9.rs"), "fn main() {}\n").expect("a file");
        let db = Database::init_with_schema().expect("a database");
        let read = || parse_and_store_crate(&db, &Default::default(), root);
        let messages = format_left_out(&read().expect("the package is stored"));
        let told = [
            "src/bin/b\u{fffd}.rs",
            "src/caf\u{fffd}.rs",
            "tests/t\u{fffd}.rs",
        ]
        .map(|name| {
            let file = root.join(name);
            format!(
                "Left out {}, because its name is not UTF-8.",
                file.display()
            )
        });
        assert_eq!(messages.len(), 3, "{messages:#?}");
        for (message, told) in messages.iter().zip(&told) {
            assert!(message.starts_with(told), "{message}");
        }

        let is_current = || crate::parser::is_crate_current(&db, root).expect("an answer");
        assert!(is_current());
        std::fs::write(named(b"src/n\xe9.rs"), "").expect("a file");
        assert!(!is_current(), "the user is told about a new one");
    }
}
