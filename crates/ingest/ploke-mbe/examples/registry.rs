//! Tries this crate on all Rust files of a folder, such as `~/.cargo/registry/src`:
//!
//! ```bash
//! cargo run --release -p ploke-mbe --example registry -- <folder> > lines.txt
//! ```
//!
//! For each file: every token against its bytes, every item read through the bridge against `syn` on the text, and
//! the rules of every `macro_rules!` that is not inside another one. One line for each macro, totals at the end.

use std::collections::BTreeMap;
use std::error::Error;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ploke_mbe::{
    CrateName, DeclarativeMacro, Edition, Piece, Rule, Token, TokenKind, parse_tokens, token_range,
};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};

#[derive(Default)]
struct Totals {
    files: usize,
    tokens: usize,
    items: usize,
    macros: usize,
    rules: usize,
    /// For each reason how often a rule or a macro could not be read.
    unread: BTreeMap<String, usize>,
    /// Files that `syn` cannot read either way, or tokens that `proc_macro2` cannot.
    skipped: usize,
    faults: usize,
    lexing: Duration,
    reading: Duration,
}

/// The place of each item, in the order of the tree.
struct Items<F>(F, Vec<Option<Range<usize>>>);

macro_rules! record {
    ($($visit:ident: $node:ident),*) => {
        impl<'ast, F: Fn(&dyn quote::ToTokens) -> Option<Range<usize>>> Visit<'ast> for Items<F> {
            $(fn $visit(&mut self, node: &'ast syn::$node) {
                self.1.push((self.0)(node));
                visit::$visit(self, node);
            })*
        }
    };
}

record!(visit_item: Item, visit_impl_item: ImplItem, visit_trait_item: TraitItem, visit_foreign_item: ForeignItem);

fn items_of(
    file: &syn::File,
    place: impl Fn(&dyn quote::ToTokens) -> Option<Range<usize>>,
) -> Vec<Option<Range<usize>>> {
    let mut items = Items(place, Vec::new());
    items.visit_file(file);
    items.1
}

fn rust_files(folder: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let entries = std::fs::read_dir(folder)?.map(|entry| entry.map(|entry| entry.path()));
    let mut paths = entries.collect::<Result<Vec<_>, _>>()?;
    paths.sort();
    for path in paths.into_iter().filter(|path| !path.is_symlink()) {
        if path.is_dir() {
            rust_files(&path, files)?;
        } else if path.extension().is_some_and(|end| end == "rs") {
            files.push(path);
        }
    }
    Ok(())
}

/// How many tokens have a text that differs from the bytes they are said to have.
fn wrong_bytes(piece: &Piece, file: &str) -> usize {
    let is_wrong = |token: &&Token| {
        let bytes = token.origin().and_then(|origin| piece.bytes(origin));
        let (Some(kind), Some(text)) = (token.kind(), bytes.and_then(|bytes| file.get(bytes)))
        else {
            return true;
        };
        let is_comment = text.len() > 2 && (text.starts_with("//") || text.starts_with("/*"));
        !is_comment && kind.to_string() != text
    };
    piece.tokens().iter().filter(is_wrong).count()
}

/// Reads the file from its tokens and from its text. Gives the number of items, or what differs.
fn compare_items(piece: &Piece, file: &str) -> Result<Option<usize>, String> {
    let shebang = |file: &syn::File| file.shebang.as_ref().map_or(0, String::len);
    let plain = syn::parse_file(file).map(|parsed| {
        let start = shebang(&parsed);
        items_of(&parsed, |node| {
            let bytes = node.span().byte_range();
            (!bytes.is_empty()).then(|| bytes.start + start..bytes.end + start)
        })
    });
    proc_macro2::extra::invalidate_current_thread_spans();
    let ours = parse_tokens(piece.tokens(), |input| {
        Ok(items_of(&input.parse()?, |node| token_range(&node)))
    });
    let (plain, ours) = match (plain, ours) {
        (Ok(plain), Ok(ours)) => (plain, ours),
        (Err(_), Err(_)) => return Ok(None),
        (plain, ours) => return Err(format!("only one reads it: {plain:?} {ours:?}")),
    };
    let bytes = |tokens: Range<usize>| {
        let place = |index: usize| piece.bytes(piece.tokens()[index].origin()?);
        Some(place(tokens.start)?.start..place(tokens.end - 1)?.end)
    };
    let ours: Vec<_> = ours
        .into_iter()
        .map(|range| range.and_then(bytes))
        .collect();
    match plain.iter().zip(&ours).find(|(plain, ours)| plain != ours) {
        Some(pair) => Err(format!("an item has other places: {pair:?}")),
        None if plain.len() != ours.len() => Err("another number of items".to_owned()),
        None => Ok(Some(plain.len())),
    }
}

/// The number of the name of each `macro_rules!`, and its rules without the outer delimiters.
fn definitions(tokens: &[Token]) -> Vec<(usize, &[Token])> {
    let mut found = Vec::new();
    let mut at = 0;
    while at + 3 < tokens.len() {
        let kind = |offset: usize| tokens[at + offset].kind();
        let starts = matches!(kind(0), Some(TokenKind::Ident(word)) if **word == *"macro_rules")
            && matches!(kind(1), Some(TokenKind::Punct('!', _)))
            && matches!(kind(2), Some(TokenKind::Ident(_)))
            && matches!(kind(3), Some(TokenKind::Open(_)));
        if !starts {
            at += 1;
            continue;
        }
        let mut depth = 0;
        let len = tokens[at + 3..].iter().position(|token| {
            match token.kind() {
                Some(TokenKind::Open(_)) => depth += 1,
                Some(TokenKind::Close(_)) => depth -= 1,
                _ => {}
            }
            depth == 0
        });
        let end = at + 3 + len.expect("the groups of a file are closed");
        found.push((at + 2, &tokens[at + 4..end]));
        at = end + 1;
    }
    found
}

fn read_file(shown: &str, file: &str, totals: &mut Totals) {
    totals.files += 1;
    let start = Instant::now();
    let lexed = Piece::lex_file(file);
    totals.lexing += start.elapsed();
    let piece = match lexed {
        Ok(piece) => piece,
        Err(error) => {
            println!("SKIPPED {shown} {error}");
            totals.skipped += 1;
            return;
        }
    };
    totals.tokens += piece.tokens().len();
    let wrong = wrong_bytes(&piece, file);
    if wrong > 0 {
        println!("FAULT {shown} {wrong} tokens with other bytes");
        totals.faults += 1;
    }
    match compare_items(&piece, file) {
        Ok(Some(items)) => totals.items += items,
        Ok(None) => totals.skipped += 1,
        Err(fault) => {
            println!("FAULT {shown} {fault}");
            totals.faults += 1;
        }
    }
    for (name, body) in definitions(piece.tokens()) {
        let place = |index: usize| {
            let origin = piece.tokens()[index].origin();
            origin
                .and_then(|origin| piece.bytes(origin))
                .map_or(0, |bytes| bytes.start)
        };
        let shown = format!("{shown}:{}", place(name + 1));
        let name = piece.tokens()[name]
            .kind()
            .map_or(String::new(), ToString::to_string);
        let start = Instant::now();
        let read = DeclarativeMacro::read(&name, body, Edition::E2021, &CrateName::home());
        totals.reading += start.elapsed();
        totals.macros += 1;
        let rules = match read {
            Ok(read) => read.rules,
            Err(error) => {
                println!("NONE {shown} {name} {error}");
                *totals
                    .unread
                    .entry("the macro has no rules".to_owned())
                    .or_default() += 1;
                continue;
            }
        };
        println!("OK {shown} {name} {}", rules.len());
        totals.rules += rules.len();
        for (index, rule) in rules.iter().enumerate() {
            if let Rule::Unreadable(error) = rule {
                println!("UNREADABLE {shown} {name} rule {index}: {error}");
                let reason = format!("{:?}", error.fault);
                let reason = reason
                    .split([' ', '{'])
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                *totals.unread.entry(reason).or_default() += 1;
            }
        }
    }
}

fn run() -> Result<(), String> {
    let folder = std::env::args().nth(1).ok_or("give a folder")?;
    let mut files = Vec::new();
    rust_files(Path::new(&folder), &mut files).map_err(|error| error.to_string())?;
    let mut totals = Totals::default();
    for path in files {
        let shown = path
            .strip_prefix(&folder)
            .unwrap_or(&path)
            .display()
            .to_string();
        match std::fs::read_to_string(&path) {
            Ok(file) => read_file(&shown, &file, &mut totals),
            Err(error) => println!("SKIPPED {shown} {error}"),
        }
    }
    let Totals {
        files,
        tokens,
        items,
        macros,
        rules,
        unread,
        skipped,
        faults,
        lexing,
        reading,
    } = totals;
    println!(
        "TOTAL {files} files, {tokens} tokens, {items} items, {skipped} skipped, {faults} faults"
    );
    println!("TOTAL {macros} macros, {rules} rules, unread: {unread:?}");
    println!("TOTAL lexing {lexing:?}, reading rules {reading:?}");
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    // `syn` calls itself for each level of nesting, and some files nest deeply.
    let thread = std::thread::Builder::new().stack_size(256 * 1024 * 1024);
    let done = thread.spawn(run)?.join();
    Ok(done.map_err(|_| "a file made it panic")??)
}
