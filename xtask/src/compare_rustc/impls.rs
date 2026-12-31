//! Whether types have traits: ploke's answers, checked by rustc.
//!
//! The questions are about the types and traits of a package, and the traits of `std` that ploke knows. In a copy of
//! the package, each stands in the module of its type, first as `struct Ask7 where Lamp: Shine;` for ploke, then as a
//! constant that rustc cannot evaluate if ploke's answer is wrong. What rustc refuses for another reason, such as a private
//! name or `Gen<u8>` where `Gen` wants a `Shine`, is left out.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use itertools::Itertools;
use syn_parser::parser::ParsedCodeGraph;
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::nodes::{
    AnyNodeId, AsAnyNodeId, GraphNode, ItemSpan, ModuleNode, ModuleNodeId, TypeDefNode,
};
use syn_parser::parser::relations::SyntacticRelation;
use syn_parser::parser::types::{GenericParamKind, GenericParamNode, VisibilityKind};
use syn_parser::resolve::impls::{Doubt, known_traits, known_types};
use syn_parser::resolve::module_tree::ModuleTree;

use super::{XtaskError, copy_package, copy_place, failed};
use crate::std_record::known_packages;

/// The most questions about one package. If there are more, some of all kinds are taken.
const MOST: usize = 3000;

/// The same for `std` alone.
const MOST_OF_STANDARD: usize = 12_000;

/// Types to put in place of a parameter, until one fits.
const PALETTE: [&str; 6] = [
    "u8",
    "&'static str",
    "fn() -> u8",
    "::std::string::String",
    "::std::vec::Vec<u8>",
    "()",
];

/// The package for questions about `std` alone.
pub const STANDARD: &str = "std";

const BUILT_IN: [&str; 18] = [
    "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32",
    "f64", "bool", "char", "str", "!",
];

const STANDARD_LIBRARY: &str = "#![allow(dead_code)]
pub struct Lamp;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Full;
pub struct Raw(*const u8);
pub struct Cells(std::cell::Cell<u8>);
pub trait Shape {}
";

/// How a type is asked about besides by itself.
const FORMS: [&str; 7] = [
    "&'static {}",
    "&'static mut {}",
    "[{}; 2]",
    "({}, u8)",
    "::std::vec::Vec<{}>",
    "::std::option::Option<{}>",
    "::std::boxed::Box<{}>",
];

/// The file of a module, and its end if it is written inside of one.
pub(super) type ModulePlace = (PathBuf, Option<usize>);

struct Question {
    place: ModulePlace,
    ty: String,
    of_trait: String,
}

type Answer = Result<bool, Vec<String>>;

#[derive(Default)]
pub struct Counts {
    pub yes: usize,
    pub no: usize,
    pub wrong_yes: Vec<String>,
    pub wrong_no: Vec<String>,
    /// Those that ploke does not decide, by the first cause.
    pub undecided: BTreeMap<String, Vec<String>>,
    pub refused: usize,
}

pub fn compare(package: &str) -> Result<Counts, XtaskError> {
    let folder = std::path::absolute("target/compare-impls");
    let folder = folder.map_err(|e| failed("target/compare-impls", e))?;
    std::fs::create_dir_all(&folder).map_err(|e| failed(folder.display(), e))?;
    let copy = copy_place(&folder, package)?;
    if copy.is_dir() {
        std::fs::remove_dir_all(&copy).map_err(|e| failed(copy.display(), e))?;
    }
    match package {
        STANDARD => write_standard(&copy)?,
        package => drop(copy_package(package, &folder)?),
    }
    // A build script says which code there is, so it runs before ploke reads the package.
    check(&copy)?;
    let questions = match package {
        STANDARD => {
            // `std_items.rs` says that it has each `Deref` and all impls of the built-in types, so all of these are asked.
            let is_whole = |asked: &Question| {
                asked.of_trait.starts_with("::std::ops::Deref")
                    || BUILT_IN.contains(&asked.ty.as_str())
            };
            let (mut all, rest) = of_standard(&copy).into_iter().partition(is_whole);
            Vec::append(&mut all, &mut some_of(rest, MOST_OF_STANDARD));
            all
        }
        _ => {
            // rustc says nothing of a module that is not compiled, so both answers would count as right there.
            let mut all = questions(&copy)?;
            let places = all.iter().map(|asked| asked.place.clone()).collect();
            let compiled = super::inside::compiled(package, &copy, places)?;
            all.retain(|asked| compiled.contains(&asked.place));
            all
        }
    };
    let places = questions.iter().map(|asked| asked.place.clone());
    let places = places.collect_vec();
    let sources = sources(&places)?;

    let for_ploke = |at: usize| {
        let asked = &questions[at];
        format!(
            "pub struct PlokeAsk{at} where {}: {};",
            asked.ty, asked.of_trait
        )
    };
    let all: Vec<_> = (0..questions.len()).collect();
    write_questions(&sources, &places, &all, "", for_ploke)?;
    let answers = answers(&copy, questions.len())?;

    let mut counts = Counts::default();
    let mut left = all;
    left.retain(|at| answers[*at].is_some());
    counts.refused += questions.len() - left.len();
    // The two names are found by the order of rustc: an item of the type itself, if its conditions hold, comes before
    // that of a trait.
    let helper = "trait PlokeNot { const IS: bool = false; } impl<T: ?Sized> PlokeNot for T {}";
    let for_rustc = |at: usize| {
        let asked = &questions[at];
        // rustc says of the undecided ones only whether the question can be asked.
        let expected = match answers[at] {
            Some(Ok(true)) => "== true",
            Some(Ok(false)) => "== false",
            _ => "|| true",
        };
        format!(
            "const _: () = {{ extern crate std as ploke_std; struct PlokeIs<T: ?Sized>(core::marker::PhantomData<T>); \
             impl<T: ?Sized + {}> PlokeIs<T> {{ const IS: bool = true; }} \
             assert!(<PlokeIs<{}>>::IS {expected}); }};",
            with_std(&asked.of_trait),
            with_std(&asked.ty)
        )
    };
    let mut wrong = BTreeSet::new();
    for round in 0.. {
        let lines = write_questions(&sources, &places, &left, helper, for_rustc)?;
        let mut refused = BTreeSet::new();
        wrong.clear();
        for error in check(&copy)? {
            let place = error.places.iter().find_map(|place| lines.get(place));
            let Some(at) = place else {
                return Err(failed(package, error.text));
            };
            match error.code.as_deref() {
                Some("E0080") => wrong.insert(*at),
                _ => refused.insert(*at),
            };
        }
        if refused.is_empty() {
            break;
        }
        if round == 12 {
            return Err(failed(package, "rustc still refuses questions"));
        }
        counts.refused += refused.len();
        left.retain(|at| !refused.contains(at));
    }
    for at in left {
        let text = format!("{}: {}", questions[at].ty, questions[at].of_trait);
        if let Some(Err(causes)) = &answers[at] {
            let first = causes.first().cloned().unwrap_or_default();
            counts.undecided.entry(first).or_default().push(text);
            continue;
        }
        let answer = matches!(answers[at], Some(Ok(true)));
        match (answer, wrong.contains(&at)) {
            (true, false) => counts.yes += 1,
            (false, false) => counts.no += 1,
            (true, true) => counts.wrong_yes.push(text),
            (false, true) => counts.wrong_no.push(text),
        }
    }
    std::fs::remove_dir_all(&copy).map_err(|e| failed(copy.display(), e))?;
    Ok(counts)
}

fn write_standard(folder: &Path) -> Result<(), XtaskError> {
    let write = |path: &str, text: &str| {
        let path = folder.join(path);
        std::fs::write(&path, text).map_err(|e| failed(path.display(), e))
    };
    let code = folder.join("src");
    std::fs::create_dir_all(&code).map_err(|e| failed(code.display(), e))?;
    let manifest =
        "[package]\nname = \"ask-std\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n";
    write("Cargo.toml", manifest)?;
    write("src/lib.rs", STANDARD_LIBRARY)
}

/// Every known type of `std` with every known trait.
fn of_standard(copy: &Path) -> Vec<Question> {
    let file = copy.join("src/lib.rs");
    let fillings = [
        "u8",
        "Lamp",
        "Full",
        "Raw",
        "Cells",
        "str",
        "[Full]",
        "(dyn Shape + Send)",
        "&'static mut u8",
        "fn(u8) -> u8",
        "::std::option::Option<u8>",
    ];
    let mut types: Vec<String> = Vec::new();
    for (path, params) in known_types() {
        let fillings = &fillings[..if params.is_empty() { 1 } else { fillings.len() }];
        types.extend(fillings.iter().map(|filling| {
            let args = params
                .iter()
                .map(|is_const| if *is_const { "1" } else { filling });
            match params.is_empty() {
                true => format!("::std::{path}"),
                false => format!("::std::{path}<{}>", args.collect_vec().join(", ")),
            }
        }));
    }
    for form in [
        "{}",
        "&'static {}",
        "&'static mut {}",
        "*const {}",
        "*mut {}",
        "[{}; 2]",
        "[{}; 33]",
        "[{}]",
        "({},)",
        "(u8, {})",
        "fn({}) -> u8",
        "&'static [{}]",
        "&'static &'static {}",
    ] {
        types.extend(fillings.iter().map(|filling| form.replace("{}", filling)));
    }
    let built_in = BUILT_IN.iter().map(|name| name.to_string());
    types.extend(built_in.filter(|name| !fillings.contains(&name.as_str())));
    let more = [
        "()",
        "unsafe fn()",
        "extern \"C\" fn(u8)",
        "(u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, u8)",
        "(u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, u8)",
        "::std::ops::Range<f64>",
        "::std::ops::Range<u64>",
        "::std::ops::RangeInclusive<i32>",
        "::std::vec::Vec<::std::vec::Vec<Full>>",
        "::std::boxed::Box<dyn Fn(u8) -> u8>",
        "::std::boxed::Box<dyn FnOnce() + Send>",
        "::std::boxed::Box<dyn ::std::error::Error>",
        "::std::pin::Pin<::std::boxed::Box<dyn ::std::future::Future<Output = u8> + Send>>",
        "::std::boxed::Box<dyn ::std::iter::Iterator<Item = u8>>",
        "dyn ::std::any::Any",
        "dyn ::std::any::Any + Send",
        "dyn ::std::error::Error",
        "::std::sync::Arc<::std::sync::Mutex<Full>>",
        "&'static [u8]",
        "&'static mut [u8]",
        "::std::pin::Pin<&'static mut Full>",
    ];
    types.extend(more.map(str::to_string));
    let traits = known_traits();
    let mut questions = Vec::new();
    for ty in &types {
        for (path, count) in &traits {
            let mut args = match count {
                0 => vec![String::new()],
                _ => vec![format!("<{ty}>"), "<u8>".to_string()],
            };
            if path.starts_with("ops::Fn") {
                args = vec!["<()>".to_string(), "<(u8,)>".to_string()];
            }
            if path.starts_with("convert::") || path.starts_with("borrow::") && *count > 0 {
                args.extend(["<str>", "<[u8]>", "<&'static str>", "<Full>"].map(str::to_string));
            }
            questions.extend(args.into_iter().map(|args| Question {
                place: (file.clone(), None),
                ty: ty.clone(),
                of_trait: format!("::std::{path}{args}"),
            }));
        }
    }
    questions
}

/// `::std::` by the name that each question gives it: a package without `std` has no `::std`.
pub(super) fn with_std(text: &str) -> String {
    let mut parts = text.split("::std::");
    let mut all = parts.next().unwrap_or_default().to_string();
    for part in parts {
        // `crate::std::Lamp`
        let is_inside = all.ends_with(|last: char| last.is_alphanumeric() || last == '_');
        all += if is_inside { "::std::" } else { "ploke_std::" };
        all += part;
    }
    all
}

/// The files in `places` as they are now.
pub(super) fn sources(places: &[ModulePlace]) -> Result<BTreeMap<PathBuf, String>, XtaskError> {
    let files: BTreeSet<_> = places.iter().map(|(file, _)| file).collect();
    let files = files.into_iter().map(|file| {
        let text = std::fs::read_to_string(file).map_err(|e| failed(file.display(), e))?;
        Ok((file.clone(), text))
    });
    files.collect()
}

/// Puts the questions in `chosen` into the files, each on its own line. Returns the lines.
pub(super) fn write_questions(
    sources: &BTreeMap<PathBuf, String>,
    places: &[ModulePlace],
    chosen: &[usize],
    helper: &str,
    text_of: impl Fn(usize) -> String,
) -> Result<HashMap<(PathBuf, usize), usize>, XtaskError> {
    let mut lines = HashMap::new();
    let mut by_file: BTreeMap<&PathBuf, BTreeMap<usize, Vec<usize>>> = BTreeMap::new();
    for &at in chosen {
        let (file, end) = &places[at];
        let end = end.unwrap_or(sources[file].len());
        let of_file = by_file.entry(file).or_default();
        of_file.entry(end).or_default().push(at);
    }
    for (file, source) in sources {
        let mut text = String::with_capacity(source.len());
        let mut from = 0;
        for (end, chosen) in by_file.remove(file).unwrap_or_default() {
            text += &source[from..end];
            from = end;
            text += &format!("\n{helper}\n");
            let mut line = text.lines().count();
            for at in chosen {
                line += 1;
                lines.insert((file.clone(), line), at);
                text += &text_of(at);
                text.push('\n');
            }
        }
        text += &source[from..];
        std::fs::write(file, text).map_err(|e| failed(file.display(), e))?;
    }
    Ok(lines)
}

/// What ploke says to each question. `None` if it is in no module that ploke reads.
fn answers(copy: &Path, count: usize) -> Result<Vec<Option<Answer>>, XtaskError> {
    let error = |e: &dyn std::fmt::Display| failed(copy.display(), e);
    let output = syn_parser::parse_crate_with_packages(copy, known_packages()?);
    let mut output = output.map_err(|e| error(&e))?;
    let trees = output.extract_module_trees();
    let graph = output.extract_merged_graph();
    let graph = graph.ok_or_else(|| error(&"no graph"))?;
    let library = graph.library_tree(&trees).map(|tree| tree.root());
    let at = trees.iter().position(|tree| Some(tree.root()) == library);
    let at = at.ok_or_else(|| error(&"no library"))?;
    let impls = super::impls_of(&graph, &trees).map_err(|e| error(&e))?;
    let impls = &impls[at];
    let mut answers: Vec<Option<Answer>> = vec![None; count];
    // A test can read a file of the library again, and that is another item.
    let parents = parents(&trees[at]);
    for node in graph.defined_types() {
        let TypeDefNode::Struct(node) = node else {
            continue;
        };
        if !parents.contains_key(&AnyNodeId::from(node.id)) {
            continue;
        }
        let Some(number) = node.name.strip_prefix("PlokeAsk") else {
            continue;
        };
        let number: usize = number.parse().map_err(|e| error(&e))?;
        let goals = impls.asked_by(node.id.into()).map_err(|e| error(&e))?;
        let answer = impls.hold(&[], &goals).map_err(|e| error(&e))?;
        answers[number] = Some(answer.map_err(|doubts| {
            let doubts = doubts.iter();
            let calls = graph.macro_calls();
            let label = |doubt: &Doubt| match doubt {
                Doubt::Macro(id) => {
                    let call = calls.iter().find(|call| call.id == *id);
                    let name = call.map(|call| call.path.join("::"));
                    format!("macro {}", name.unwrap_or_default())
                }
                doubt => impls.reason(doubt),
            };
            doubts.map(label).collect()
        }));
    }
    Ok(answers)
}

pub(super) struct RustcError {
    pub(super) code: Option<String>,
    pub(super) text: String,
    pub(super) places: Vec<(PathBuf, usize)>,
    /// For a call with the wrong arguments, the byte with the name of the method. If a macro made it, then also those of
    /// the calls.
    pub(super) method: Vec<(PathBuf, usize)>,
}

/// The errors of rustc in the library of the package.
pub(super) fn check(copy: &Path) -> Result<Vec<RustcError>, XtaskError> {
    check_with(copy, "--cap-lints=allow")
}

/// Whether the newer trait solver of rustc judges. rustc 1.101 uses it only to see whether impls overlap.
pub(super) static IS_NEWER: AtomicBool = AtomicBool::new(false);

/// How long rustc may take. Some questions about made-up impls take it hours, or all memory.
pub(super) static SECONDS: AtomicU64 = AtomicU64::new(1200);

/// The same with these flags for rustc.
pub(super) fn check_with(copy: &Path, flags: &str) -> Result<Vec<RustcError>, XtaskError> {
    let mut command = Command::new("sh");
    let limits = "ulimit -v 3500000; exec timeout \"$0\" cargo \"$@\"";
    let seconds = SECONDS.load(Ordering::Relaxed);
    command.args(["-c", limits, &seconds.to_string()]);
    if IS_NEWER.load(Ordering::Relaxed) {
        command.args(["rustc", "--profile=check", "--lib", "--message-format=json"]);
        command.args(["--", "-Znext-solver=globally"]);
        // Only this crate may use the flag, so the build scripts of others see a stable compiler.
        let manifest = copy.join("Cargo.toml");
        let text = std::fs::read_to_string(&manifest);
        let text = text.map_err(|e| failed(manifest.display(), e))?;
        let manifest: toml::Table =
            toml::from_str(&text).map_err(|e| failed(manifest.display(), e))?;
        let name = |table: &str| Some(manifest.get(table)?.get("name")?.as_str()?.to_string());
        let name = name("lib").or_else(|| name("package")).unwrap_or_default();
        command.env("RUSTC_BOOTSTRAP", name.replace('-', "_"));
    } else {
        command.args(["check", "--lib", "--message-format=json"]);
        command.env_remove("RUSTC_BOOTSTRAP");
    }
    let output = command
        .current_dir(copy)
        .env("RUSTFLAGS", flags)
        .env_remove("CARGO_TARGET_DIR")
        .output()
        .map_err(|e| failed("cargo", e))?;
    let mut errors = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let line: serde_json::Value = serde_json::from_str(line).map_err(|e| failed("cargo", e))?;
        let message = &line["message"];
        if line["reason"] != "compiler-message" || message["level"] != "error" {
            continue;
        }
        let text = message["message"].as_str().unwrap_or_default();
        if text.starts_with("aborting due to") {
            continue;
        }
        let mut places = Vec::new();
        for span in message["spans"].as_array().into_iter().flatten() {
            // What a macro such as `assert!` made has the place of the call further out.
            let mut next = span;
            while next.is_object() {
                let file = copy.join(next["file_name"].as_str().unwrap_or_default());
                places.push((file, next["line_start"].as_u64().unwrap_or(0) as usize));
                next = &next["expansion"]["span"];
            }
        }
        let mut method = Vec::new();
        let mut notes = message["children"].as_array().into_iter().flatten();
        let note = notes.find(|note| note["message"] == "method defined here");
        let mut spans = note.and_then(|note| note["spans"].as_array());
        if let Some(spans) = spans.take() {
            let mut next = spans.iter().find(|span| span["is_primary"] == true);
            while let Some(span) = next.filter(|span| span.is_object()) {
                let file = copy.join(span["file_name"].as_str().unwrap_or_default());
                method.push((file, span["byte_start"].as_u64().unwrap_or(0) as usize));
                next = Some(&span["expansion"]["span"]);
            }
        }
        errors.push(RustcError {
            code: message["code"]["code"].as_str().map(str::to_string),
            text: message["rendered"].as_str().unwrap_or(text).to_string(),
            places,
            method,
        });
    }
    if errors.is_empty() && !output.status.success() {
        let text = String::from_utf8_lossy(&output.stderr);
        let is_out = ["signal: ", "memory allocation", "out of memory"];
        if output.status.code() != Some(124) && !is_out.iter().any(|word| text.contains(word)) {
            return Err(failed(copy.display(), text));
        }
        errors.push(RustcError {
            code: Some("no end".to_string()),
            text: text.to_string(),
            places: Vec::new(),
            method: Vec::new(),
        });
    }
    Ok(errors)
}

/// The module around each item.
pub(super) fn parents(tree: &ModuleTree) -> HashMap<AnyNodeId, ModuleNodeId> {
    let mut parents: HashMap<AnyNodeId, ModuleNodeId> = HashMap::new();
    for relation in tree.tree_relations() {
        match relation.rel() {
            SyntacticRelation::Contains { source, target } => {
                parents.insert(target.as_any(), *source);
            }
            SyntacticRelation::ResolvesToDefinition { source, target }
            | SyntacticRelation::CustomPath { source, target } => {
                parents.insert(target.as_any(), *source);
            }
            _ => {}
        }
    }
    parents
}

pub(super) fn place_of(
    tree: &ModuleTree,
    parents: &HashMap<AnyNodeId, ModuleNodeId>,
    module: &ModuleNode,
) -> Option<ModulePlace> {
    if let Some(file) = module.file_path() {
        return Some((file.clone(), None));
    }
    let ItemSpan::Written { place, .. } = module.span else {
        return None;
    };
    let mut next = parents.get(&module.id.into())?;
    loop {
        let around = tree.modules().get(next)?;
        if let Some(file) = around.file_path() {
            return Some((file.clone(), Some(place.range().end - 1)));
        }
        next = parents.get(&around.id.into())?;
    }
}

/// `<u8, 'static, 1>` for the parameters of an item.
fn args(params: &[GenericParamNode], types: &str) -> String {
    let args = params.iter().map(|param| match &param.kind {
        GenericParamKind::Type { .. } => types,
        GenericParamKind::Lifetime { .. } => "'static",
        GenericParamKind::Const { .. } => "1",
    });
    match params {
        [] => String::new(),
        _ => format!("<{}>", args.collect_vec().join(", ")),
    }
}

fn has_types(params: &[GenericParamNode]) -> bool {
    let mut params = params.iter();
    params.any(|param| matches!(param.kind, GenericParamKind::Type { .. }))
}

/// The types of the package, each with the place for questions about it and with some fillings for its parameters.
pub(super) fn own_types(
    graph: &ParsedCodeGraph,
    tree: &ModuleTree,
    parents: &HashMap<AnyNodeId, ModuleNodeId>,
) -> Vec<(ModulePlace, Vec<String>)> {
    let mut plain = Vec::new();
    let mut types = Vec::new();
    for node in graph.defined_types() {
        let params = match node {
            TypeDefNode::Struct(node) => &node.generic_params,
            TypeDefNode::Enum(node) => &node.generic_params,
            TypeDefNode::Union(node) => &node.generic_params,
            TypeDefNode::TypeAlias(_) => continue,
        };
        let Some(module) = parents.get(&node.any_id()) else {
            continue;
        };
        let module = &tree.modules()[module];
        let Some(place) = place_of(tree, parents, module) else {
            continue;
        };
        if params.is_empty() && *node.visibility() == VisibilityKind::Public {
            plain.push(format!("{}::{}", module.path.join("::"), node.name()));
        }
        types.push((place, node.name(), params));
    }
    let types = types.into_iter().map(|(place, name, params)| {
        let fillings = match has_types(params) {
            true => {
                let own = plain.iter().map(String::as_str).take(2);
                PALETTE.into_iter().chain(own).collect_vec()
            }
            false => vec!["u8"],
        };
        let fillings = fillings.into_iter();
        let types = fillings.map(|filling| format!("{name}{}", args(params, filling)));
        (place, types.collect())
    });
    types.collect()
}

fn questions(copy: &Path) -> Result<Vec<Question>, XtaskError> {
    let error = |e: &dyn std::fmt::Display| failed(copy.display(), e);
    let output = syn_parser::parse_crate_with_packages(copy, known_packages()?);
    let mut output = output.map_err(|e| error(&e))?;
    let trees = output.extract_module_trees();
    let graph = output.extract_merged_graph();
    let graph = graph.ok_or_else(|| error(&"no graph"))?;
    let tree = graph.library_tree(&trees);
    let tree = tree.ok_or_else(|| error(&"no library"))?;
    let parents = parents(tree);
    let types = own_types(&graph, tree, &parents);
    let mut traits = Vec::new();
    for node in graph.traits() {
        let Some(module) = parents.get(&node.id.into()) else {
            continue;
        };
        let path = format!("{}::{}", tree.modules()[module].path.join("::"), node.name);
        traits.push((path, &node.generic_params));
    }

    let mut questions = Vec::new();
    let mut add = |place: &ModulePlace, ty: String, of_trait: &str| {
        questions.push(Question {
            place: place.clone(),
            ty,
            of_trait: of_trait.to_string(),
        });
    };
    let std_traits = known_traits();
    let mut number = 0usize;
    for (place, fillings) in &types {
        for (at, ty) in fillings.iter().enumerate() {
            let mut asked: Vec<String> = Vec::new();
            for (path, params) in &traits {
                asked.push(format!("{path}{}", args(params, "u8")));
                if has_types(params) {
                    asked.push(format!("{path}{}", args(params, ty)));
                }
            }
            for (path, count) in &std_traits {
                asked.push(match count {
                    0 => format!("::std::{path}"),
                    count => format!("::std::{path}<{}>", vec![&ty[..]; *count].join(", ")),
                });
            }
            for of_trait in asked {
                number += 1;
                // The first filling with every trait, and a part of the others and of the forms
                if at == 0 || number % 3 == 0 {
                    add(place, ty.clone(), &of_trait);
                }
                if number % 4 == 0 {
                    let form = FORMS[number / 4 % FORMS.len()];
                    add(place, form.replace("{}", ty), &of_trait);
                }
            }
        }
    }
    let root = &tree.modules()[&tree.root()];
    if let Some(place) = place_of(tree, &parents, root) {
        for (path, params) in &traits {
            let object = format!("dyn {path}{}", args(params, "u8"));
            for (of_trait, params) in &traits {
                let of_trait = format!("{of_trait}{}", args(params, "u8"));
                add(&place, object.clone(), &of_trait);
                if params.is_empty() {
                    add(&place, format!("&'static ({object})"), &of_trait);
                }
            }
            for of_trait in ["Send", "Sync", "Sized", "Unpin", "Copy"] {
                add(
                    &place,
                    object.clone(),
                    &format!("::std::marker::{of_trait}"),
                );
            }
        }
    }
    Ok(some_of(questions, MOST))
}

/// At most `most` of `questions`, with the same distance between them.
pub(super) fn some_of<T>(mut questions: Vec<T>, most: usize) -> Vec<T> {
    let count = questions.len();
    let mut at = 0;
    questions.retain(|_| {
        at += 1;
        count <= most || at * most / count != (at - 1) * most / count
    });
    questions
}
