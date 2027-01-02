//! No change of a token leaves the IDs of the code around it: checked on real code instead of a list of cases.

use std::collections::HashSet;

use std::ops::Range;
use std::path::PathBuf;

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use rayon::prelude::*;
use syn::spanned::Spanned as _;
use syn::visit::Visit;
use uuid::Uuid;

use super::lower::Lowering;
use super::*;
use crate::TestIds as _;
use crate::parser::nodes::FunctionNodeId;
use crate::parser::visitor::cfg_evaluator::ActiveCfg;
use crate::parser::visitor::supported_syntax::check_file;

const SIGNS: [&str; 20] = [
    "+", "-", "*", "/", "&", "&&", "|", "||", "!", "==", "!=", "<", "<=", ">", "=", "+=", "..",
    "..=", "?", ";",
];
const WORDS: [&str; 10] = [
    "mut", "ref", "move", "async", "unsafe", "static", "const", "self", "dyn", "other",
];
const LITERALS: [&str; 10] = [
    "7", "7u8", "0x7", "7.0", "7f32", "\"a\"", "r\"a\"", "b\"a\"", "b'a'", "'a'",
];
/// What can stand before other code.
const BEFORE: [&str; 9] = [
    "#[allow(unused)]",
    "#[cfg(windows)]",
    "/// Docs.\n",
    "'a: ",
    "&",
    "*",
    "::",
    "_ = ",
    "for<'a> ",
];

/// A small generator, so that each run makes the same changes.
struct Choice(u64);

impl Choice {
    fn below(&mut self, count: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) % count as u64) as usize
    }

    fn of<'a>(&mut self, all: &[&'a str]) -> &'a str {
        all[self.below(all.len())]
    }
}

/// The text of each function with a body, and of the value of each const, as a function.
struct Bodies<'a> {
    text: &'a str,
    found: Vec<String>,
}

impl Bodies<'_> {
    fn add(
        &mut self,
        inputs: &syn::punctuated::Punctuated<syn::FnArg, syn::Token![,]>,
        code: Range<usize>,
    ) {
        let inputs = match inputs.is_empty() {
            true => "",
            false => &self.text[inputs.span().byte_range()],
        };
        self.found
            .push(format!("fn code({inputs}) {}", &self.text[code]));
    }
}

impl<'ast> Visit<'ast> for Bodies<'_> {
    fn visit_item_fn(&mut self, own: &'ast syn::ItemFn) {
        self.add(&own.sig.inputs, own.block.span().byte_range());
    }

    fn visit_impl_item_fn(&mut self, own: &'ast syn::ImplItemFn) {
        self.add(&own.sig.inputs, own.block.span().byte_range());
    }

    fn visit_item_const(&mut self, own: &'ast syn::ItemConst) {
        let value = &self.text[own.expr.span().byte_range()];
        self.found.push(format!("fn code() {{ {value} }}"));
    }
}

/// The files of ploke, and of some packages that it is built with.
fn files() -> Vec<PathBuf> {
    let mut roots = vec![ploke_common::workspace_root().join("crates")];
    let home = std::env::var_os("CARGO_HOME").map(PathBuf::from);
    let home = home.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".cargo")));
    let sources = home.expect("a home folder").join("registry/src");
    let names = [
        "syn-2.",
        "regex-automata-",
        "itertools-",
        "tokio-1.",
        "chrono-0",
    ];
    let registries = std::fs::read_dir(sources).expect("the packages that ploke is built with");
    for registry in registries {
        let packages = std::fs::read_dir(registry.expect("a folder").path()).expect("packages");
        roots.extend(
            packages
                .map(|own| own.expect("a folder").path())
                .filter(|path| {
                    let folder = path.file_name().expect("a name").to_string_lossy();
                    names.iter().any(|name| folder.starts_with(name))
                }),
        );
    }
    assert!(roots.len() > names.len(), "{roots:?}");
    let files = roots.iter().flat_map(walkdir::WalkDir::new);
    let files = files.map(|file| file.expect("a file").into_path());
    files
        .filter(|file| file.extension().is_some_and(|end| end == "rs"))
        .collect()
}

/// The places of all tokens. Brackets are one place with both ends.
fn tokens(code: TokenStream, found: &mut Vec<(Range<usize>, Option<Range<usize>>)>) {
    for token in code {
        match token {
            TokenTree::Group(group) => {
                if group.delimiter() != Delimiter::None {
                    let open = group.span_open().byte_range();
                    found.push((open, Some(group.span_close().byte_range())));
                }
                tokens(group.stream(), found);
            }
            token => found.push((token.span().byte_range(), None)),
        }
    }
}

/// All signs that touch each other as one, such as `..=`.
fn whole_sign(text: &str, place: &Range<usize>) -> Range<usize> {
    let is_sign = |byte: &u8| b"+-*/&|!=<>.?^%".contains(byte);
    let bytes = text.as_bytes();
    let before = bytes[..place.start]
        .iter()
        .rev()
        .take_while(|byte| is_sign(byte));
    let after = bytes[place.end..].iter().take_while(|byte| is_sign(byte));
    place.start - before.count()..place.end + after.count()
}

struct Change {
    text: String,
    /// What is there now, and what was there before. `None` if it is not one piece of code.
    places: Option<[Range<usize>; 2]>,
}

/// The text with a comment after some word.
fn with_comment(text: &str, choice: &mut Choice) -> String {
    let mut all = Vec::new();
    tokens(text.parse().expect("tokens"), &mut all);
    let is_sign = |token: &str| {
        token.len() == 1 && token != "_" && !token.as_bytes()[0].is_ascii_alphanumeric()
    };
    all.retain(|(place, close)| close.is_none() && !is_sign(&text[place.clone()]));

    let (place, _) = all.swap_remove(choice.below(all.len()));
    let (before, after) = text.split_at(place.end);
    format!("{before}\n /* a */ // b\n{after}")
}

fn change(text: &str, choice: &mut Choice) -> Option<Change> {
    let code: TokenStream = text.parse().expect("tokens");
    let mut all = Vec::new();
    // Not the signature
    let body = code.into_iter().last().expect("a body");
    let TokenTree::Group(body) = body else {
        panic!("a body")
    };
    tokens(body.stream(), &mut all);
    if all.is_empty() {
        return None;
    }
    let (place, close) = all.swap_remove(choice.below(all.len()));
    if let Some(close) = close {
        let mut changed = text.to_string();
        let (open_with, close_with) =
            [("", ""), ("(", ")"), ("[", "]"), ("{", "}")][choice.below(4)];
        changed.replace_range(close, close_with);
        changed.replace_range(place, open_with);
        return Some(Change {
            text: changed,
            places: None,
        });
    }
    let first = text.as_bytes()[place.start];
    let is_sign = first.is_ascii_punctuation() && !b"\"'_".contains(&first);
    let place = if is_sign {
        whole_sign(text, &place)
    } else {
        place
    };
    let (place, new) = match choice.below(6) {
        0 => (place, String::new()),
        1 => (place.start..place.start, format!("{} ", choice.of(&BEFORE))),
        2 => (place.start..place.start, format!("{} ", choice.of(&WORDS))),
        3 if is_sign => (place.start..place.start, choice.of(&SIGNS).to_string()),
        _ if is_sign => (place, format!(" {} ", choice.of(&SIGNS))),
        _ if first.is_ascii_digit() || b"\"'".contains(&first) => {
            (place, choice.of(&LITERALS).to_string())
        }

        _ => (place, choice.of(&WORDS).to_string()),
    };
    let mut changed = text.to_string();
    changed.replace_range(place.clone(), &new);
    let now = place.start..place.start + new.len();
    Some(Change {
        text: changed,
        places: (!place.is_empty() && !new.is_empty()).then_some([now, place]),
    })
}

fn lowered(text: &str, cfg: &ActiveCfg) -> Option<Code> {
    let file = syn::parse_file(text).ok()?;
    check_file(&file).ok()?;
    let [syn::Item::Fn(code)] = &file.items[..] else {
        return None;
    };

    let owner = FunctionNodeId::new_test(ploke_core::NodeId::Synthetic(Uuid::nil()));
    let inputs = &code.sig.inputs;
    let (code, ..) = Lowering::function(
        owner.into(),
        0,
        (cfg, false),
        inputs,
        &code.block,
        None,
        false,
    );
    Some(code)
}

fn ids(code: &Code) -> HashSet<ExprId> {
    code.exprs.iter().map(|(id, _)| id).collect()
}

/// The expressions with this place in them.
fn around(code: &Code, place: &Range<usize>) -> HashSet<ExprId> {
    let all = code.exprs.iter().map(|(id, _)| id);
    let around = all.filter(|id| {
        let whole = code.whole(*id);
        whole.start as usize <= place.start && place.end <= whole.end as usize
    });
    around.collect()
}

/// The code without its layout.
fn written(text: &str) -> String {
    let code: TokenStream = text.parse().expect("tokens");
    code.to_string()
}

/// Changes one body in `step` so many times.
fn check(step: usize, changes: usize) {
    let cfg = ActiveCfg::of_package(&Default::default(), &Default::default()).expect("a cfg");
    let results = files().into_par_iter().map(|file| {
        let text = std::fs::read_to_string(&file).expect("a file");
        let parsed = syn::parse_file(&text);
        // Not for code that ploke refuses, such as `impl ! {}`
        let parsed = parsed.ok().filter(|file| check_file(file).is_ok());
        let Some(parsed) = parsed else {
            return (0, 0, Vec::new());
        };

        let mut bodies = Bodies {
            text: &text,
            found: Vec::new(),
        };
        // `parse_file` takes these away first, and counts from there
        if !text.starts_with('\u{feff}') && !text.starts_with("#!/") {
            bodies.visit_file(&parsed);
        }
        let (mut compared, mut refused, mut faults) = (0, 0, Vec::new());
        for (number, body) in bodies.found.iter().enumerate().step_by(step) {
            proc_macro2::extra::invalidate_current_thread_spans();
            let old = lowered(body, &cfg).unwrap_or_else(|| panic!("{file:?}: {body}"));
            let old_ids = ids(&old);
            let mut choice = Choice((text.len() + number) as u64);
            let moved = with_comment(body, &mut choice);
            let new = lowered(&moved, &cfg).unwrap_or_else(|| panic!("{file:?}: {moved}"));
            assert_eq!(ids(&new), old_ids, "{file:?}: {moved}");

            for _ in 0..changes {
                let Some(change) = change(body, &mut choice) else {
                    break;
                };
                let is_code = change.text.parse::<TokenStream>().is_ok();
                let is_same = |[now, before]: &[Range<usize>; 2]| {
                    change.text[now.clone()].trim() == &body[before.clone()]
                };
                let is_same = change.places.as_ref().is_some_and(is_same);
                if !is_code || is_same || written(&change.text) == written(body) {
                    continue;
                }

                let Some(new) = lowered(&change.text, &cfg) else {
                    refused += 1;
                    continue;
                };
                compared += 1;
                let is_same = ids(&new) == old_ids;
                let stays = change.places.is_some_and(|[now, before]| {
                    let now = around(&new, &now);
                    assert!(!now.is_empty(), "{}", change.text);
                    !now.is_disjoint(&around(&old, &before))
                });
                if is_same || stays {
                    faults.push(format!("{file:?} {is_same}\n{body}\n=>\n{}", change.text));
                }
            }
        }
        (compared, refused, faults)
    });
    let pool = rayon::ThreadPoolBuilder::new().stack_size(1 << 28).build();
    let results: Vec<_> = pool.expect("threads").install(|| results.collect());

    let compared: usize = results.iter().map(|(compared, ..)| compared).sum();
    let refused: usize = results.iter().map(|(_, refused, _)| refused).sum();
    let mut faults: Vec<_> = results
        .into_iter()
        .flat_map(|(.., faults)| faults)
        .collect();
    faults.sort_by_key(String::len);
    let shown = faults
        .iter()
        .take(8)
        .cloned()
        .collect::<Vec<_>>()
        .join("\n\n");
    println!("{compared} changes compared, {refused} are no code");
    assert!(
        faults.is_empty(),
        "{} faults of {compared}:\n{shown}",
        faults.len()
    );
    assert!(compared > 5_000, "only {compared} changes compared");
}

#[test]
fn each_changed_token_changes_the_ids_around_it() {
    check(10, 4);
}

/// Compares 330,000 changes. 40 seconds in release.
#[test]
#[ignore = "the same with 40 times as many changes"]

fn many_changed_tokens_change_the_ids_around_them() {
    check(1, 20);
}
