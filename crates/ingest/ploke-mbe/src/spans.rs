//! `proc_macro2` keeps the text of all it lexes in a list for each thread, and a span is a place in that list. This
//! module keeps that list from growing, and keeps positions from being read after their text has gone.

use std::panic::resume_unwind;
use std::thread;

use proc_macro2::Literal;
use proc_macro2::extra::invalidate_current_thread_spans;

/// As much as the threads that parse files have: `syn` calls itself for each level of nesting.
const STACK_BYTES: usize = 64 * 1024 * 1024;

struct Clear;

impl Drop for Clear {
    fn drop(&mut self) {
        invalidate_current_thread_spans();
    }
}

/// Runs `work` with an empty list of texts, and empties it again.
///
/// Spans are not `Send`, so the bounds keep spans of others out of `work`, and its own from leaving it. The caller
/// may still hold spans of its own on this thread, which emptying the list would quietly spoil. So if the list is
/// not empty, `work` runs on a new thread. That is as correct, and slower.
pub(crate) fn with_own_spans<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    if list_is_empty() {
        let _clear = Clear;
        return work();
    }
    thread::scope(|scope| {
        let thread = thread::Builder::new().stack_size(STACK_BYTES);
        let running = thread
            .spawn_scoped(scope, work)
            .expect("the system can start a thread");
        running.join().unwrap_or_else(|panic| resume_unwind(panic))
    })
}

/// There is no way to ask without adding a text. This one is a single digit.
fn list_is_empty() -> bool {
    let probe: Literal = "0".parse().expect("a digit is a literal");
    // If the wording ever changes, the answer is always "no", which is only slower.
    probe.span().file() == "<parsed string 1>"
}

#[cfg(test)]
mod tests {
    use std::thread::current;

    use proc_macro2::TokenStream;

    use super::*;

    fn lexed(text: &str) -> TokenStream {
        text.parse().expect("the text is tokens")
    }

    #[test]
    fn an_empty_list_is_used_and_left_empty() {
        invalidate_current_thread_spans();
        for _ in 0..3 {
            let (thread, tokens) =
                with_own_spans(|| (current().id(), lexed("a b").into_iter().count()));
            assert_eq!((thread, tokens), (current().id(), 2));
        }
        assert!(list_is_empty());
    }

    #[test]
    fn positions_of_the_caller_survive() {
        let mine = lexed("first second").into_iter().last().expect("a token");
        let thread = with_own_spans(|| {
            lexed("other text");
            current().id()
        });
        assert_ne!(thread, current().id());
        assert_eq!(mine.span().source_text().as_deref(), Some("second"));
    }

    #[test]
    fn a_panic_leaves_an_empty_list() {
        invalidate_current_thread_spans();
        let work = || with_own_spans(|| panic!("in the middle of {}", lexed("a")));
        assert!(std::panic::catch_unwind(work).is_err());
        assert!(list_is_empty());
    }
}
