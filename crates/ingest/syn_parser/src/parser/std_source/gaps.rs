//! What may stay open after the source was read, and why it takes no impl away.
//!
//! The list is closed. Anything else that ploke could not read is an error, since an impl could be missing there.

use crate::parser::graph::{GraphAccess, ParsedCodeGraph};
use crate::parser::nodes::{CallOutcome, MacroCall, UnreadItem};

use super::StdError;

/// Calls of macros that only the compiler has.
const KNOWN: [(&str, &str); 3] = [
    // A value: `const _: () = assert!(..);`.
    ("assert", "Items"),
    // A type that no other code can name, such as the field of `NonNull`. It stays a call.
    ("pattern_type", "Type"),
    // An impl of the unstable trait `ConstParamTy_`, for two enums of `core::intrinsics`.
    ("ConstParamTy", "Derive"),
];

/// Macros that are called in another file than their own, and whose own names mean the same there: `BorrowedFd`,
/// `AsRef`.
const SAME_NAMES: [&str; 1] = ["unsafe_impl_fd_asrefs"];

/// A name in `macro name { .. }` means what it means where the macro is defined. ploke looks it up at the call, so
/// both have to be in one file, or the macro has to be known.
pub(crate) fn has_same_names(name: &str) -> bool {
    SAME_NAMES.contains(&name)
}

fn is_known(call: &MacroCall) -> bool {
    let name = call.path.last().map(String::as_str).unwrap_or_default();
    KNOWN.contains(&(name, call.place.kind_str()))
}

/// `trait Name = Bounds;` makes no impl. It is a name for the bounds, and nobody can implement it.
fn is_trait_alias(item: &UnreadItem) -> bool {
    matches!(syn::parse_str(&item.text), Ok(syn::Item::TraitAlias(_)))
}

pub(super) fn check(graph: &ParsedCodeGraph) -> Result<(), StdError> {
    let calls = graph
        .macro_calls()
        .iter()
        .filter(|call| match call.outcome {
            CallOutcome::Expanded => false,
            CallOutcome::Gap(_) => !is_known(call),
            // Each of these is right only if something holds that ploke does not know.
            _ => true,
        });
    let calls = calls.map(|call| {
        let why = match &call.outcome {
            CallOutcome::Gap(gap) => gap.to_string(),
            other => other.kind_str().to_string(),
        };
        format!("`{}!`: {why}", call.path.join("::"))
    });
    let items = graph
        .unread_items()
        .iter()
        .filter(|item| !is_trait_alias(item));
    let items = items.map(|item| format!("{}: `{}`", item.file.display(), item.text));
    let open: Vec<_> = calls.chain(items).collect();
    match open.is_empty() {
        true => Ok(()),
        false => Err(StdError::Open(open)),
    }
}
