//! Expands the calls of a package's own macros, for all packages of a folder such as `~/.cargo/registry/src/*/`:
//!
//! ```bash
//! cargo run --release -p ploke-mbe --example expand -- <folder> > lines.txt
//! cargo run --release -p ploke-mbe --example expand -- --items <package folder> > items.txt
//! ```
//!
//! The first form takes calls that stand where an item can, of a macro that the same file defines before. It prints
//! a line for each failure, then the totals and the slowest calls. It also makes the impls of the built-in derives, on
//! types in files and in expansions.
//!
//! The second form also finds macros of other files by name, if the package has only one of that name. It prints each
//! item that a macro makes, named as in `tests/rustc_items`. `cfg` is not evaluated, so there are too many.

use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use ploke_mbe::{
    BridgeError, BuiltinDerive, CrateName, DeclarativeMacro, Depth, DeriveError, DeriveItem,
    DeriveOutcome, Edition, ExpandFault, Piece, Token, TokenKind, parse_tokens, part_tokens,
    token_range,
};
use syn::parse::{Parse, ParseStream};

/// Where a call stands decides what its output must be.
#[derive(Clone, Copy)]
enum Place {
    Module,
    Impl,
    Trait,
    Foreign,
}

/// What the walk needs from the syntax tree, which cannot leave `parse_tokens`.
enum Node {
    Rules {
        name: String,
        whole: Range<usize>,
    },
    Call {
        name: String,
        whole: Range<usize>,
        place: Place,
    },
    Module {
        name: String,
        is_open: bool,
        nodes: Vec<Node>,
    },
    /// An impl, a trait or an `extern` block, with its label.
    Block {
        kind: &'static str,
        name: Option<String>,
        nodes: Vec<Node>,
    },
    Item {
        kind: &'static str,
        name: String,
    },
    /// A struct, enum or union, with its attributes.
    Type {
        kind: &'static str,
        name: String,
        whole: Vec<Token>,
    },
}

fn all<T: Parse>(input: ParseStream) -> syn::Result<Vec<T>> {
    let mut found = Vec::new();
    while !input.is_empty() {
        found.push(input.parse()?);
    }
    Ok(found)
}

fn nodes_of(tokens: &[Token], place: Place) -> Result<Vec<Node>, BridgeError> {
    parse_tokens(tokens, |input| {
        Ok(match place {
            Place::Module => items(&input.parse::<syn::File>()?.items, tokens),
            Place::Impl => impl_items(&all(input)?),
            Place::Trait => trait_items(&all(input)?),
            Place::Foreign => foreign_items(&all(input)?),
        })
    })
}

/// A macro of the same package: `name!`, or `$crate::name!`, which is `crate::name!` here.
fn call(mac: &syn::Macro, place: Place) -> Option<Node> {
    let is_own = |segment: &syn::PathSegment| {
        ["crate", "self", "super"].contains(&segment.ident.to_string().as_str())
    };
    let before = mac.path.segments.iter().rev().skip(1);
    let name = mac
        .path
        .segments
        .last()
        .filter(|_| before.clone().all(is_own))?;
    Some(Node::Call {
        name: name.ident.to_string(),
        whole: token_range(mac)?,
        place,
    })
}

fn item(kind: &'static str, name: &syn::Ident) -> Option<Node> {
    let name = name.to_string();
    Some(Node::Item { kind, name })
}

/// `whole` is the item of this name.
fn type_item(
    kind: &'static str,
    name: &syn::Ident,
    whole: &syn::Item,
    tokens: &[Token],
) -> Option<Node> {
    Some(Node::Type {
        kind,
        name: name.to_string(),
        whole: part_tokens(whole, tokens)?.to_vec(),
    })
}

fn items(items: &[syn::Item], tokens: &[Token]) -> Vec<Node> {
    let node = |found: &syn::Item| match found {
        syn::Item::Macro(found) => match &found.ident {
            Some(name) => Some(Node::Rules {
                name: name.to_string(),
                whole: token_range(&found.mac)?,
            }),
            None => call(&found.mac, Place::Module),
        },
        syn::Item::Mod(found) => {
            let is_open = found.attrs.iter().any(|it| it.path().is_ident("macro_use"));
            let nodes = found
                .content
                .as_ref()
                .map_or(Vec::new(), |it| self::items(&it.1, tokens));
            Some(Node::Module {
                name: found.ident.to_string(),
                is_open,
                nodes,
            })
        }
        syn::Item::Impl(found) => Some(Node::Block {
            kind: "impl",
            name: Some(label(found)),
            nodes: impl_items(&found.items),
        }),
        syn::Item::Trait(found) => Some(Node::Block {
            kind: "trait",
            name: Some(found.ident.to_string()),
            nodes: trait_items(&found.items),
        }),
        syn::Item::ForeignMod(found) => Some(Node::Block {
            kind: "extern",
            name: None,
            nodes: foreign_items(&found.items),
        }),
        syn::Item::Const(found) => item("const", &found.ident),
        syn::Item::Enum(it) => type_item("enum", &it.ident, found, tokens),
        syn::Item::Fn(found) => item("fn", &found.sig.ident),
        syn::Item::Static(found) => item("static", &found.ident),
        syn::Item::Struct(it) => type_item("struct", &it.ident, found, tokens),
        syn::Item::TraitAlias(found) => item("trait alias", &found.ident),
        syn::Item::Type(found) => item("type alias", &found.ident),
        syn::Item::Union(it) => type_item("union", &it.ident, found, tokens),
        _ => None,
    };
    items.iter().filter_map(node).collect()
}

fn impl_items(items: &[syn::ImplItem]) -> Vec<Node> {
    let node = |found: &syn::ImplItem| match found {
        syn::ImplItem::Const(found) => item("assoc const", &found.ident),
        syn::ImplItem::Fn(found) => item("method", &found.sig.ident),
        syn::ImplItem::Type(found) => item("assoc type", &found.ident),
        syn::ImplItem::Macro(found) => call(&found.mac, Place::Impl),
        _ => None,
    };
    items.iter().filter_map(node).collect()
}

fn trait_items(items: &[syn::TraitItem]) -> Vec<Node> {
    let node = |found: &syn::TraitItem| match found {
        syn::TraitItem::Const(found) => item("assoc const", &found.ident),
        syn::TraitItem::Fn(found) => item("method", &found.sig.ident),
        syn::TraitItem::Type(found) => item("assoc type", &found.ident),
        syn::TraitItem::Macro(found) => call(&found.mac, Place::Trait),
        _ => None,
    };
    items.iter().filter_map(node).collect()
}

fn foreign_items(items: &[syn::ForeignItem]) -> Vec<Node> {
    let node = |found: &syn::ForeignItem| match found {
        syn::ForeignItem::Fn(found) => item("fn", &found.sig.ident),
        syn::ForeignItem::Static(found) => item("static", &found.ident),
        syn::ForeignItem::Type(found) => item("type", &found.ident),
        syn::ForeignItem::Macro(found) => call(&found.mac, Place::Foreign),
        _ => None,
    };
    items.iter().filter_map(node).collect()
}

/// As `xtask/src/compare_rustc/labels.rs` does it.
fn label(found: &syn::ItemImpl) -> String {
    let on = type_label(&found.self_ty);
    match &found.trait_ {
        Some((not, path, _)) => {
            let not = if not.is_some() { "!" } else { "" };
            format!("<{not}{} for {on}>", last(path))
        }
        None => format!("<{on}>"),
    }
}

fn last(path: &syn::Path) -> String {
    let segment = path.segments.last();
    segment.map_or(String::new(), |it| it.ident.to_string())
}

fn type_label(ty: &syn::Type) -> String {
    let all = |types: Vec<String>| types.join(", ");
    match ty {
        syn::Type::Path(path) => last(&path.path),
        syn::Type::Reference(inner) => format!("&{}", type_label(&inner.elem)),
        syn::Type::Ptr(inner) => format!("*{}", type_label(&inner.elem)),
        syn::Type::Slice(inner) => format!("[{}]", type_label(&inner.elem)),
        syn::Type::Array(inner) => format!("[{}; _]", type_label(&inner.elem)),
        syn::Type::Paren(inner) => type_label(&inner.elem),
        syn::Type::Group(inner) => type_label(&inner.elem),
        syn::Type::Tuple(inner) => {
            format!("({})", all(inner.elems.iter().map(type_label).collect()))
        }
        syn::Type::TraitObject(object) => {
            let paths = object.bounds.iter().filter_map(|bound| match bound {
                syn::TypeParamBound::Trait(bound) => Some(last(&bound.path)),
                _ => None,
            });
            format!("dyn {}", paths.collect::<Vec<_>>().join(" + "))
        }
        syn::Type::BareFn(function) => {
            let inputs = function.inputs.iter().map(|input| type_label(&input.ty));
            let output = match &function.output {
                syn::ReturnType::Type(_, ty) => format!(" -> {}", type_label(ty)),
                syn::ReturnType::Default => String::new(),
            };
            format!("fn({}){output}", all(inputs.collect()))
        }
        other => quote::ToTokens::to_token_stream(other).to_string(),
    }
}

/// What the outer delimiters of a macro call or definition hold.
fn inside<'t>(tokens: &'t [Token], whole: &Range<usize>) -> &'t [Token] {
    let opens = |token: &Token| matches!(token.kind(), Some(TokenKind::Open(_)));
    let open = tokens[whole.clone()].iter().position(opens);
    &tokens[whole.start + open.expect("a call has delimiters") + 1..whole.end - 1]
}

#[derive(Default)]
struct Totals {
    files: usize,
    /// Files that `syn` cannot read.
    skipped: usize,
    /// Calls in files, and those in expansions.
    calls: [usize; 2],
    /// Calls of macros that this example does not find.
    elsewhere: usize,
    items: usize,
    /// Calls that only another macro of the same name expands, as for `cfg`.
    other: usize,
    failed: BTreeMap<String, usize>,
    expanding: Duration,
    parsing: Duration,
    derives: Derives,
    slowest: Vec<(Duration, usize, String)>,
}

/// What the derives on structs, enums and unions make.
#[derive(Default)]
struct Derives {
    /// Types with a derive.
    types: usize,
    /// Entries of the lists that are built in, and the others.
    entries: [usize; 2],
    impls: usize,
    tokens: usize,
    refused: BTreeMap<String, usize>,
    time: Duration,
}

/// A macro with the tokens of its rules, which tell it from others of the same name.
type Known = (Vec<Option<TokenKind>>, Rc<DeclarativeMacro>);

struct Walk<'a> {
    totals: &'a mut Totals,
    edition: Edition,
    /// The macros in scope, by order of the text.
    scope: Vec<Rc<DeclarativeMacro>>,
    /// All macros of the package, for `--items`.
    package: Option<&'a mut HashMap<String, Vec<Known>>>,
    /// Only the last round over a package prints its items.
    prints: bool,
    file: String,
    /// The call in the file that is being expanded.
    outer: String,
}

impl Walk<'_> {
    fn define(&mut self, name: &str, rules: &[Token]) {
        match DeclarativeMacro::read(name, rules, self.edition, &CrateName::home()) {
            Ok(read) => {
                let read = Rc::new(read);
                self.scope.push(Rc::clone(&read));
                if let Some(package) = &mut self.package {
                    let known = package.entry(name.to_owned()).or_default();
                    let text: Vec<_> = rules.iter().map(|it| it.kind().cloned()).collect();
                    if !known.iter().any(|(other, _)| *other == text) {
                        known.push((text, read));
                    }
                }
            }
            Err(error) => println!("UNREAD {} {error}", self.file),
        }
    }

    /// `depth` is `None` in a file.
    fn nodes(&mut self, nodes: &[Node], tokens: &[Token], path: &str, depth: Option<Depth>) {
        for node in nodes {
            match node {
                Node::Rules { name, whole } => {
                    self.item("macro", name, path, depth);
                    self.define(name, inside(tokens, whole));
                }
                Node::Call { name, whole, place } => {
                    if depth.is_none() {
                        self.outer = format!("{} {name}!", self.file);
                    }
                    let start = (self.totals.expanding, self.totals.parsing);
                    self.call(name, inside(tokens, whole), *place, path, depth);
                    if depth.is_none() {
                        let time = self.totals.expanding - start.0 + self.totals.parsing - start.1;
                        let slowest = &mut self.totals.slowest;
                        slowest.push((time, whole.len(), self.outer.clone()));
                        slowest.sort_by_key(|one| std::cmp::Reverse(one.0));
                        slowest.truncate(10);
                    }
                }
                Node::Module {
                    name,
                    is_open,
                    nodes,
                } => {
                    self.item("mod", name, path, depth);
                    let outside = self.scope.len();
                    self.nodes(nodes, tokens, &format!("{path}::{name}"), depth);
                    if !is_open {
                        self.scope.truncate(outside);
                    }
                }
                Node::Block { kind, name, nodes } => match name {
                    Some(name) => {
                        self.item(kind, name, path, depth);
                        self.nodes(nodes, tokens, &format!("{path}::{name}"), depth);
                    }
                    None => self.nodes(nodes, tokens, path, depth),
                },
                Node::Item { kind, name } => self.item(kind, name, path, depth),
                Node::Type { kind, name, whole } => {
                    self.item(kind, name, path, depth);
                    self.derives(whole, name);
                }
            }
        }
    }

    fn item(&mut self, kind: &str, name: &str, path: &str, depth: Option<Depth>) {
        if depth.is_some() {
            self.totals.items += 1;
            if self.prints {
                println!("{kind} {path}::{name}");
            }
        }
    }

    /// Takes every `cfg` as true, and every name for that of `std`.
    fn derives(&mut self, tokens: &[Token], name: &str) {
        let totals = &mut self.totals.derives;
        let start = Instant::now();
        let item = DeriveItem::read(tokens, |_| Ok(true));
        let derived = item.map(|item| {
            let item = item.expect("every `cfg` is true");
            item.expand(&CrateName::home(), |path| {
                let text = path.to_string();
                BuiltinDerive::from_name(text.rsplit("::").next()?)
            })
        });
        totals.time += start.elapsed();
        let mut refuse = |error: DeriveError| {
            println!("REFUSED {} {name}: {error}", self.file);
            *totals.refused.entry(error.fault.to_string()).or_default() += 1;
        };
        let derived = match derived {
            Ok(derived) => derived,
            Err(error) => return refuse(error),
        };
        let is_derived = !derived.is_empty();
        for one in derived {
            let is_other = one.outcome == DeriveOutcome::NotBuiltIn;
            totals.entries[usize::from(is_other)] += 1;
            match one.outcome {
                DeriveOutcome::NotBuiltIn => {}
                DeriveOutcome::Refused(error) => refuse(error),
                DeriveOutcome::Made(impls) => {
                    for one in impls {
                        totals.impls += 1;
                        totals.tokens += one.tokens().len();
                        // The reader must be able to take it.
                        if let Err(error) = nodes_of(one.tokens(), Place::Module) {
                            println!("NO IMPL {} {name}: {error}", self.file);
                        }
                    }
                }
            }
        }
        totals.types += usize::from(is_derived);
    }

    fn candidates(&self, name: &str) -> Vec<Rc<DeclarativeMacro>> {
        let called = |known: &&Rc<DeclarativeMacro>| *known.name == *name;
        let near: Vec<_> = self.scope.iter().rev().filter(called).cloned().collect();
        let package = self
            .package
            .as_ref()
            .and_then(|all| all.get(name))
            .map(Vec::as_slice);
        match package {
            Some([(_, only)]) if near.is_empty() => vec![Rc::clone(only)],
            _ => near,
        }
    }

    fn call(&mut self, name: &str, call: &[Token], place: Place, path: &str, depth: Option<Depth>) {
        let candidates = self.candidates(name);
        if candidates.is_empty() {
            self.totals.elsewhere += 1;
            if self.prints {
                println!("ELSEWHERE {path} {name}!");
            }
            return;
        }
        self.totals.calls[usize::from(depth.is_some())] += 1;
        let mut first_reason = None;
        for (index, called) in candidates.iter().enumerate() {
            let start = Instant::now();
            let expansion = called.expand(call, depth.unwrap_or_default());
            self.totals.expanding += start.elapsed();
            let reason = match expansion {
                Ok(expansion) => {
                    let start = Instant::now();
                    let nodes = nodes_of(expansion.tokens(), place);
                    self.totals.parsing += start.elapsed();
                    match nodes {
                        Ok(nodes) => {
                            self.totals.other += usize::from(index > 0);
                            let depth = Some(expansion.depth());
                            self.nodes(&nodes, expansion.tokens(), path, depth);
                            return;
                        }
                        Err(error) => ("not items".to_owned(), format!("{name}! {error}")),
                    }
                }
                Err(error) => (kind(&error.fault).to_owned(), error.to_string()),
            };
            first_reason.get_or_insert(reason);
        }
        let (kind, error) = first_reason.expect("there was a candidate");
        // In the first rounds over a package, another macro of the name may still be missing.
        if self.prints || self.package.is_none() {
            println!("FAILED {kind}: {} : {error}", self.outer);
        }
        *self.totals.failed.entry(kind).or_default() += 1;
    }
}

fn kind(fault: &ExpandFault) -> &'static str {
    match fault {
        ExpandFault::TooDeep { .. } => "too deep",
        ExpandFault::Unbalanced { .. } => "unbalanced",
        ExpandFault::NoMatch { .. } => "no match",
        ExpandFault::Unreadable { .. } => "unreadable rule",
        ExpandFault::Ambiguous { .. } => "ambiguous",
        ExpandFault::Fragment { .. } => "fragment",
        ExpandFault::Output { .. } => "output",
        ExpandFault::Tokens(_) => "tokens",
    }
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

/// Published manifests have `edition = ".."` on a line of its own, or none for 2015.
fn edition(package: &Path) -> Edition {
    let manifest = std::fs::read_to_string(package.join("Cargo.toml")).unwrap_or_default();
    let line = manifest
        .lines()
        .find_map(|line| line.strip_prefix("edition = "));
    match line {
        Some("\"2018\"") => Edition::E2018,
        Some("\"2021\"") => Edition::E2021,
        Some("\"2024\"") => Edition::E2024,
        _ => Edition::E2015,
    }
}

/// `crate::a::b` for `src/a/b.rs` and `src/a/b/mod.rs`.
fn module_path(file: &Path) -> String {
    let path = file.with_extension("").display().to_string();
    let path = path.trim_start_matches("src/").replace('/', "::");
    let path = path.trim_end_matches("mod").trim_end_matches("::");
    match path {
        "lib" => "crate".to_owned(),
        path => format!("crate::{path}"),
    }
}

fn run() -> Result<(), String> {
    let mut args: Vec<_> = std::env::args().skip(1).collect();
    let is_package = args.first().is_some_and(|arg| arg == "--items");
    let folder = PathBuf::from(args.pop().ok_or("give a folder")?);
    let show = |error: std::io::Error| error.to_string();
    let mut totals = Totals::default();
    let mut packages = match is_package {
        true => vec![folder.clone()],
        false => {
            let entries = std::fs::read_dir(&folder).map_err(show)?;
            entries
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<Result<Vec<_>, _>>()
                .map_err(show)?
        }
    };
    packages.sort();
    let mut known = HashMap::new();
    // Macros that macros of other files define are known after the first rounds.
    let rounds = if is_package { 4 } else { 1 };
    for package in packages {
        let mut files = Vec::new();
        rust_files(&package, &mut files).map_err(show)?;
        for round in 1..=rounds {
            totals = if is_package {
                Totals::default()
            } else {
                totals
            };
            for path in &files {
                // A file that is no text is one of the tests of some package.
                let Ok(text) = std::fs::read_to_string(path) else {
                    totals.skipped += 1;
                    continue;
                };
                let relative = path.strip_prefix(&package).unwrap_or(path);
                if is_package && !relative.starts_with("src") {
                    continue;
                }
                totals.files += 1;
                let piece = Piece::lex_file(&text).ok();
                let nodes = piece
                    .as_ref()
                    .map(|it| nodes_of(it.tokens(), Place::Module));
                let (Some(piece), Some(Ok(nodes))) = (&piece, nodes) else {
                    totals.skipped += 1;
                    continue;
                };
                let shown = path.strip_prefix(&folder).unwrap_or(path);
                let mut walk = Walk {
                    totals: &mut totals,
                    edition: edition(&package),
                    scope: Vec::new(),
                    package: is_package.then_some(&mut known),
                    prints: is_package && round == rounds,
                    file: shown.display().to_string(),
                    outer: String::new(),
                };
                walk.nodes(&nodes, piece.tokens(), &module_path(relative), None);
            }
        }
    }
    let Totals {
        files,
        skipped,
        calls: [in_files, in_expansions],
        elsewhere,
        items,
        other,
        failed,
        expanding,
        parsing,
        derives,
        slowest,
    } = totals;
    println!("TOTAL {files} files, {skipped} skipped");
    println!("TOTAL {in_files} calls in files, {in_expansions} in expansions, {items} items");
    println!("TOTAL {elsewhere} calls of other macros, {other} by another macro of that name");
    println!("TOTAL failed: {failed:?}");
    println!("TOTAL expanding {expanding:?}, parsing {parsing:?}");
    let Derives {
        types,
        entries: [built_in, others],
        impls,
        tokens,
        refused,
        time,
    } = derives;
    println!("TOTAL {types} types with {built_in} built-in derives and {others} others");
    println!("TOTAL {impls} impls of {tokens} tokens in {time:?}, refused: {refused:?}");
    for (time, tokens, call) in slowest {
        println!("SLOW {time:?} {tokens} tokens {call}");
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    // `syn` calls itself for each level of nesting, and some files nest deeply.
    let thread = std::thread::Builder::new().stack_size(256 * 1024 * 1024);
    let done = thread.spawn(run)?.join();
    Ok(done.map_err(|_| "a file made it panic")??)
}
