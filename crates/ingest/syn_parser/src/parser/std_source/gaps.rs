//! What may stay open after the source was read, and why it takes no impl away.
//!
//! The list is closed. Anything else that ploke could not read is an error, since an impl could be missing there.

use ploke_mbe::DerivePath;

use crate::parser::code::{Code, Expanded, Item, ItemKind, NotExpanded, Root};
use crate::parser::graph::{GraphAccess, ParsedCodeGraph};
use crate::parser::nodes::{CallOutcome, MacroCall};

use super::{StdError, attributes::effect_of};

/// Calls of macros that only the compiler has.
const KNOWN: [(&str, &str); 3] = [
    // A value: `const _: () = assert!(..);`.
    ("assert", "Items"),
    // A type that no other code can name, such as the field of `NonNull`. It stays a call.
    ("pattern_type", "Type"),
    // An impl of the unstable trait `ConstParamTy_`, for two enums of `core::intrinsics`.
    ("ConstParamTy", "Derive"),
];

/// The same inside of code, where it could hide an impl, which counts for each program.
const IN_CODE: [&str; 4] = [
    // Values.
    "asm",
    "offset_of",
    // Declares a function that the system may have.
    "weak",
    // Impls of `SpecToOsString`, a private trait of `std::ffi::os_str`.
    "spec_str",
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
        .filter(|item| !item.is_trait_alias());
    let items = items.map(|item| format!("{}: `{}`", item.file.display(), item.text));
    let in_code = graph.graph.codes.iter().flat_map(|code| open_in(code));
    let open: Vec<_> = calls.chain(items).chain(in_code).collect();
    match open.is_empty() {
        true => Ok(()),
        false => Err(StdError::Open(open)),
    }
}

/// What is not read in the code of one item.
fn open_in(code: &Code) -> Vec<String> {
    let mut open = Vec::new();
    for (_, call) in code.macro_calls.iter() {
        let names = &code[call.path].names;
        let name = names.last().map_or("", |name| code.text(*name));
        if let Expanded::Not(why) = call.made
            && (why != NotExpanded::Standard || call.has_impl)
            && !IN_CODE.contains(&name)
        {
            open.push(format!("`{name}!`: {why:?}"));
        }
    }
    for attribute in code.attributes.iter().filter(|own| own.is_open) {
        let path: Vec<_> = attribute.path.split("::").map(str::to_string).collect();
        if effect_of(&path).is_none() {
            open.push(format!("`#[{}]`", attribute.path));
        }
    }
    // The attributes that are no derive are those of the lists above: `std` has no macro of a package
    let is_derive = |path: &str| {
        let names: Vec<_> = path.split("::").map(str::to_string).collect();
        DerivePath::is_list(&names)
    };
    let derives = code
        .attributes
        .iter()
        .filter(|own| own.can_make_impl && is_derive(&own.path));
    open.extend(derives.map(|own| format!("a derive in `#[{}]`", own.path)));
    // `macro spec_str($T:ty) { .. }`: what it makes is in its calls.
    let items = code.blocks.iter().flat_map(|(_, block)| &block.items);
    let unread = items.filter(|item| matches!(item.kind, ItemKind::Unread));
    let is_listed = |item: &&Item| {
        let name = item.name.map(|name| code.text(name));
        name.is_some_and(|name| IN_CODE.contains(&name))
    };
    let (listed, others): (Vec<_>, Vec<_>) = unread.partition(is_listed);
    let is_unread = matches!(code.root, Root::Unread) || !others.is_empty();
    if is_unread || code.unread.len() != listed.len() {
        open.push(format!("syntax at {:?}", code.unread));
    }
    let owner = |what| format!("{what} in the code of {:?}", code.owner);
    open.into_iter().map(owner).collect()
}
