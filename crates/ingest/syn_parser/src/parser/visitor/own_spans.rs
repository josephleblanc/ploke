//! `proc_macro2` keeps the text of all it lexes in a list for each thread, and a span is a place in that list. The
//! threads that parse live as long as the process, so the list has to be emptied. New text then takes the same
//! places: a span that is still held does not fail, it quietly means something else.

use std::panic::resume_unwind;
use std::thread;

use proc_macro2::Literal;
use proc_macro2::extra::invalidate_current_thread_spans;

use super::PARSE_STACK_BYTES;
use crate::error::SynParserError;
use crate::parser::ParsedCodeGraph;

struct Clear;

impl Drop for Clear {
    fn drop(&mut self) {
        invalidate_current_thread_spans();
    }
}

/// Runs `work`, which parses one file, with an empty list of texts, and empties it again.
///
/// No span outlives its text:
/// - Spans are not `Send`, so `work` can neither bring some in nor leave some with the caller.
/// - `syn::Error` is `Send` and has spans, so the result is not generic. Neither of its types has one inside.
/// - Whoever called may hold spans of this thread. The list is not empty then, and `work` runs on a new
///   thread. That is as correct, and slower.
pub(super) fn with_own_spans(
    work: impl FnOnce() -> Result<ParsedCodeGraph, SynParserError> + Send,
) -> Result<ParsedCodeGraph, SynParserError> {
    if list_is_empty() {
        let _clear = Clear;
        return work();
    }
    thread::scope(|scope| {
        let thread = thread::Builder::new().stack_size(PARSE_STACK_BYTES);
        let running = thread.spawn_scoped(scope, work).map_err(|error| {
            SynParserError::InternalState(format!("cannot start a thread that parses: {error}"))
        })?;
        running.join().unwrap_or_else(|panic| resume_unwind(panic))
    })
}

/// There is no way to ask without adding a text. This one is a single digit.
fn list_is_empty() -> bool {
    let probe: Literal = "0".parse().expect("a digit is a literal");
    // If the wording ever changes, the answer is always "no", which is only slower. A test would tell.
    probe.span().file() == "<parsed string 1>"
}

#[cfg(test)]
mod tests {
    use std::thread::current;

    use proc_macro2::TokenStream;

    use super::super::{PARSE_THREADS, analyze_files_parallel};
    use super::*;
    use crate::discovery::run_discovery_phase;

    fn lexed(text: &str) -> TokenStream {
        text.parse().expect("the text is tokens")
    }

    /// Lexes, and says on which thread.
    fn work() -> Result<ParsedCodeGraph, SynParserError> {
        lexed("other text");
        Err(SynParserError::InternalState(format!(
            "{:?}",
            current().id()
        )))
    }

    fn here() -> String {
        SynParserError::InternalState(format!("{:?}", current().id())).to_string()
    }

    /// Whether the list of this thread was empty. Leaves it empty.
    fn was_empty() -> bool {
        let _clear = Clear;
        list_is_empty()
    }

    #[test]
    fn the_threads_that_parse_keep_no_text() {
        for edition in ["2015", "2021"] {
            let dir = tempfile::tempdir().expect("temporary folder");
            let write = |file: &str, text: &str| {
                std::fs::write(dir.path().join(file), text).expect("a file");
            };
            std::fs::create_dir(dir.path().join("src")).expect("src");
            let manifest = format!(
                "[package]\nname = \"texts\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n"
            );
            write("Cargo.toml", &manifest);
            write("src/lib.rs", "mod bad;\npub fn good(_: u8) {}\n");
            write("src/bad.rs", "\npub fn bad( {\n");
            let root = dir.path().to_path_buf();
            let found = run_discovery_phase(None, &[root]).expect("a package");
            let results = analyze_files_parallel(&found, 0);
            let errors = results.iter().filter(|result| result.is_err()).count();
            assert_eq!((results.len(), errors), (2, 1), "{edition}");

            let threads = PARSE_THREADS.as_ref().expect("the threads that parse");
            let empty = threads.broadcast(|_| was_empty());
            assert!(empty.iter().all(|empty| *empty), "{edition}: {empty:?}");
        }
    }

    #[test]
    fn an_empty_list_is_used_and_left_empty() {
        invalidate_current_thread_spans();
        for _ in 0..3 {
            assert_eq!(with_own_spans(work).unwrap_err().to_string(), here());
        }
        assert!(was_empty());
    }

    #[test]
    fn positions_of_the_caller_survive() {
        let mine = lexed("first second").into_iter().last().expect("a token");
        assert_ne!(with_own_spans(work).unwrap_err().to_string(), here());
        assert_eq!(mine.span().source_text().as_deref(), Some("second"));
    }

    #[test]
    fn a_panic_leaves_an_empty_list() {
        invalidate_current_thread_spans();
        let work = || with_own_spans(|| panic!("in the middle of {}", lexed("a")));
        assert!(std::panic::catch_unwind(work).is_err());
        assert!(was_empty());
    }
}
