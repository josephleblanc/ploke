//! Fills [`Facts`] from the database and the tree of each body.
//!
//! The database says what a name leads to, the tree what is written. What only the tree has is a gap: see `tree.rs`.

use std::cmp::Reverse;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::sync::OnceLock;

use cargo_toml::Edition;
use cozo::DataValue;
use itertools::{Either, Itertools};
use ploke_core::Answer;
use ploke_db::code_uses::{Cause, Target as Named, uses_of_all};
use ploke_db::package_links::LinkGap;
use ploke_db::{Database, to_uuid};
use ploke_transform::schema::body_uses::{GapCause, Meant, TARGET_TABLES};
use ploke_transform::transform::{Names, Parsed, Together, Typed};
use syn_parser::parser::bodies::UseKind;
use syn_parser::parser::code::Code as BodyCode;
use syn_parser::resolve::impls::take_codes;
use syn_parser::{ParsedWorkspace, in_parallel};

use super::c_names::CNames;
use super::closures::{self, Number};
use super::facts::{Facts, Gap, Piece, PieceId, PieceKind, Reason, Refusal, Step, Target, Unsafe};
use super::listed::{Ends, Listed};
use super::lists::Forbidden;
use super::source::{self, Code, Header, Seen, Written};
use super::tree::{self, BEHIND_USE, Handed, Tree, id_of};
use super::unread_features;
use super::unsafety;
use crate::XtaskError;
use crate::compare_rustc::failed;

/// As [`to_uuid`] gives it. `uuid` is no dependency of this package.
pub type Id = [u8; 16];

pub struct Rows<'d>(pub &'d Database);

pub fn id(value: &DataValue) -> Result<Id, XtaskError> {
    to_uuid(value)
        .map(|id| *id.as_bytes())
        .map_err(|e| failed("an ID", e))
}

fn some_id(value: &DataValue) -> Result<Option<Id>, XtaskError> {
    if *value == DataValue::Null {
        Ok(None)
    } else {
        id(value).map(Some)
    }
}

pub fn text(value: &DataValue) -> String {
    value.get_str().unwrap_or_default().to_string()
}

fn list(value: &DataValue) -> &[DataValue] {
    value.get_slice().unwrap_or_default()
}

fn texts(value: &DataValue) -> Vec<String> {
    list(value).iter().map(text).collect()
}

fn range(value: &DataValue) -> Option<Range<usize>> {
    let [start, end] = list(value) else {
        return None;
    };
    Some(start.get_int()? as usize..end.get_int()? as usize)
}

impl Rows<'_> {
    pub fn of(&self, script: &str) -> Result<Vec<Vec<DataValue>>, XtaskError> {
        let found = self.0.raw_query(script).map_err(|e| failed(script, e))?;
        Ok(found.rows)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Table {
    Function,
    Method,
    Const,
    AssocConst,
    Static,
    Macro,
}

struct Owner {
    id: Id,
    table: Table,
    name: String,
    parent: Id,
    /// `None` if a macro made it.
    span: Option<Range<usize>>,
    sight: Sight,
    cfgs: Vec<String>,
    has_code: bool,
}

/// Who can see an item.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Sight {
    Public,
    Package,
    Super,
    /// `pub(in a::b)`
    Path,
    Module,
}

fn sight(kind: &DataValue, path: &DataValue) -> Sight {
    match (kind.get_str(), &texts(path)[..]) {
        (Some("public"), _) => Sight::Public,
        (Some("crate"), _) => Sight::Package,
        (Some("restricted"), [path]) if path == "super" => Sight::Super,
        (Some("restricted"), _) => Sight::Path,
        _ => Sight::Module,
    }
}

struct Module {
    path: Vec<String>,
    above: Vec<Id>,
    cfgs: Vec<String>,
}

struct Impl {
    span: Option<Range<usize>>,
    has_trait: bool,
}

struct Made {
    text: Option<String>,
    is_derive: bool,
    from_script: bool,
    /// The call in the file.
    at: usize,
}

/// Where an item stands.
#[derive(Debug, Clone, Default)]
struct Home {
    module: Vec<String>,
    own: Option<Id>,
    /// The nearest function, method, const or static in whose code it stands.
    code: Option<Id>,
    /// The module of the file.
    file: Option<Id>,
    /// The modules without one above, one for each target.
    roots: BTreeSet<Id>,
    is_test: bool,
    /// An attribute macro on the item or on something around it. Then nothing of the item is certain to be as it is written:
    /// not its code, its signature or its fields. The resolver links no `use` with one.
    attribute: Option<String>,
}

#[derive(Debug, Clone)]
struct Link {
    bytes: Range<usize>,
    kind: UseKind,
    target: Id,
    /// Whether it is this one, and not perhaps another.
    is_sure: bool,
    /// As in `TARGET_TABLES`.
    target_kind: &'static str,
}

struct Outside {
    bytes: Range<usize>,
    kind: UseKind,
    ends: Vec<End>,
}

struct End {
    path: Vec<String>,
    /// Whether it is this one, and not perhaps another. That can be a guess: each imported name of a package that is not
    /// stored can be a trait. A path into such a package says it only if it is alone.
    is_sure: bool,
    /// Whether it is an item of a trait, for which any impl can run.
    is_any_impl: bool,
    /// Whether it runs nothing else.
    is_quiet: bool,
    /// Why it does not lead to an item.
    cause: Option<Cause>,
}

/// A name in code without an end in the package, or a part of the code that was not read.
struct Missing {
    /// Empty if it is about all of the code.
    bytes: Range<usize>,
    kind: Option<UseKind>,
    cause: GapCause,
    path: String,
}

/// What the database has of one body.
#[derive(Default)]
struct Body {
    links: Vec<Link>,
    outside: Vec<Outside>,
    missing: Vec<Missing>,
}

impl Body {
    /// The gaps of the calls of a value that is written as `name`, by their numbers.
    fn of_value<'s>(&'s self, name: &'s str) -> impl Iterator<Item = usize> + 's {
        let missing = self.missing.iter().enumerate();
        let same =
            missing.filter(move |(_, one)| one.cause == GapCause::OfValue && one.path == name);
        same.map(|(number, _)| number)
    }
}

struct Graph {
    packages: HashMap<Id, Package>,
    modules: HashMap<Id, Module>,
    /// The item around each impl, trait, type, const and static.
    around: HashMap<Id, Id>,
    /// The function, method, const or static in whose code an item stands. It comes before the module in `around`.
    in_code: HashMap<Id, Id>,
    files: BTreeMap<Id, File>,
    impls: HashMap<Id, Impl>,
    /// The type that each impl is for. A derive makes its impls from the text of the type, so an attribute macro on the type
    /// makes them uncertain as well; [`Graph::home`] looks there.
    of_type: HashMap<Id, Id>,
    traits: HashMap<Id, String>,
    made: HashMap<Id, Made>,
    /// Attribute macros by the item that has them.
    attributes: HashMap<Id, String>,
    tests: HashSet<Id>,
    bodies: HashMap<Id, Body>,
    owners: Vec<Owner>,
    /// All items of traits, with and without a default.
    trait_items: HashSet<Id>,
}

struct Package {
    name: String,
    root: String,
    /// `core`, if that is another package here. Then `core::go` does not have to be of the standard library.
    not_std: Option<String>,
}

const STANDARD_LIBRARY: [&str; 3] = ["std", "core", "alloc"];

struct File {
    path: String,
    package: Id,
    text: String,
    /// Where each line starts.
    lines: Vec<usize>,
}

impl File {
    fn line(&self, byte: usize) -> usize {
        self.lines.partition_point(|start| *start <= byte)
    }
}

/// What is known of all items before their code is read.
struct Items {
    /// The features that some package can have. A package is not named here, so only the others are certain, as off.
    features: HashSet<String>,
    /// The type of an impl, as written, with its trait.
    headers: HashMap<Id, Header>,
    owners: HashMap<Id, usize>,
}

/// Something that a piece can run, before pieces have numbers.
#[derive(Debug, Clone)]
enum To {
    Item(Id),
    Closure(usize),
    Outside(String),
}

#[derive(Default)]
struct Draft {
    /// Where a closure starts.
    start: usize,
    closure: Option<Number>,
    /// What it runs, where, and whether it is certain.
    steps: Vec<(To, usize, bool)>,
    /// Where each item in `steps` is. For `x.fmt()` there can be thousands, and code has many such calls.
    items: HashMap<Id, usize>,
    gaps: Vec<(Reason, String, usize)>,
    /// What its own text refuses, also what the tree says of code.
    refusals: Vec<(Unsafe, String, usize)>,
    can_panic: bool,
}

/// The graph of each package of a workspace, with its trees.
pub fn crates_of(parsed: &ParsedWorkspace) -> Result<Vec<Parsed<'_>>, XtaskError> {
    let crates = parsed.crates.iter().map(|one| {
        let output = &one.parser_output;
        let graph = output.merged_graph.as_ref();
        let graph = graph.ok_or_else(|| failed(&one.crate_context.name, "it has no graph"))?;
        Ok((graph, &output.module_trees[..]))
    });
    crates.collect()
}

/// What is asked of the packages before they are stored.
pub struct Trees {
    c_names: Arc<CNames>,
    /// The code of each owner.
    by_owner: HashMap<Id, Tree>,
    /// See [`unsafety::Outside::has_2015`].
    has_2015: bool,
    /// The names that mean a package that is not ours ([`unsafety::Outside`]). Filled when the rows are there, in [`facts`].
    outside: OnceLock<unsafety::Outside>,
    /// For each item of a trait that is declared here, what a call of it can run where only the trait is known.
    of_traits: HashMap<Id, OfTrait>,
}

impl Trees {
    fn new(c_names: Arc<CNames>) -> Self {
        Self {
            c_names,
            by_owner: HashMap::new(),
            has_2015: false,
            outside: OnceLock::new(),
            of_traits: HashMap::new(),
        }
    }
}

/// The items with code in all impls and the default. In `open` stands why there can be more.
#[derive(Default)]
struct OfTrait {
    items: Vec<Id>,
    open: Option<String>,
}

/// The code of each package, in the order of `parsed.crates`, taken out of its graph as it is before a package is stored:
/// the graph keeps what tells of impls in the code, and is asked for its impls without the rest.
pub fn without_code(parsed: &mut ParsedWorkspace) -> Result<Vec<Vec<Arc<BodyCode>>>, XtaskError> {
    parsed
        .crates
        .iter_mut()
        .map(|one| {
            let graph = one
                .parser_output
                .merged_graph
                .as_mut()
                .ok_or_else(|| failed(&one.crate_context.name, "it has no graph"))?;
            Ok(take_codes(graph))
        })
        .collect()
}

/// Reads the code of all packages once, before they are stored: then it is gone. `codes` is the code of each package,
/// in the order of `parsed.crates`, taken out of its graph by `take_codes`: the graph is asked for its impls without it,
/// as it is when its rows are made. Of each package: the tree of each of its bodies, and the rows that are stored of its code.
pub fn trees(
    parsed: &ParsedWorkspace,
    codes: &[Vec<Arc<BodyCode>>],
    c_names: Arc<CNames>,
) -> Result<(Trees, Vec<Typed>), XtaskError> {
    let crates = crates_of(parsed)?;
    let (together, names) =
        Together::read_with_names(&crates).map_err(|e| failed("the packages", e))?;
    let _trees = tracing::info_span!("index/read code/trees").entered();
    // The largest first, so that at the end no thread waits for it. Each keeps the number of its package.
    let mut each: Vec<_> = names.into_iter().enumerate().collect();
    each.sort_by_key(|(at, _)| Reverse(codes[*at].len()));
    let read_one = |(at, names): (usize, Names)| -> Result<_, XtaskError> {
        let name = &parsed.crates[at].crate_context.name;
        let codes = &codes[at];
        let report = together.code_in(at, codes).map_err(|e| failed(name, e))?;
        let mut trees = Vec::new();
        for (body, code) in report.bodies.iter().zip(codes) {
            if !std::ptr::eq(body.code, &**code) {
                return Err(failed(name, "the bodies are not in the order of its code"));
            }
            let tree = tracing::info_span!("index/read code/trees/tree of a body")
                .in_scope(|| Tree::new(code.clone(), body))
                .map_err(|e| failed(name, e))?;
            trees.push((id_of(body.owner.into()), tree));
        }
        let typed = together
            .typed_of(at, names, report)
            .map_err(|e| failed(name, e))?;
        Ok((at, trees, typed))
    };
    // A few at a time: the bodies of each are read on all threads, and each holds its report until it is read.
    let mut read = Vec::with_capacity(each.len());
    for group in each.into_iter().chunks(AT_ONCE).into_iter() {
        let group: Vec<_> = group.collect();
        read.extend(in_parallel(group, read_one).map_err(|e| failed("the packages", e))?);
    }
    let read = read.into_iter().collect::<Result<Vec<_>, _>>()?;
    let mut targets = parsed
        .crates
        .iter()
        .flat_map(|one| &one.crate_context.targets);
    let mut trees = Trees {
        has_2015: targets.any(|target| target.edition == Edition::E2015),
        ..Trees::new(c_names)
    };
    let mut by_number = BTreeMap::new();
    for (at, part, typed) in read {
        trees.by_owner.extend(part);
        by_number.insert(at, typed);
    }
    let of_traits = together.runs_of_traits();
    let of_traits = of_traits.map_err(|e| failed("the impls", e))?.into_iter();
    trees.of_traits = of_traits
        .map(|(item, (runs, gaps))| {
            let own = OfTrait {
                items: runs.into_iter().map(|own| id_of(own.into())).collect(),
                open: gaps.first().map(|gap| format!("{gap:?}")),
            };
            (id_of(item.into()), own)
        })
        .collect();
    Ok((trees, by_number.into_values().collect()))
}

/// How many packages have their code read at once. More fills no thread, and each holds its report until it is read.
const AT_ONCE: usize = 2;

/// The names that mean a package that is not ours, as the code writes them ([`unsafety::Outside`]). The packages that the build
/// depends on and the standard library, each under the name that the code has for it, without a dependency that is one of ours
/// under another name (`fancy = { package = "ours" }`: the row says `package` and, when it is stored, the namespace). After a
/// leading `::` only an `extern crate .. as name` of ours can put our package behind such a name, and in edition 2015 what is in
/// the root module. Without `::`, a module of ours
/// and an import of ours under another name can have it too, so each of those names is taken out. A bare name is outside only if it
/// is known to be: a macro of `std`, or brought by an import that leads outside, and no macro or other import of ours has it
/// ([`unsafety::Bare`]). That refuses more than rustc would: a `mod core` in one file makes `core::some_macro!` of another file refused. It never refuses less, which is what
/// matters.
fn outside(rows: &Rows, graph: &Graph, trees: &Trees) -> Result<unsafety::Outside, XtaskError> {
    let underscore = |name: String| name.replace('-', "_");
    let own: BTreeSet<String> = graph
        .packages
        .values()
        .map(|package| underscore(package.name.clone()))
        .collect();
    let mut crates: BTreeSet<String> = STANDARD_LIBRARY
        .iter()
        .map(|name| name.to_string())
        .collect();
    for row in
        rows.of("?[name, package, of] := *dependency{ name, package, package_id: of @ 'NOW' }")?
    {
        let (name, package) = (underscore(text(&row[0])), underscore(text(&row[1])));
        let stored = id(&row[2]).is_ok_and(|of| graph.packages.contains_key(&of));
        if own.contains(&package) || stored {
            crates.remove(&name);
        } else {
            crates.insert(name);
        }
    }
    let mut names = crates.clone();
    for row in rows.of("?[name] := *module{ name @ 'NOW' }")? {
        names.remove(&text(&row[0]));
    }
    // Only an import with `as` has its `original_name`.
    let imports = rows.of(
        "?[visible, kind, path, renamed] := *import{ visible_name: visible, original_name: original, import_kind: kind, source_path: path @ 'NOW' }, renamed = !is_null(original)",
    )?;
    let is_renamed = |row: &[DataValue]| row[3].get_bool() == Some(true);
    for row in imports.iter().filter(|row| is_renamed(row)) {
        let visible = text(&row[0]);
        names.remove(&visible);
        if text(&row[1]) == "ExternCrate" {
            crates.remove(&visible);
        }
    }
    // Now `names` is whole. What an import brings from elsewhere is ours, and so is each macro of ours, also one in a body.
    let (led_out, mut ours): (BTreeSet<_>, BTreeSet<_>) = imports.iter().partition_map(|row| {
        let leads_out = texts(&row[2])
            .first()
            .is_some_and(|first| names.contains(first));
        match leads_out {
            true => Either::Left(text(&row[0])),
            false => Either::Right(text(&row[0])),
        }
    });
    for row in rows.of("?[name] := *macro{ name @ 'NOW' }")? {
        ours.insert(text(&row[0]));
    }
    for tree in trees.by_owner.values() {
        let written = tree.code.macro_rules.iter();
        ours.extend(written.map(|(_, one)| tree.code.text(one.name).to_string()));
    }
    let bare = unsafety::Bare {
        led_out: &led_out - &ours,
        ours,
    };
    Ok(unsafety::Outside {
        crates,
        names,
        bare,
        has_2015: trees.has_2015,
    })
}

pub fn facts(db: &Database, trees: &Trees, forbidden: &Forbidden) -> Result<Facts, XtaskError> {
    let (graph, known, list) =
        tracing::info_span!("facts/read back").in_scope(|| -> Result<_, XtaskError> {
            let graph = Graph::read(&Rows(db))?;
            let known = graph.known(&Rows(db))?;
            let list = List {
                forbidden,
                listed: listed(db, &graph, &known, forbidden)?,
            };
            Ok((graph, known, list))
        })?;
    let outside =
        tracing::info_span!("facts/outside").in_scope(|| outside(&Rows(db), &graph, trees))?;
    let _ = trees.outside.set(outside);
    let workers = std::thread::available_parallelism().map_or(1, usize::from);
    let part = graph.owners.len().div_ceil(workers).max(1);
    let drafts: Vec<Vec<Draft>> = tracing::info_span!("facts/draft").in_scope(|| {
        std::thread::scope(|scope| {
            let parts = graph.owners.chunks(part).map(|owners| {
                let (graph, known, list) = (&graph, &known, &list);
                scope.spawn(move || {
                    let _draft = tracing::info_span!("facts/draft/body").entered();
                    owners
                        .iter()
                        .map(|owner| graph.draft(owner, known, trees, list))
                        .collect::<Vec<_>>()
                })
            });
            let parts: Vec<_> = parts.collect();
            parts
                .into_iter()
                .flat_map(|part| part.join().expect("no panic"))
                .collect()
        })
    });
    let mut facts = tracing::info_span!("facts/pieces")
        .in_scope(|| graph.pieces(&known, drafts, trees.c_names.clone()));
    tracing::info_span!("facts/unread: what is not in the graph")
        .in_scope(|| graph.unread(&Rows(db), &known, &mut facts))?;
    tracing::info_span!("facts/unread features")
        .in_scope(|| unread_features::mark(db, &mut facts))?;
    tracing::info_span!("facts/refused")
        .in_scope(|| graph.refused(&Rows(db), &known, &mut facts))?;
    facts.list_notes = list.listed.notes;
    Ok(facts)
}

/// What `of` gives for each of `all`, on all threads, in the order of `all`.
fn in_threads<T: Send, R: Send>(
    all: Vec<T>,
    of: impl Fn(T) -> Result<R, XtaskError> + Send + Sync,
) -> Result<Vec<R>, XtaskError> {
    let of = &of;
    std::thread::scope(|scope| {
        let workers = std::thread::available_parallelism().map_or(1, usize::from);
        let part = all.len().div_ceil(workers).max(1);
        let parts = all
            .into_iter()
            .chunks(part)
            .into_iter()
            .map(|group| {
                let group: Vec<_> = group.collect();
                scope.spawn(move || group.into_iter().map(&of).collect::<Result<Vec<_>, _>>())
            })
            .collect::<Vec<_>>();
        let parts: Vec<_> = parts
            .into_iter()
            .map(|part| part.join().expect("no panic"))
            .collect::<Result<_, XtaskError>>()?;
        Ok(parts.into_iter().flatten().collect())
    })
}

fn listed(
    db: &Database,
    graph: &Graph,
    known: &Items,
    forbidden: &Forbidden,
) -> Result<Listed, XtaskError> {
    let lines: Vec<_> = forbidden.entries().map(|(_, line)| line).collect();
    Listed::read(db, graph.ends(db, &lines, known)?, |config, lines| {
        let script = "?[root] := *workspace_metadata{id, root_path: root @ 'NOW'}";
        let roots = Rows(db).of(script)?;
        let root = roots.first().map(|row| text(&row[0]));
        let root = root.ok_or_else(|| failed(script, "no workspace"))?;
        let (db, _) = super::index(Path::new(&root), config)?;
        let graph = Graph::read(&Rows(&db))?;
        let known = graph.known(&Rows(&db))?;
        graph.ends(&db, lines, &known)
    })
}

impl Graph {
    fn read(rows: &Rows) -> Result<Self, XtaskError> {
        let mut packages = HashMap::new();
        for row in rows.of(
            "?[ns, name, root] := *crate_context{namespace: ns, name, root_path: root @ 'NOW'}",
        )? {
            packages.insert(
                id(&row[0])?,
                Package {
                    name: text(&row[1]).replace('-', "_"),
                    root: text(&row[2]),
                    not_std: None,
                },
            );
        }
        let mut modules = HashMap::new();
        for row in rows
            .of("?[id, path, above, cfgs] := *module{id, path, module_id: above, cfgs @ 'NOW'}")?
        {
            let above = some_id(&row[2])?.into_iter().collect();
            modules.insert(
                id(&row[0])?,
                Module {
                    path: texts(&row[1]),
                    above,
                    cfgs: texts(&row[3]),
                },
            );
        }
        let mut files = BTreeMap::new();
        let scripts = rows.of(
            "?[id, path, ns, by] := *file_mod{owner_id: id, file_path: path, namespace: ns, declared_by: by @ 'NOW'}",
        )?;
        let read = in_threads(scripts.clone(), |row| {
            let path = text(&row[1]);
            let content = std::fs::read_to_string(&path).map_err(|e| failed(&path, e))?;
            let starts = content.match_indices('\n').map(|(at, _)| at + 1);
            let lines = std::iter::once(0).chain(starts).collect();
            Ok((path, content, lines))
        })?;
        for (row, (path, content, lines)) in scripts.into_iter().zip(read) {
            let of = id(&row[0])?;
            files.insert(
                of,
                File {
                    path,
                    package: id(&row[2])?,
                    text: content,
                    lines,
                },
            );
            let by = list(&row[3])
                .iter()
                .map(id)
                .collect::<Result<Vec<_>, _>>()?;
            if !by.is_empty() {
                let module = modules
                    .get_mut(&of)
                    .ok_or_else(|| failed("a file", "it has no module"))?;
                module.above = by;
            }
        }
        let mut around = HashMap::new();
        let mut impls = HashMap::new();
        for row in rows.of(
            "?[id, above, span, of] := *impl{id, module_id: above, span, trait_type: of @ 'NOW'}",
        )? {
            around.insert(id(&row[0])?, id(&row[1])?);
            impls.insert(
                id(&row[0])?,
                Impl {
                    span: range(&row[2]),
                    has_trait: row[3] != DataValue::Null,
                },
            );
        }
        let mut traits = HashMap::new();
        for row in rows.of("?[id, above, name] := *trait{id, module_id: above, name @ 'NOW'}")? {
            around.insert(id(&row[0])?, id(&row[1])?);
            traits.insert(id(&row[0])?, text(&row[2]));
        }
        let mut of_type = HashMap::new();
        for row in rows.of(
            "?[of, ty] := *type_user{ target_id: ty, role: 'ImplSelf', owner_id: of, depth @ 'NOW' }, depth == 0",
        )? {
            of_type.insert(id(&row[0])?, id(&row[1])?);
        }
        let script = "?[id, above] := *struct{id, module_id: above @ 'NOW'}
            ?[id, above] := *union{id, module_id: above @ 'NOW'}
            ?[id, above] := *enum{id, module_id: above @ 'NOW'}";
        for row in rows.of(script)? {
            around.insert(id(&row[0])?, id(&row[1])?);
        }
        let in_code = rows.of(
            "?[item, of] := *syntax_edge{source_id: of, target_id: item, relation_kind @ 'NOW'},
                relation_kind in ['CodeItem', 'InitializerItem']",
        )?;
        let in_code = in_code.iter().map(|row| Ok((id(&row[0])?, id(&row[1])?)));
        let in_code = in_code.collect::<Result<HashMap<_, _>, XtaskError>>()?;
        let mut attributes = HashMap::new();
        for row in rows.of(
            "?[on, path] := *macro_call{id, place: 'Attribute', outcome: 'Gap', on_id: on, path @ 'NOW'}, !is_null(on)",
        )? {
            attributes.insert(id(&row[0])?, text(&row[1]));
        }
        let mut tests = HashSet::new();
        for row in rows.of("?[of, name] := *attribute{owner_id: of, index, name @ 'NOW'}")? {
            let name = text(&row[1]).replace(' ', "");
            if name == "test" || name.ends_with("::test") || name == "bench" {
                tests.insert(id(&row[0])?);
            }
        }
        let mut owners = owners(rows)?;
        let of_traits = owners
            .iter()
            .filter(|owner| traits.contains_key(&owner.parent));
        let trait_items = of_traits.map(|owner| owner.id).collect();
        // What a trait only asks for is not code.
        let made = made(rows)?;
        let is_derived = |owner: &Owner| made.get(&owner.id).is_some_and(|made| made.is_derive);
        owners
            .retain(|owner| owner.has_code || owner.table == Table::Function || is_derived(owner));
        let bodies = bodies(rows)?;
        let mut graph = Self {
            packages,
            modules,
            around,
            in_code,
            files,
            impls,
            of_type,
            traits,
            made,
            attributes,
            tests,
            bodies,
            owners,
            trait_items,
        };
        for owner in &graph.owners {
            graph.around.entry(owner.id).or_insert(owner.parent);
        }
        graph.find_not_std(rows)?;
        Ok(graph)
    }

    fn home(&self, item: Id) -> Home {
        let mut home = Home {
            attribute: self.attributes.get(&item).cloned(),
            ..Home::default()
        };
        let mut now = item;
        while !self.modules.contains_key(&now) {
            let code = self.in_code.get(&now);
            home.code = home.code.or(code.copied());
            let Some(above) = code.or_else(|| self.around.get(&now)) else {
                break;
            };
            now = *above;
            home.attribute = home
                .attribute
                .or_else(|| self.attributes.get(&now).cloned());
            // What an impl was made from: its type.
            home.attribute = home.attribute.or_else(|| {
                self.of_type
                    .get(&now)
                    .and_then(|ty| self.attributes.get(ty).cloned())
            });
        }
        let mut todo = vec![now];
        let mut seen = HashSet::new();
        while let Some(module) = todo.pop() {
            let Some(own) = self.modules.get(&module) else {
                continue;
            };
            if !seen.insert(module) {
                continue;
            }
            if home.module.is_empty() {
                home.module = own.path.clone();
                home.own = Some(module);
            }
            if home.file.is_none() && self.files.contains_key(&module) {
                home.file = Some(module);
            }
            if own.above.is_empty() {
                home.roots.insert(module);
            }
            home.is_test |= own.cfgs.iter().any(|cfg| cfg == "test");
            home.attribute = home
                .attribute
                .or_else(|| self.attributes.get(&module).cloned());
            todo.extend(&own.above);
        }
        home
    }

    /// The text of an item, and where it starts in its file.
    fn text_of(&self, item: Id, span: &Option<Range<usize>>, home: &Home) -> Option<(&str, usize)> {
        match span {
            Some(span) => {
                let file = &self.files[&home.file?];
                file.text.get(span.clone()).map(|text| (text, span.start))
            }
            None => {
                let made = self.made.get(&item)?;
                made.text.as_deref().map(|text| (text, made.at))
            }
        }
    }

    fn known(&self, rows: &Rows) -> Result<Items, XtaskError> {
        // On in the build, or not known, though the package was read without it.
        let script = "?[name] := *crate_feature{owner_id, name, is_on: true @ 'NOW'}
            ?[name] := *crate_feature{owner_id, name, in_build @ 'NOW'}, in_build != false";
        let features = rows.of(script)?;
        let headers = self.impls.iter().filter_map(|(item, own)| {
            let home = self.home(self.around[item]);
            let (text, _) = self.text_of(*item, &own.span, &home)?;
            Some((*item, source::header(text)?))
        });
        let owners = self.owners.iter().enumerate();
        Ok(Items {
            features: features.iter().map(|row| text(&row[0])).collect(),
            headers: headers.collect(),
            owners: owners.map(|(number, owner)| (owner.id, number)).collect(),
        })
    }

    /// Whether its code is looked at. Not that of a foreign function or a method of a trait without a default. A method that a
    /// derive of `std` made has no written body: it is read when its code is in the graph, which only is so when rustc's own
    /// text is known (`DerivedCode::Known`). One of `Debug`, of another compiler, or of a package has no tree, and stays a gap.
    fn is_read(&self, owner: &Owner, tree: Option<&Tree>) -> bool {
        match (owner.has_code, self.is_derived(owner)) {
            (true, _) => true,
            (false, true) => tree.is_some(),
            (false, false) => false,
        }
    }

    fn is_derived(&self, owner: &Owner) -> bool {
        self.made.get(&owner.id).is_some_and(|made| made.is_derive)
    }

    /// `core = { package = "other" }`, or `extern crate other as core`. The graph takes such a path for one of the standard library.
    fn find_not_std(&mut self, rows: &Rows) -> Result<(), XtaskError> {
        let mut found = Vec::new();
        for row in rows.of("?[ns, name] := *dependency{owner_id: ns, name @ 'NOW'}")? {
            found.push((id(&row[0])?, text(&row[1])));
        }
        let script = "?[id, above, name, path] := *import{id, module_id: above, visible_name: name, source_path: path,
            import_kind: 'ExternCrate' @ 'NOW'}";
        for row in rows.of(script)? {
            let (name, path) = (text(&row[2]), texts(&row[3]));
            if path
                .iter()
                .any(|part| STANDARD_LIBRARY.contains(&&part[..]))
            {
                continue;
            }
            let home = self.home(id(&row[1])?);
            let file = home
                .file
                .ok_or_else(|| failed(&name, "an `extern crate` without a file"))?;
            found.push((self.files[&file].package, name));
        }
        for (package, name) in found {
            if STANDARD_LIBRARY.contains(&&name[..])
                && let Some(package) = self.packages.get_mut(&package)
            {
                package.not_std = Some(name);
            }
        }
        Ok(())
    }

    fn ends<'l>(
        &self,
        db: &Database,
        lines: &[&'l str],
        known: &Items,
    ) -> Result<Ends<'l>, XtaskError> {
        let package = |home: &Home| {
            let file = &self.files[&home.file?];
            self.packages.get(&file.package)
        };
        let owners = self.owners.iter().map(|owner| {
            let home = self.home(owner.id);
            (
                owner.id,
                self.path_of(owner.parent, &owner.name, known, &home, package(&home)),
            )
        });
        let owners: Vec<_> = owners.collect();
        Ends::of(db, lines, &owners, |module| {
            let home = self.home(module);
            path_from(&home, package(&home))
        })
    }

    /// The owner, then its closures.
    fn draft(&self, owner: &Owner, known: &Items, trees: &Trees, list: &List) -> Vec<Draft> {
        let outside = trees
            .outside
            .get()
            .expect("the rows were read before a body is");
        let tree = trees.by_owner.get(&owner.id);
        let mut draft = Draft::default();
        if let Some(line) = list.listed.line_of(&owner.id) {
            draft.steps.push((To::Outside(line.to_string()), 0, true));
        }
        let home = self.home(owner.id);
        let made = self.made.get(&owner.id);
        if made.is_some_and(|made| made.from_script) {
            draft
                .gaps
                .push((Reason::BuildScript, owner.name.clone(), 0));
        }
        // Also for code that is not read: the gap has to be there on the day that it is.
        if let Some(attribute) = &home.attribute {
            draft
                .gaps
                .push((Reason::AttributeMacro, attribute.clone(), 0));
        }
        if !self.is_read(owner, tree) {
            let reason = if self.is_derived(owner) {
                Reason::Derived
            } else {
                Reason::Foreign
            };
            draft.gaps.push((reason, owner.name.clone(), 0));
            return vec![draft];
        }
        let empty = Body::default();
        let body = self.bodies.get(&owner.id).unwrap_or_else(|| {
            // Each item with code has a row.
            let gap = (Reason::Unread, owner.name.clone(), 0);
            draft.gaps.push(gap);
            &empty
        });
        let text = self.text_of(owner.id, &owner.span, &home);
        let code = text.as_ref().map(|(text, _)| parse(owner, text));
        let mut numbers = Vec::new();
        let written = match (code, tree) {
            (Some(Ok(code)), Some(tree)) => {
                // A macro can have made or changed the whole item.
                if owner.span.is_some() && home.attribute.is_none() {
                    let signature = code.signature();
                    let is_async = signature.is_some_and(|own| own.asyncness.is_some());
                    numbers = closures::numbers(tree, is_async);
                }
                let is_main = owner.name == "main" && home.module.len() == 1;
                if is_main && code.signature().is_some_and(source::has_result) {
                    draft
                        .gaps
                        .push((Reason::TraitItem, "Termination::report".to_string(), 0));
                }
                let is_unsafe = code.signature().is_some_and(|own| own.unsafety.is_some());
                let text = text.as_ref().map_or("", |(text, _)| &text[..]);
                tree::read(
                    tree,
                    is_unsafe,
                    self.is_derived(owner),
                    &known.features,
                    text,
                    outside,
                )
            }
            _ => {
                draft.gaps.push((Reason::Unread, owner.name.clone(), 0));
                Written::default()
            }
        };
        Joining {
            graph: self,
            known,
            owner,
            home: &home,
            body,
            written: &written,
            numbers,
            list,
            tree,
            of_traits: &trees.of_traits,
            drafts: vec![draft],
        }
        .join()
    }

    fn pieces(&self, known: &Items, drafts: Vec<Vec<Draft>>, c_names: Arc<CNames>) -> Facts {
        // The owners come first, in their order, so that a link finds its number.
        let mut extra = self.owners.len();
        let mut facts = Facts {
            pieces: Vec::new(),
            c_names,
            switched_off: 0,
            list_notes: Vec::new(),
        };
        let mut closures = Vec::new();
        for (owner, drafts) in self.owners.iter().zip(drafts) {
            let home = self.home(owner.id);
            let file = home.file.map(|file| &self.files[&file]);
            let package = file.map(|file| &self.packages[&file.package]);
            let start = match (&owner.span, self.made.get(&owner.id)) {
                (Some(span), _) => span.start,
                (None, Some(made)) => made.at,
                (None, None) => 0,
            };
            let is_made = owner.span.is_none();
            let line = |at: usize| {
                let at = if is_made { start } else { start + at };
                file.map_or(0, |file| file.line(at))
            };
            let first = extra;
            extra += drafts.len() - 1;
            let path = self.path_of(owner.parent, &owner.name, known, &home, package);
            let is_test = home.is_test
                || self.tests.contains(&owner.id)
                || owner.cfgs.iter().any(|cfg| cfg == "test")
                || file.zip(package).is_some_and(|(file, package)| {
                    let own = Path::new(&file.path).strip_prefix(&package.root);
                    own.is_ok_and(|own| own.starts_with("tests") || own.starts_with("benches"))
                });
            let not_std = package.and_then(|package| package.not_std.as_ref());
            for (number, mut draft) in drafts.into_iter().enumerate() {
                if let Some(name) = not_std {
                    let name = format!("`{name}` is another package here");
                    draft.gaps.push((Reason::NameUnknown, name, draft.start));
                }
                let steps = draft.steps.into_iter().map(|(to, at, is_sure)| Step {
                    line: line(at),
                    is_sure,
                    to: match to {
                        To::Item(id) => Target::Piece(PieceId(known.owners[&id] as u32)),
                        To::Closure(number) => Target::Piece(PieceId((first + number) as u32)),
                        To::Outside(path) => Target::Outside(path),
                    },
                });
                let gaps = draft.gaps.into_iter();
                let gaps = gaps.map(|(reason, name, at)| Gap {
                    reason,
                    name,
                    line: line(at),
                });
                // Each kind once, at the first place where it is written.
                let mut seen = 0;
                let refusals: Vec<_> = draft
                    .refusals
                    .into_iter()
                    .filter(|(kind, ..)| {
                        let first = seen & kind.bit() == 0;
                        seen |= kind.bit();
                        first
                    })
                    .map(|(kind, name, at)| Refusal {
                        kind,
                        name,
                        line: line(at),
                    })
                    .collect();
                let piece = Piece {
                    kind: match (number, owner.table) {
                        (1.., _) => PieceKind::Closure,
                        _ if self.is_derived(owner) => PieceKind::Derived,
                        _ if !owner.has_code => PieceKind::Foreign,
                        (_, Table::Function) => PieceKind::Function,
                        (_, Table::Method) => PieceKind::Method,
                        (_, Table::Macro) => PieceKind::ProcMacro,
                        _ => PieceKind::Value,
                    },
                    package: package.map_or_else(String::new, |package| package.name.clone()),
                    path: if number == 0 {
                        path.clone()
                    } else {
                        format!("{path}::{{closure}}")
                    },
                    file: match (file, package) {
                        (Some(file), Some(package)) => short(&file.path, &package.root),
                        _ => String::new(),
                    },
                    line: line(draft.start),
                    is_test,
                    closure: draft.closure,
                    can_panic: draft.can_panic,
                    refusals,
                    runs: Answer::new(steps.collect(), gaps.collect()),
                };
                if number == 0 {
                    facts.pieces.push(piece)
                } else {
                    closures.push(piece)
                }
            }
        }
        facts.pieces.append(&mut closures);
        facts
    }

    fn path_of(
        &self,
        parent: Id,
        name: &str,
        known: &Items,
        home: &Home,
        package: Option<&Package>,
    ) -> String {
        // As rustc names them: what stands in code by that code, and the items of an impl by its type, also if that stands
        // elsewhere.
        let code = match self.impls.contains_key(&parent) {
            true => {
                let of = self.of_type.get(&parent);
                of.and_then(|of| self.in_code.get(of)).copied()
            }
            false => home.code,
        };
        let code = code.and_then(|code| known.owners.get(&code));
        let module = match code.map(|number| &self.owners[*number]) {
            Some(of) => {
                let around = self.home(of.id);
                self.path_of(of.parent, &of.name, known, &around, package)
            }
            None => path_from(home, package),
        };
        if let Some(of) = self.traits.get(&parent) {
            return format!("{module}::{of}::{name}");
        }
        match known.headers.get(&parent) {
            Some(header) => path_in_impl(&module, header, name),
            None if self.impls.contains_key(&parent) => format!("{module}::?::{name}"),
            None => format!("{module}::{name}"),
        }
    }

    /// Adds what is known to exist and is not in the graph.
    fn unread(&self, rows: &Rows, known: &Items, facts: &mut Facts) -> Result<(), XtaskError> {
        let mut add_at = |package: Id,
                          file: &File,
                          at: usize,
                          kind,
                          reason,
                          name: String,
                          is_test,
                          path: Option<String>| {
            let own = &self.packages[&package];
            let gap = Gap {
                reason,
                name: name.clone(),
                line: file.line(at),
            };
            facts.pieces.push(Piece {
                kind,
                package: own.name.clone(),
                path: path.unwrap_or_else(|| format!("{}::{name}", own.name)),
                file: short(&file.path, &own.root),
                line: file.line(at),
                is_test,
                closure: None,
                can_panic: false,
                refusals: Vec::new(),
                runs: Answer::new(Vec::new(), vec![gap]),
            });
        };
        for row in rows.of("?[of, index, text, cause, span] := *unread_item{owner_id: of, index, text, cause, span @ 'NOW'}")? {
            let of = id(&row[0])?;
            let home = self.home(of);
            let Some(file) = home.file.map(|file| &self.files[&file]) else { continue };
            let at = range(&row[4]).map_or(0, |span| span.start);
            let (cause, text) = (text(&row[3]), text(&row[2]));
            let name = format!("({cause}) {}", text.chars().take(40).collect::<String>());
            let mut add = |path| add_at(file.package, file, at, PieceKind::Function, Reason::Unread, name.clone(), home.is_test, path);
            // One that only the build script brings is known by name, and so are the functions in it.
            let functions = if cause == "Script" { source::functions_of_item(&text) } else { Vec::new() };
            if functions.is_empty() {
                add(None);
            }
            let package = self.packages.get(&file.package);
            for function in functions {
                let source::InItem { name, inner, of_impl } = function;
                let module = || [&[path_from(&home, package)], &inner[..]].concat().join("::");
                add(Some(match of_impl {
                    Some(header) => path_in_impl(&module(), &header, &name),
                    None if inner.is_empty() => self.path_of(of, &name, known, &home, package),
                    None => format!("{}::{name}", module()),
                }));
            }
        }
        let mut add = |package, file: &File, at, kind, reason, name, is_test| {
            add_at(package, file, at, kind, reason, name, is_test, None)
        };
        for row in rows.of(
            "?[id, above, path, span] := *macro_call{id, owner_id: above, path, span, place: 'Items', outcome: 'Gap' @ 'NOW'}",
        )? {
            let home = self.home(id(&row[1])?);
            let Some(file) = home.file.map(|file| &self.files[&file]) else { continue };
            let at = range(&row[3]).map_or(0, |span| span.start);
            add(file.package, file, at, PieceKind::ItemMacro, Reason::ItemMacro, format!("{}!", text(&row[2])), home.is_test);
        }
        let mut stored: HashMap<Id, HashSet<usize>> = HashMap::new();
        for owner in &self.owners {
            if let (Some(span), Some(file)) = (&owner.span, self.home(owner.id).file) {
                stored.entry(file).or_default().insert(span.start);
            }
        }
        // What calls have made or passed on stands inside them, which is not looked at here.
        let files: Vec<_> = self.files.values().collect();
        let found = in_threads(files, |file| Ok(source::functions(&file.text)))?;
        let mut off = 0;
        for ((of, file), found) in self.files.iter().zip(found) {
            let known = stored.remove(of).unwrap_or_default();
            match found {
                Ok(all) => {
                    for one in all.into_iter().filter(|one| !known.contains(&one.start)) {
                        match one.has_cfg {
                            true => off += 1,
                            false => add(
                                file.package,
                                file,
                                one.start,
                                PieceKind::Function,
                                Reason::NotInGraph,
                                one.name,
                                false,
                            ),
                        }
                    }
                }
                Err(error) => {
                    add(
                        file.package,
                        file,
                        0,
                        PieceKind::Function,
                        Reason::Unread,
                        format!("a file: {error}"),
                        false,
                    );
                }
            }
        }
        let scripts = rows.of(
            "?[ns, id] := *build_script{id @ 'NOW'}, *crate_context{id, namespace: ns @ 'NOW'}",
        )?;
        let scripts = scripts
            .iter()
            .map(|row| id(&row[0]))
            .collect::<Result<HashSet<_>, _>>()?;
        for (of, package) in &self.packages {
            let path = Path::new(&package.root).join("build.rs");
            if path.exists() || scripts.contains(of) {
                let file = File {
                    path: path.display().to_string(),
                    package: *of,
                    text: String::new(),
                    lines: vec![0],
                };
                add(
                    *of,
                    &file,
                    0,
                    PieceKind::BuildScript,
                    Reason::BuildScript,
                    "build.rs".into(),
                    false,
                );
            }
        }
        facts.switched_off = off;
        Ok(())
    }

    /// What the text refuses outside of code ([`unsafety::read`]): the words `unsafe` and `extern` on items, and the attributes. In
    /// code the tree said it (`tree.rs`). Each belongs to the piece of the item it is on or in, the innermost around it; an item without
    /// code gets a piece of its own. What `build.rs` refuses belongs to the piece of the script, and what a macro wrote on an item it
    /// made is read from the table `attribute`, since it is in no file.
    fn refused(&self, rows: &Rows, known: &Items, facts: &mut Facts) -> Result<(), XtaskError> {
        let add = |piece: &mut Piece, kind: Unsafe, name: String, line: usize| {
            let is_new = !piece.refusals.iter().any(|one| one.kind == kind);
            if is_new {
                piece.refusals.push(Refusal { kind, name, line });
            }
        };
        // The owners of each file, by the start of their span.
        let mut around: HashMap<Id, Vec<(usize, usize, usize)>> = HashMap::new();
        for (number, owner) in self.owners.iter().enumerate() {
            if let (Some(span), home) = (&owner.span, self.home(owner.id))
                && let Some(file) = home.file
            {
                around
                    .entry(file)
                    .or_default()
                    .push((span.start, span.end, number));
            }
        }
        for spans in around.values_mut() {
            spans.sort_unstable();
        }
        let line_of = |text: &str, at: usize| text[..at].matches('\n').count() + 1;
        for (of, file) in &self.files {
            let package = &self.packages[&file.package];
            // A file that cannot be read has a gap from `unread`.
            let Ok(found) = unsafety::read(&file.text) else {
                continue;
            };
            let own = Path::new(&file.path).strip_prefix(&package.root);
            let is_test =
                own.is_ok_and(|own| own.starts_with("tests") || own.starts_with("benches"));
            let spans = around.get(of).map(Vec::as_slice).unwrap_or_default();
            for one in found {
                let inner = spans
                    .iter()
                    .filter(|(start, end, _)| *start <= one.at && one.at < *end)
                    .max_by_key(|(start, _, _)| *start)
                    .map(|(.., number)| number);
                let line = file.line(one.at);
                match inner {
                    Some(number) => add(&mut facts.pieces[*number], one.kind, one.name, line),
                    // A macro in the place of an item has a piece of its own: the refusal belongs to it.
                    None if facts.pieces.iter().any(|piece| {
                        piece.kind == PieceKind::ItemMacro
                            && piece.file == short(&file.path, &package.root)
                            && piece.line == line
                    }) =>
                    {
                        let piece = facts
                            .pieces
                            .iter_mut()
                            .find(|piece| {
                                piece.kind == PieceKind::ItemMacro
                                    && piece.file == short(&file.path, &package.root)
                                    && piece.line == line
                            })
                            .expect("it is there");
                        add(piece, one.kind, one.name, line);
                    }
                    None => {
                        // `<Type as Trait>` has the module before the type, as `path_in_impl` writes it.
                        // An attribute of the file itself names the package alone.
                        let mut path = package.name.clone();
                        if let Some((last, above)) = one.path.split_last() {
                            for part in above {
                                path.push_str("::");
                                path.push_str(part);
                            }
                            match last.strip_prefix('<') {
                                Some(rest) => path = format!("<{path}::{rest}"),
                                None => {
                                    path.push_str("::");
                                    path.push_str(last);
                                }
                            }
                        }
                        facts.pieces.push(Piece {
                            kind: PieceKind::Item,
                            package: package.name.clone(),
                            path,
                            file: short(&file.path, &package.root),
                            line,
                            is_test,
                            closure: None,
                            can_panic: false,
                            refusals: vec![Refusal {
                                kind: one.kind,
                                name: one.name,
                                line,
                            }],
                            runs: Answer::new(Vec::new(), Vec::new()),
                        });
                    }
                }
            }
        }
        for piece in facts
            .pieces
            .iter_mut()
            .filter(|piece| piece.kind == PieceKind::BuildScript)
        {
            let Some(package) = self.packages.values().find(|own| own.name == piece.package) else {
                continue;
            };
            let Ok(text) = std::fs::read_to_string(Path::new(&package.root).join("build.rs"))
            else {
                continue;
            };
            let Ok(found) = unsafety::read_code(&text) else {
                continue;
            };
            for one in found {
                add(piece, one.kind, one.name, line_of(&text, one.at));
            }
        }
        // What a macro made has no file. What a derive of the standard library made is its code, which is trusted.
        let made: HashSet<Id> = self
            .owners
            .iter()
            .filter(|owner| owner.span.is_none())
            .map(|owner| owner.id)
            .collect();
        for row in rows
            .of("?[of, name, args, value] := *attribute{owner_id: of, name, args, value @ 'NOW'}")?
        {
            let (of, name, args) = (id(&row[0])?, text(&row[1]), texts(&row[2]));
            let is_made = self.made.contains_key(&of) || made.contains(&of);
            let is_derived = self.made.get(&of).is_some_and(|one| one.is_derive);
            if !is_made || is_derived {
                continue;
            }
            let refused = unsafety::from_row(&name, &args);
            if refused.is_empty() {
                continue;
            }
            let home = self.home(of);
            match known.owners.get(&of) {
                Some(number) => {
                    let line = facts.pieces[*number].line;
                    for (kind, name) in refused {
                        add(&mut facts.pieces[*number], kind, name, line);
                    }
                }
                None => {
                    let package = home
                        .file
                        .and_then(|of| self.packages.get(&self.files[&of].package));
                    let file = home.file.map_or(String::new(), |file| {
                        short(
                            &self.files[&file].path,
                            &self.packages[&self.files[&file].package].root,
                        )
                    });
                    let line = self.made.get(&of).map_or(0, |made| {
                        home.file
                            .map_or(line_of("", made.at), |file| self.files[&file].line(made.at))
                    });
                    for (kind, written) in refused {
                        facts.pieces.push(Piece {
                            kind: PieceKind::Item,
                            package: package.map_or_else(String::new, |own| own.name.clone()),
                            path: format!("{}::#[{name}]", path_from(&home, package)),
                            file: file.clone(),
                            line,
                            is_test: home.is_test,
                            closure: None,
                            can_panic: false,
                            refusals: vec![Refusal {
                                kind,
                                name: written,
                                line,
                            }],
                            runs: Answer::new(Vec::new(), Vec::new()),
                        });
                    }
                }
            }
        }
        Ok(())
    }
}

/// The path of a module, with the name of its package.
fn path_in_impl(module: &str, header: &Header, name: &str) -> String {
    let ty = &header.ty;
    match &header.of_trait {
        Some(of) => format!("<{module}::{ty} as {of}>::{name}"),
        None => format!("{module}::{ty}::{name}"),
    }
}

fn path_from(home: &Home, package: Option<&Package>) -> String {
    let mut module = home.module.clone();
    if let (Some(first), Some(package)) = (module.first_mut(), package) {
        first.clone_from(&package.name);
    }
    module.join("::")
}

/// From the name of the package's folder on.
fn short(file: &str, root: &str) -> String {
    let above = Path::new(root).parent().unwrap_or(Path::new(root));
    let own = Path::new(file)
        .strip_prefix(above)
        .unwrap_or(Path::new(file));
    own.display().to_string()
}

fn parse(owner: &Owner, text: &str) -> syn::Result<Code> {
    match owner.table {
        Table::Function | Table::Macro => Code::function(text),
        Table::Method => Code::method(text),
        Table::Const | Table::AssocConst | Table::Static => Code::value(text),
    }
}

fn owners(rows: &Rows) -> Result<Vec<Owner>, XtaskError> {
    let mut owners = Vec::new();
    for (table, script) in [
        (
            Table::Function,
            "?[id, name, above, span, v, vp, cfgs, code] := *function{id, name, module_id: above, span, vis_kind: v, vis_path: vp, cfgs, body: b @ 'NOW'}, code = !is_null(b)",
        ),
        (
            Table::Method,
            "?[id, name, above, span, v, vp, cfgs, code] := *method{id, name, owner_id: above, span, vis_kind: v, vis_path: vp, cfgs, body: b @ 'NOW'}, code = !is_null(b)",
        ),
        (
            Table::Const,
            "?[id, name, above, span, v, vp, cfgs, code] := *const{id, name, module_id: above, span, vis_kind: v, vis_path: vp, cfgs, value: b @ 'NOW'}, code = !is_null(b)",
        ),
        (
            Table::AssocConst,
            "?[id, name, above, span, v, vp, cfgs, code] := *assoc_const{id, name, owner_id: above, span, vis_kind: v, vis_path: vp, cfgs, value: b @ 'NOW'}, code = !is_null(b)",
        ),
        (
            Table::Static,
            "?[id, name, above, span, v, vp, cfgs, code] := *static{id, name, module_id: above, span, vis_kind: v, vis_path: vp, cfgs, value: b @ 'NOW'}, code = !is_null(b)",
        ),
        (
            Table::Macro,
            "?[id, name, above, span, v, vp, cfgs, code] := *macro{id, name, module_id: above, span, vis_kind: v, vis_path: vp, cfgs, proc_kind: k @ 'NOW'}, !is_null(k), code = true",
        ),
    ] {
        for row in rows.of(script)? {
            owners.push(Owner {
                id: id(&row[0])?,
                table,
                name: text(&row[1]),
                parent: id(&row[2])?,
                span: range(&row[3]),
                sight: sight(&row[4], &row[5]),
                cfgs: texts(&row[6]),
                has_code: row[7] == DataValue::Bool(true),
            });
        }
    }
    owners.sort_by_key(|owner| owner.id);
    Ok(owners)
}

fn made(rows: &Rows) -> Result<HashMap<Id, Made>, XtaskError> {
    struct Call {
        place: String,
        outer: Option<Id>,
        span: Option<Range<usize>>,
        text: String,
        included: String,
    }
    let mut calls = HashMap::new();
    for row in rows.of(
        "?[id, place, outer, span, text, inc] := *macro_call{id, place, outer_id: outer, span, made_text: text, included_path: inc @ 'NOW'}",
    )? {
        let call = Call {
            place: text(&row[1]),
            outer: some_id(&row[2])?,
            span: range(&row[3]),
            text: text(&row[4]),
            included: text(&row[5]),
        };
        calls.insert(id(&row[0])?, call);
    }
    let mut made = HashMap::new();
    for row in rows.of("?[item, call, span] := *item_of_call{item_id: item, call_id: call, made_span: span @ 'NOW'}")? {
        let call = id(&row[1])?;
        let own = &calls[&call];
        let (mut outer, mut from_script) = (own, false);
        for _ in 0..calls.len() {
            from_script |= outer.included.contains("/target/") && outer.included.contains("/out/");
            match outer.outer {
                Some(next) if outer.span.is_none() => outer = &calls[&next],
                _ => break,
            }
        }
        made.insert(
            id(&row[0])?,
            Made {
                text: range(&row[2]).and_then(|span| own.text.get(span)).map(str::to_string),
                is_derive: own.place == "Derive",
                from_script,
                at: outer.span.as_ref().map_or(0, |span| span.start),
            },
        );
    }
    Ok(made)
}

fn bodies(rows: &Rows) -> Result<HashMap<Id, Body>, XtaskError> {
    let mut kinds = HashMap::new();
    for (table, kind) in TARGET_TABLES {
        for row in rows.of(&format!("?[id] := *{table}{{id @ 'NOW'}}"))? {
            kinds.insert(id(&row[0])?, kind);
        }
    }
    let all = uses_of_all(rows.0).map_err(|e| failed("the code in the database", e))?;
    let bodies = all.into_iter().map(|(owner, answer)| {
        let (uses, gaps) = match answer {
            Answer::All(uses) => (uses, Vec::new()),
            Answer::AtLeast(more) => {
                let gaps = more.gaps().to_vec();
                (more.found, gaps)
            }
        };
        let mut own = Body::default();
        let mut outside: BTreeMap<_, Vec<End>> = BTreeMap::new();
        let mut add_end = |kind: UseKind, bytes: Range<usize>, end| {
            let ends = outside.entry((bytes.start, bytes.end, kind)).or_default();
            ends.push(end);
        };
        // A type that is named runs nothing by that.
        let is_silent = |kind| matches!(kind, UseKind::Type | UseKind::Impl);
        for one in uses.into_iter().filter(|one| !is_silent(one.kind)) {
            for bytes in one.places {
                match &one.target {
                    Named::Item(target) => {
                        let target = *target.as_bytes();
                        let kind = kinds.get(&target);
                        own.links.push(Link {
                            bytes,
                            kind: one.kind,
                            target,
                            // A value can be moved away before.
                            is_sure: one.how == Meant::One && one.kind != UseKind::Drop,
                            target_kind: kind
                                .ok_or_else(|| failed("a name in code", "it leads to no item"))?,
                        });
                    }
                    Named::Std(path) => add_end(
                        one.kind,
                        bytes,
                        End {
                            path: path.clone(),
                            is_sure: one.how != Meant::OneOf && one.kind != UseKind::Drop,
                            is_any_impl: one.how == Meant::AnyImpl,
                            is_quiet: one.how == Meant::Quiet,
                            cause: None,
                        },
                    ),
                }
            }
        }
        for gap in gaps {
            if gap.kind.is_some_and(is_silent) {
                continue;
            }
            let places = match gap.places.is_empty() {
                true => vec![0..0],
                false => gap.places,
            };
            for bytes in places {
                match (&gap.cause, gap.kind) {
                    (Cause::Inside(cause, _), kind) => own.missing.push(Missing {
                        bytes,
                        kind,
                        cause: *cause,
                        path: gap.path.clone(),
                    }),
                    (cause, Some(kind)) => add_end(
                        kind,
                        bytes,
                        End {
                            path: gap.path.split("::").map(str::to_string).collect(),
                            is_sure: false,
                            is_any_impl: false,
                            is_quiet: false,
                            cause: Some(cause.clone()),
                        },
                    ),
                    (_, None) => {
                        return Err(failed("the code in the database", "a gap without a name"));
                    }
                }
            }
        }
        let outside = outside
            .into_iter()
            .map(|((start, end, kind), ends)| Outside {
                bytes: start..end,
                kind,
                ends,
            });
        own.outside = outside.collect();
        Ok((*owner.as_bytes(), own))
    });
    bodies.collect()
}

/// `Some(..)`, `Ordering::Less` and `usize::MAX` run nothing. In `std`, no function has a name with a capital letter.
fn is_constructor(path: &[String]) -> bool {
    is_std(path)
        && path
            .last()
            .is_some_and(|name| name.starts_with(char::is_uppercase))
}

fn is_std(path: &[String]) -> bool {
    STANDARD_LIBRARY.contains(&path[0].as_str())
}

const STD_TRAITS: &[&str] = &[
    "Add",
    "AddAssign",
    "AsMut",
    "AsRef",
    "BitAnd",
    "BitOr",
    "BitXor",
    "Borrow",
    "BorrowMut",
    "BufRead",
    "BuildHasher",
    "Clone",
    "Debug",
    "Default",
    "Deref",
    "DerefMut",
    "Display",
    "Div",
    "DoubleEndedIterator",
    "Drop",
    "Error",
    "ExactSizeIterator",
    "Extend",
    "Fn",
    "FnMut",
    "FnOnce",
    "From",
    "FromIterator",
    "FromStr",
    "Future",
    "Hash",
    "Hasher",
    "Index",
    "IndexMut",
    "Into",
    "IntoFuture",
    "IntoIterator",
    "Iterator",
    "Mul",
    "Neg",
    "Not",
    "Ord",
    "PartialEq",
    "PartialOrd",
    "Product",
    "Read",
    "Rem",
    "Seek",
    "Shl",
    "Shr",
    "Sub",
    "Sum",
    "Termination",
    "ToOwned",
    "ToSocketAddrs",
    "ToString",
    "TryFrom",
    "TryInto",
    "Wake",
    "Write",
];

/// Items of these traits that `Type::name` can mean for a type of `std`, with an impl of ours.
const STD_ITEMS: &[&str] = &[
    "add",
    "as_mut",
    "as_ref",
    "borrow",
    "borrow_mut",
    "clone",
    "clone_from",
    "cmp",
    "default",
    "deref",
    "deref_mut",
    "drop",
    "eq",
    "extend",
    "fmt",
    "from",
    "from_iter",
    "from_str",
    "hash",
    "index",
    "index_mut",
    "into",
    "into_future",
    "into_iter",
    "ne",
    "next",
    "partial_cmp",
    "poll",
    "product",
    "sum",
    "to_owned",
    "to_string",
    "try_from",
    "try_into",
];

struct List<'f> {
    forbidden: &'f Forbidden,
    listed: Listed,
}

/// Puts the graph and the text of one body together.
struct Joining<'g> {
    graph: &'g Graph,
    known: &'g Items,
    owner: &'g Owner,
    home: &'g Home,
    body: &'g Body,
    written: &'g Written,
    /// Of its closures, or empty.
    numbers: Vec<Number>,
    list: &'g List<'g>,
    tree: Option<&'g Tree>,
    of_traits: &'g HashMap<Id, OfTrait>,
    /// The owner, then its closures.
    drafts: Vec<Draft>,
}

impl Joining<'_> {
    fn join(mut self) -> Vec<Draft> {
        for (at, closure) in self.written.closures.iter().enumerate() {
            let number = self.numbers.get(at).cloned();
            self.drafts.push(Draft {
                start: closure.bytes.start,
                closure: Some(number.unwrap_or_else(Number::any)),
                ..Draft::default()
            });
            let around = closure.around.map_or(0, |number| number + 1);
            let number = self.drafts.len() - 2;
            self.drafts[around]
                .steps
                .push((To::Closure(number), closure.bytes.start, true));
        }
        let mut used_links = HashSet::new();
        let mut used_outside = HashSet::new();
        let mut used_missing = HashSet::new();
        let mut seen_macros = HashSet::new();
        let mut names_items = false;
        for found in &self.written.found {
            let draft = found.closure.map_or(0, |number| number + 1);
            let at = found.bytes.start;
            match &found.seen {
                Seen::Refused(kind, name) => {
                    self.drafts[draft].refusals.push((*kind, name.clone(), at));
                }
                Seen::Gap(reason, name) => {
                    if *reason == Reason::CodeMacro {
                        seen_macros.insert(name.strip_suffix(BEHIND_USE).unwrap_or(name));
                    }
                    if *reason == Reason::FunctionValue {
                        used_missing.extend(self.body.of_value(name));
                    }
                    // The compiler runs it, and cannot reach anything outside. What a value of it can run later is asked
                    // where it is called.
                    if !found.is_const || *reason != Reason::FunctionValue {
                        self.drafts[draft].gaps.push((*reason, name.clone(), at));
                    }
                }
                Seen::Closure { name, number } => {
                    used_missing.extend(self.body.of_value(name));
                    if !found.is_const {
                        let step = (To::Closure(*number), at, true);
                        self.drafts[draft].steps.push(step);
                    }
                }
                Seen::Panic => self.drafts[draft].can_panic |= !found.is_const,
                Seen::GlobImport(path) => {
                    let first = path.split("::").next().unwrap_or_default();
                    if !matches!(first, "crate" | "self" | "super" | "Self")
                        && !self.body.links.is_empty()
                    {
                        self.drafts[draft].gaps.push((
                            Reason::DoubtfulLink,
                            format!("{path}*"),
                            at,
                        ));
                    }
                }
                Seen::Path { name, is_call } => {
                    names_items = true;
                    let runs = !(found.is_const && *is_call);
                    let mut is_known = false;
                    let links = self.body.links.iter().enumerate();
                    let is_it = |kind, bytes: &Range<usize>| bytes.start == at && !is_by_type(kind);
                    for (number, link) in links.filter(|(_, one)| is_it(one.kind, &one.bytes)) {
                        is_known = true;
                        used_links.insert(number);
                        if runs {
                            self.link(link, name, draft);
                        }
                    }
                    let outside = self.body.outside.iter().enumerate();
                    for (number, one) in outside.filter(|(_, one)| is_it(one.kind, &one.bytes)) {
                        used_outside.insert(number);
                        if runs {
                            self.outside(one, draft);
                        }
                        is_known = true;
                    }
                    let missing = self.body.missing.iter().enumerate();
                    for (number, one) in missing.filter(|(_, one)| {
                        one.bytes.start == at && one.cause != GapCause::OfValue && is_name(one)
                    }) {
                        is_known = true;
                        used_missing.insert(number);
                        if runs {
                            self.missing(one, draft);
                        }
                    }
                    if !is_known && runs {
                        self.drafts[draft]
                            .gaps
                            .push((Reason::NotInGraph, name.clone(), at));
                    }
                }
            }
        }

        // `x.name()` in the value of a const.
        let is_settled = |kind: UseKind, bytes: &Range<usize>| {
            is_by_type(kind) && self.written.consts.contains(bytes)
        };

        // What only the graph has. The reader has left it out, or does not see it as a name.
        for (number, link) in self.body.links.iter().enumerate() {
            if !used_links.contains(&number)
                && !is_settled(link.kind, &link.bytes)
                && !matches!(link.kind, UseKind::Pattern | UseKind::Literal)
            {
                for draft in self.closures_at(&link.bytes) {
                    self.link(link, "", draft);
                }
            }
        }
        for (number, one) in self.body.outside.iter().enumerate() {
            if !used_outside.contains(&number) && !is_settled(one.kind, &one.bytes) {
                for draft in self.closures_at(&one.bytes) {
                    self.outside(one, draft);
                }
            }
        }
        for (number, one) in self.body.missing.iter().enumerate() {
            let is_told = match one.kind {
                Some(UseKind::MacroCall) => seen_macros.contains(&&one.path[..]),
                _ => used_missing.contains(&number),
            };
            let is_settled = one.kind.is_some_and(|kind| is_settled(kind, &one.bytes));
            if !is_told && !is_settled {
                for draft in self.closures_at(&one.bytes) {
                    self.missing(one, draft);
                }
            }
        }
        if self.home.roots.len() > 1 && names_items {
            self.drafts[0]
                .gaps
                .push((Reason::SharedFile, self.owner.name.clone(), 0));
        }
        self.drafts
    }

    /// The innermost ones, which are several if a macro has made them.
    fn closures_at(&self, bytes: &Range<usize>) -> Vec<usize> {
        let closures = self.written.closures.iter().enumerate();
        let around = closures
            .filter(|(_, one)| one.bytes.start <= bytes.start && bytes.end <= one.bytes.end);
        let inner = around.min_set_by_key(|(_, one)| one.bytes.len());
        match inner.is_empty() {
            true => vec![0],
            false => inner.iter().map(|(number, _)| number + 1).collect(),
        }
    }

    fn link(&mut self, link: &Link, name: &str, draft: usize) {
        let at = link.bytes.start;
        if matches!(link.target_kind, "Struct" | "Union" | "Variant") {
            return;
        }
        let is_sure = link.is_sure && !self.has_gap(&link.bytes, link.kind);
        if self.graph.trait_items.contains(&link.target) {
            if let Some(line) = self.list.listed.line_of(&link.target) {
                let step = (To::Outside(line.to_string()), at, is_sure);
                self.drafts[draft].steps.push(step);
            }
            self.of_trait(&link.target, name, at, draft);
            return;
        }
        let Some(target) = self
            .known
            .owners
            .get(&link.target)
            .map(|number| &self.graph.owners[*number])
        else {
            self.drafts[draft]
                .gaps
                .push((Reason::Unread, name.to_string(), at));
            return;
        };
        let name = if name.is_empty() {
            target.name.clone()
        } else {
            name.to_string()
        };
        // For a value, the lookup itself asks who can see the method and for which arguments it is.
        if !is_by_type(link.kind) && self.is_doubtful(target) {
            self.drafts[draft]
                .gaps
                .push((Reason::DoubtfulLink, name, at));
            return;
        }
        let own = &mut self.drafts[draft];
        match own.items.entry(link.target) {
            Entry::Occupied(known) => {
                let (_, first, was_sure) = &mut own.steps[*known.get()];
                *first = at.min(*first);
                *was_sure |= is_sure;
            }
            Entry::Vacant(free) => {
                free.insert(own.steps.len());
                own.steps.push((To::Item(link.target), at, is_sure));
            }
        }
        if link.kind == UseKind::Call
            && matches!(
                target.table,
                Table::Const | Table::AssocConst | Table::Static
            )
        {
            own.gaps.push((Reason::FunctionValue, name, at));
        }
    }

    /// Each impl can be the one that runs. Without any there is a fault here, or the call never runs.
    fn of_trait(&mut self, item: &Id, name: &str, at: usize, draft: usize) {
        let open = match self.of_traits.get(item) {
            Some(of) if !of.items.is_empty() => {
                for id in &of.items {
                    self.maybe(id, name, at, draft);
                }
                let Some(open) = &of.open else {
                    return;
                };
                format!("{name} ({open})")
            }
            _ => name.to_string(),
        };
        self.drafts[draft].gaps.push((Reason::TraitItem, open, at));
    }

    /// Whether something else can be meant there. `f()` for a constant `f` is certain: it says only that the value is not known.
    /// Which `*` the compiler adds to `x` and what it drops says nothing about the method in `x.go()`.
    fn has_gap(&self, bytes: &Range<usize>, kind: UseKind) -> bool {
        let is_about = |gap: &Missing| match gap.kind {
            Some(own) if is_by_type(own) => own == kind,
            _ => true,
        };
        let mut missing = self.body.missing.iter().filter(|gap| is_about(gap));
        missing.any(|one| one.bytes == *bytes && one.cause != GapCause::OfValue)
    }

    /// Faults 1 and 2 of the review of the call graph: `L::go` leads to an item of the type itself although this code cannot
    /// see it, or it is for other arguments than those here. Then rustc takes the item of a trait.
    fn is_doubtful(&self, target: &Owner) -> bool {
        let Some(own) = self.graph.impls.get(&target.parent) else {
            return false;
        };
        if own.has_trait || target.parent == self.owner.parent {
            return false;
        }
        let is_general = self
            .known
            .headers
            .get(&target.parent)
            .is_some_and(|header| header.is_general);
        if !is_general {
            return true;
        }
        let there = self.graph.home(target.id);
        let is_same = !there.roots.is_disjoint(&self.home.roots);
        let is_below = |above: &[String]| self.home.module.starts_with(above);
        match target.sight {
            Sight::Public => false,
            Sight::Package => !is_same,
            Sight::Super => {
                !is_same || !is_below(&there.module[..there.module.len().saturating_sub(1)])
            }
            Sight::Module => !is_same || !is_below(&there.module),
            Sight::Path => true,
        }
    }

    fn outside(&mut self, one: &Outside, draft: usize) {
        let at = one.bytes.start;
        if matches!(one.kind, UseKind::Pattern | UseKind::Literal) {
            return;
        }
        let mut links = self.body.links.iter();
        let has_link = links.any(|link| link.bytes == one.bytes && link.kind == one.kind);
        let is_alone = !has_link && one.ends.len() == 1 && one.kind != UseKind::Drop;
        let (sure, unsure): (Vec<_>, Vec<_>) =
            one.ends.iter().partition(|end| end.is_sure || is_alone);
        let has_gap = self.has_gap(&one.bytes, one.kind);
        let gaps = &mut self.drafts[draft].gaps;
        match (&unsure[..], one.kind) {
            ([], _) => {}
            // All that it can be is in the list, or there is a gap beside it, which is told for itself.
            (_, kind) if is_by_type(kind) => {}
            _ => {
                let mut paths = unsure.iter().map(|end| end.path.join("::")).unique();
                gaps.push((Reason::NameUnknown, paths.join(" or "), at));
            }
        }
        let is_sure = unsure.is_empty() && !has_gap;
        // Its code was read, and says exactly what runs: that has links of its own. The types alone could only say what can run.
        let is_answered = !has_gap && one.ends.iter().all(|end| end.is_quiet);
        let handed = match one.kind {
            UseKind::Call | UseKind::MethodCall | UseKind::Value if !is_answered => {
                self.tree.and_then(|tree| tree.handed_at(&one.bytes))
            }
            _ => None,
        };
        if let Some(handed) = handed {
            self.handed(handed, one, draft);
        }
        // Of code that nobody wrote, what the impl runs has links of its own.
        let is_found = is_by_type(one.kind) && one.kind != UseKind::MethodCall;
        for end in sure {
            let is_told = handed.is_some() || is_found && !end.is_any_impl;
            self.end(end, is_sure, is_told, at, draft);
        }
        if is_by_type(one.kind) && !has_gap {
            for end in unsure {
                // One of several does not say whether any impl can be it. For a `Drop` there is a gap then.
                let is_drop =
                    one.kind == UseKind::Drop && end.path.last().is_some_and(|name| name == "drop");
                self.end(end, false, handed.is_some() || is_drop, at, draft);
            }
        }
    }

    /// Code of others runs what it is given, perhaps.
    fn handed(&mut self, handed: &Handed, one: &Outside, draft: usize) {
        let at = one.bytes.start;
        let name = one
            .ends
            .first()
            .map_or(String::new(), |end| end.path.join("::"));
        for id in &handed.items {
            self.maybe(id, &name, at, draft);
        }
        let own = &mut self.drafts[draft];
        for path in &handed.outside {
            own.steps.push((To::Outside(path.clone()), at, false));
        }
        for package in &handed.packages {
            own.gaps.push((Reason::PackageNotRead, package.clone(), at));
        }
        for open in &handed.open {
            let gap = (Reason::TraitItem, format!("{name} ({open})"), at);
            own.gaps.push(gap);
        }
    }

    /// One of several that can run there.
    fn maybe(&mut self, id: &Id, name: &str, at: usize, draft: usize) {
        let own = &mut self.drafts[draft];
        if !self.known.owners.contains_key(id) {
            own.gaps.push((Reason::Unread, name.to_string(), at));
        } else if let Entry::Vacant(free) = own.items.entry(*id) {
            free.insert(own.steps.len());
            own.steps.push((To::Item(*id), at, false));
        }
    }

    /// `is_told`: what it runs because of its types is known, and stands beside it.
    fn end(&mut self, end: &End, is_sure: bool, is_told: bool, at: usize, draft: usize) {
        let gaps = &mut self.drafts[draft].gaps;
        let path = &end.path;
        let full = path.join("::");
        if end.is_quiet && self.list.forbidden.kind_of(&full).is_none() {
            return;
        }
        let is_std = is_std(path);
        if is_std {
            let last = path.last().map_or("", String::as_str);
            if is_constructor(path) {
                return;
            }
            let of = path.len().checked_sub(2).map_or("", |of| &path[of][..]);
            let of_type = of.starts_with(char::is_uppercase) && STD_ITEMS.contains(&last);
            if !is_told && (end.is_any_impl || STD_TRAITS.contains(&of) || of_type) {
                gaps.push((Reason::TraitItem, full.clone(), at));
                if self.list.forbidden.kind_of(&full).is_some() {
                    self.drafts[draft]
                        .steps
                        .push((To::Outside(full), at, is_sure));
                }
                return;
            }
        }
        match &end.cause {
            Some(Cause::OfTrait) if is_told => {
                let step = (To::Outside(full), at, is_sure);
                self.drafts[draft].steps.push(step);
            }
            None | Some(Cause::Outside(LinkGap::NotLoaded(_))) => {
                let step = (To::Outside(full), at, is_sure);
                self.drafts[draft].steps.push(step);
            }
            Some(cause) => {
                gaps.push(match cause {
                    Cause::OfTrait => (Reason::TraitItem, full.clone(), at),
                    _ => (Reason::NameUnknown, format!("{full} ({cause:?})"), at),
                });
                // Whatever it is, the path alone puts it on the list.
                if self.list.forbidden.kind_of(&full).is_some() {
                    self.drafts[draft]
                        .steps
                        .push((To::Outside(full), at, is_sure));
                }
            }
        }
    }

    fn missing(&mut self, one: &Missing, draft: usize) {
        let reason = match one.cause {
            GapCause::OfValue => Reason::FunctionValue,
            GapCause::NeedsTypes | GapCause::NoSuchItem | GapCause::Doubt => match one.kind {
                Some(UseKind::MethodCall) => Reason::Method,
                Some(UseKind::Operator) => Reason::Operator,
                Some(UseKind::Deref) => Reason::Deref,
                Some(UseKind::Drop) => Reason::Drop,
                _ => Reason::TraitItem,
            },
            GapCause::MacroCall => Reason::CodeMacro,
            GapCause::InBody => Reason::InBody,
            GapCause::MaybeMade | GapCause::Name => Reason::NameUnknown,
            GapCause::Foreign => Reason::Foreign,
            GapCause::Derived | GapCause::PackageDerive => Reason::Derived,
            GapCause::Unread | GapCause::UnreadPart => Reason::Unread,
            GapCause::Attribute => Reason::AttributeMacro,
        };
        let name = match (reason, &one.path[..]) {
            (_, "") => self.owner.name.clone(),
            (Reason::NameUnknown, path) => format!("{path} ({})", one.cause.as_str()),
            (_, path) => path.to_string(),
        };
        let gap = (reason, name, one.bytes.start);
        let gaps = &mut self.drafts[draft].gaps;
        if !gaps.contains(&gap) {
            gaps.push(gap);
        }
    }
}

/// Whether it is about a path, and not about `x.name()`, a macro call or the code itself.
fn is_name(one: &Missing) -> bool {
    one.kind
        .is_some_and(|kind| kind != UseKind::MacroCall && !is_by_type(kind))
}

/// Whether the type of a value says what it leads to, and no path.
fn is_by_type(kind: UseKind) -> bool {
    use UseKind::*;
    matches!(kind, MethodCall | Operator | Deref | Drop)
}

#[cfg(test)]
mod tests {
    use super::super::listed::tests::{facts as facts_of, verdicts};
    use super::super::spread::{Verdict, parts};
    use super::*;

    /// Without protection the function with the attribute has this gap itself, and who calls it too. If it is protected, only
    /// what the others trust of it counts.
    #[test]
    fn a_signature_under_an_attribute_says_nothing() {
        let app = "#[ext::odd] fn one() -> u8 { 1 } #[ext::odd] mod m { pub fn two() -> u8 { 1 } pub const THREE: u8 = 1; }
            #[inline] fn four() -> u8 { 1 } #[allow(unused)] mod n { pub fn five() -> u8 { 1 } }
            fn open_one() -> bool { one() == 1 } fn open_two() -> bool { m::two() == 1 } fn open_three() -> bool { m::THREE == 1 }
            fn quiet_four() -> bool { four() == 1 } fn quiet_five() -> bool { n::five() == 1 }";
        let (facts, _) = facts_of("[tasks]\nelsewhere::go", &[], app).expect("the facts");
        let asked = facts.pieces.iter().filter_map(|piece| {
            let name = piece.path.rsplit("::").next()?;
            let is_open = match &piece.runs {
                Answer::All(_) => false,
                Answer::AtLeast(part) => {
                    part.gaps().iter().any(|gap| gap.reason == Reason::Operator)
                }
            };
            name.contains('_').then_some((name, is_open))
        });
        let wanted = [
            ("open_one", true),
            ("open_two", true),
            ("open_three", true),
            ("quiet_four", false),
            ("quiet_five", false),
        ];
        assert_eq!(
            asked.sorted().collect_vec(),
            wanted.into_iter().sorted().collect_vec()
        );
    }

    /// The cause says that it is the `use` that makes `line!` unknown, in a module as well as in a function.
    #[test]
    fn a_built_in_macro_behind_a_use_has_a_cause_that_names_the_use() {
        let near = "mod a { use front::line; fn in_module() -> u32 { line!() } } fn in_code() -> u32 { use front::line; line!() }
            fn quiet() -> u32 { line!() }";
        let front = "#[derive(deep::Odd)] pub struct Hook;";
        let needs = "[dependencies]\ndeep = \"1\"\n";
        let more = "[dependencies]\nfront = { path = \"../front\" }\n";
        let packages = [("front", needs, front), ("near", more, near)];
        let (facts, _) = facts_of("[tasks]\nelsewhere::go", &packages, "").expect("the facts");
        let causes = facts.pieces.iter().filter_map(|piece| {
            let name = piece.path.rsplit("::").next()?;
            let Answer::AtLeast(part) = &piece.runs else {
                return None;
            };
            let gaps = part.gaps().iter();
            let gaps = gaps.filter(|gap| gap.reason == Reason::CodeMacro);
            Some((name, gaps.map(|gap| gap.name.to_string()).collect_vec()))
        });
        let cause = vec![format!("line{BEHIND_USE}")];
        assert_eq!(
            causes.sorted().collect_vec(),
            [("in_code", cause.clone()), ("in_module", cause)]
        );
    }

    /// Such a glob can also bring a type that is called as a built-in one.
    #[test]
    fn a_glob_from_a_package_that_is_not_read_can_bring_a_number() {
        let bodies = "fn open_sum(a: u8, b: u8) { let _ = a ^ b; } struct Two { a: u8, b: u8 } impl Two { fn open_field(&self) { let _ = self.a ^ self.b; } }
            fn one() { let _: u8 = 1; }";
        let near = format!(
            "mod a {{ use deep::*; {bodies} }} mod b {{ pub use deep::*; }} mod c {{ use super::b::*; {bodies} }}
            mod d {{ use far::part::*; {bodies} }} fn open_in_code() {{ use crate::b::*; let a: u8 = 1; let _ = a ^ a; }}
            fn quiet(a: u8, b: u8) {{ let _ = a ^ b; }}"
        );
        let needs = "[dependencies]\ndeep = \"1\"\n";
        let more = "[dependencies]\ndeep = \"1\"\nfar = { path = \"../far\" }\n";
        let far = "pub mod part { pub use deep::part::*; }";
        let packages = [("far", needs, far), ("near", more, &near)];
        let found = verdicts("[tasks]\nelsewhere::go", &packages, "").expect("the facts");
        let clear = found
            .iter()
            .filter(|(_, verdict)| **verdict == Verdict::Clear);
        let clear: Vec<_> = clear.map(|(path, _)| &path[..]).collect();
        assert_eq!(found.len(), 11);
        assert_eq!(
            clear,
            [
                "near::a::one",
                "near::c::one",
                "near::d::one",
                "near::quiet"
            ]
        );
    }

    /// The same for names that only a glob can bring, also through a module or package that was read, and before those of `std`.
    #[test]
    fn a_glob_from_a_package_that_is_not_read_can_bring_a_reference() {
        let far = "pub use deep::*; pub mod inner { pub use deep::part::*; }";
        let own = "pub struct D; static OWN: D = D; impl std::ops::Deref for D { type Target = u8; fn deref(&self) -> &u8 { &1 } }
            pub struct Own; mod outer { pub use deep::*; }";
        let bodies = "fn open_let() { let _: Ref = &OWN; } fn open_result() -> Ref { &OWN } fn open_of_std() { let _: Path = &OWN; }
            fn open_field() { struct F { of: Ref } let _ = F { of: &OWN }; } fn quiet() { let _: u8 = 1; }";
        let modules = [
            "deep::*",
            "far::*",
            "far::inner::*",
            "crate::outer::*",
            "crate::own::*",
        ];
        let modules = modules.iter().enumerate().map(|(number, glob)| {
            let glob = glob.replace("crate::own", "super::m0");
            format!("mod m{number} {{ use crate::{{D, OWN}}; use {glob}; {bodies} }}\n")
        });
        let in_code = "fn open_in_code() { use deep::*; let _: Ref = &OWN; } fn open_far_in_code() { use far::inner::*; let _: Ref = &OWN; }";
        let app = format!("{own} {} {in_code}", modules.collect::<String>());
        let needs = "[dependencies]\ndeep = \"1\"\n";
        let more = "[dependencies]\ndeep = \"1\"\nfar = { path = \"../far\" }\n";
        let packages = [("far", needs, far), ("near", more, &app)];
        let found = verdicts("[tasks]\nelsewhere::go", &packages, "").expect("the facts");
        let own = found.iter().filter(|(path, _)| path.starts_with("near::"));
        let (mut count, mut wrong) = (0, Vec::new());
        for (path, verdict) in own {
            let last = path.rsplit("::").next().unwrap_or_default();
            if last.starts_with("open") || last == "quiet" {
                count += 1;
                if (*verdict == Verdict::Clear) != (last == "quiet") {
                    wrong.push(format!("{path}: {verdict:?}"));
                }
            }
        }
        assert_eq!((count, wrong), (27, Vec::new()));
    }

    /// What a package has that was not read is not known, so each type from there can be `&'static L`.
    #[test]
    fn a_type_of_a_package_that_is_not_read_can_be_a_reference() {
        let app = "use deep::Ref; use deep::inner as near; pub use deep::Far as Near;
            pub struct D; static OWN: D = D; impl std::ops::Deref for D { type Target = u8; fn deref(&self) -> &u8 { &1 } }
            fn open_import() { let _: Ref = &OWN; } fn open_path() { let _: deep::Ref = &OWN; } fn open_rename() { let _: Near = &OWN; }
            fn open_module() { let _: near::Ref = &OWN; } fn open_in_code() { use deep::Ref as Here; let _: Here = &OWN; }
            fn open_result() -> crate::Near { &OWN } fn quiet() { let _: u8 = 1; }";
        // `app` gets each package of the list as a dependency.
        let far = ("far", "[dependencies]\ndeep = \"1\"\n", app);
        let found = verdicts("[tasks]\nelsewhere::go", &[far], "").expect("the facts");
        let own = found
            .iter()
            .filter_map(|(path, verdict)| Some((path.strip_prefix("far::")?, verdict)));
        let mut count = 0;
        for (path, verdict) in own.filter(|(path, _)| path.starts_with("open") || *path == "quiet")
        {
            count += 1;
            assert_eq!(
                *verdict == Verdict::Clear,
                path == "quiet",
                "{path}: {verdict:?}"
            );
        }
        assert_eq!(count, 7);
    }
    /// The compiler runs both forms of a call in a const, and only the code around it runs later.
    #[test]
    fn a_method_call_in_a_const_is_run_by_the_compiler() {
        let app = "pub struct L(u8); impl L { const fn go(&self) -> u8 { self.0.wrapping_add(1) } }
            macro_rules! twice { ($of:expr) => { const { $of } + $of } }
            pub const PATH: u8 = L::go(&L(1)); pub const DOT: u8 = L(1).go(); pub static KEPT: u8 = L(1).go();
            pub fn inside() -> u8 { const { L(1).go() } } pub fn runs() -> u8 { L(1).go() }
            pub fn both() -> u8 { twice!(L(1).go()) }";
        let found = verdicts("[tasks]\nelsewhere::go", &[], app).expect("the facts");
        let clear = ["PATH", "DOT", "KEPT", "inside"].map(|name| (name, true));
        for (name, is_clear) in clear.into_iter().chain([("runs", false), ("both", false)]) {
            let verdict = &found[&format!("app::{name}")];
            assert_eq!(*verdict == Verdict::Clear, is_clear, "{name}: {verdict:?}");
        }
    }

    /// Macros put an impl into a `const _`. It keeps the name of the function around its type, so a line that protects the function
    /// covers it.
    #[test]
    fn an_impl_is_named_by_the_place_of_its_type() {
        let app = "trait Go { fn go(&self) {} } struct Far;
            fn beside() { struct A; impl Go for A { fn go(&self) {} } }
            fn deeper() { struct B; const _: () = { impl Go for B { fn go(&self) {} } }; }
            fn other() { impl Go for Far { fn go(&self) {} } }
            const _: () = { struct C; impl Go for C { fn go(&self) {} } };";
        let found = verdicts("[tasks]\nelsewhere::go", &[], app).expect("the facts");
        let mut found: Vec<_> = found.keys().filter(|path| path.starts_with('<')).collect();
        found.sort();
        let wanted = ["Far", "_::C", "beside::A", "deeper::B"];
        let wanted = wanted.map(|of| format!("<app::{of} as Go>::go"));
        assert_eq!(found, wanted.iter().collect::<Vec<_>>());
    }

    /// A call of a closure leads to that closure, and not to another one or to what a caller gives under the same name.
    #[test]
    fn a_call_of_a_closure_leads_to_it() {
        let far = ("far", "", "pub fn spawn() {}");
        let app = "fn clear_call() -> u8 { let f = || 1; f() } fn clear_later() -> u8 { let f; f = |a: u8| a; f(1) }
            fn clear_both() -> u8 { let f = || 1; let g = || f(); g() }
            fn door_call() { let f = || far::spawn(); f() } fn door_deep() { let f = || far::spawn(); let g = || f(); g() }
            fn open_given(f: impl Fn() -> u8) -> u8 { f() }
            fn open_first(f: impl Fn() -> u8) -> u8 { f(); let f = || 1; f() }
            fn open_second(g: impl Fn() -> u8) -> u8 { let f = || 1; f(); let f = g; f() }
            fn open_pointer() -> u8 { let f: fn() -> u8 = || 1; f() }";
        let found = verdicts("[tasks]\nfar::spawn", &[far], app).expect("the facts");
        let mut count = 0;
        for (path, verdict) in &found {
            let Some(name) = path.strip_prefix("app::") else {
                continue;
            };
            let wanted = match name.split('_').next() {
                _ if name.contains("::") => continue,
                Some("clear") => Verdict::Clear,
                Some("door") => Verdict::Forbidden,
                _ => Verdict::CannotTell,
            };
            count += 1;
            assert_eq!(*verdict, wanted, "{name}");
        }
        assert_eq!(count, 9);
    }

    /// A function of `std` runs what the types of the call say, and nothing else of the traits that it knows.
    #[test]
    #[ignore = "needs the folder that `with-std` makes, in PLOKE_XTASK_STD"]
    fn a_call_of_std_leads_to_what_it_is_given() {
        let app = "use std::cmp::Ordering;
            #[derive(PartialEq, Eq)] struct Key(u8); impl Ord for Key { fn cmp(&self, x: &Self) -> Ordering { Ordering::Equal } }
            impl PartialOrd for Key { fn partial_cmp(&self, x: &Self) -> Option<Ordering> { None } }
            impl std::fmt::Display for Key { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { Ok(()) } }
            struct Held; impl Drop for Held { fn drop(&mut self) {} } fn double(x: u8) -> u8 { x }
            fn sorted(mut x: Vec<Key>) -> Vec<Key> { x.sort(); x } fn text(x: &Key) -> String { x.to_string() }
            fn cleared(x: &mut Vec<Held>) { x.clear() } fn numbers(x: &mut Vec<u8>) { x.sort() }
            fn closure(x: Option<u8>) -> Option<u8> { x.map(|x| x) } fn named(x: Option<u8>) -> Option<u8> { x.map(double) }
            fn named_of_std(x: Option<&Key>) -> Option<String> { x.map(ToString::to_string) }
            fn pointer(x: Option<u8>, f: fn(u8) -> u8) -> Option<u8> { x.map(f) } fn dropped<T>(_x: T) {}
            fn dropped_object(_x: Box<dyn Send>) {} fn indexed<T: std::ops::Index<u8, Output = u8>>(x: &T) -> u8 { x[1] }
            fn param<T: Ord>(x: &mut Vec<T>) { x.sort() } fn object(x: &dyn std::fmt::Display) -> String { x.to_string() }";
        let (facts, _) = facts_of("[tasks]\nfar::spawn", &[], app).expect("the facts");
        let found = facts.pieces.iter().filter_map(|piece| {
            let name = piece.path.strip_prefix("app::")?;
            let (steps, gaps) = parts(&piece.runs);
            let to = steps.iter().filter_map(|step| match &step.to {
                Target::Piece(id) => Some(facts.pieces[id.0 as usize].path.clone()),
                Target::Outside(_) => None,
            });
            let to: Vec<_> = to.sorted().collect();
            Some((name, (to.join(" "), !gaps.is_empty())))
        });
        let found: HashMap<_, _> = found.collect();
        for (name, to, open) in [
            (
                "sorted",
                "<app::Key as Ord>::cmp <app::Key as PartialEq>::eq <app::Key as PartialOrd>::partial_cmp",
                false,
            ),
            ("text", "<app::Key as Display>::fmt", false),
            ("cleared", "<app::Held as Drop>::drop", false),
            ("numbers", "", false),
            ("closure", "app::closure::{closure}", false),
            ("named", "app::double", false),
            ("named_of_std", "<app::Key as Display>::fmt", false),
            ("pointer", "", true),
            ("param", "", true),
            ("object", "", true),
            ("dropped", "", true),
            ("dropped_object", "", true),
            ("indexed", "", true),
        ] {
            let found = found.get(name).map(|(to, open)| (to.as_str(), *open));
            assert_eq!(found, Some((to, open)), "{name}");
        }
    }

    /// What `std` runs of another package of the workspace, also where that is only the drop of a value.
    #[test]
    #[ignore = "needs the folder that `with-std` makes, in PLOKE_XTASK_STD"]
    fn a_call_of_std_can_run_code_of_a_package() {
        let far = "use std::cmp::Ordering; use std::fmt; #[derive(PartialEq, Eq)] pub struct Key(pub u8); pub struct Plain(pub u8);
            impl Ord for Key { fn cmp(&self, x: &Self) -> Ordering { Ordering::Equal } }
            impl PartialOrd for Key { fn partial_cmp(&self, x: &Self) -> Option<Ordering> { None } }
            impl fmt::Display for Key { fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { Ok(()) } }
            pub struct Held(pub u8); impl Drop for Held { fn drop(&mut self) {} }";
        let app = "fn sorted(x: &mut Vec<far::Key>) { x.sort() } fn in_pairs(x: &mut Vec<(u8, far::Key)>) { x.sort() }
            fn text(x: &far::Key) -> String { x.to_string() } fn cleared(x: &mut Vec<far::Held>) { x.clear() }
            fn quiet(x: &mut Vec<far::Plain>) { x.clear() } fn quiet_len(x: &Vec<far::Key>) -> usize { x.len() }";
        let needs = [("far", "", far)];
        let (facts, _) = facts_of("[tasks]\nother::spawn", &needs, app).expect("the facts");
        let mut count = 0;
        for piece in &facts.pieces {
            let Some(name) = piece.path.strip_prefix("app::") else {
                continue;
            };
            let (steps, gaps) = parts(&piece.runs);
            let to_far = steps.iter().any(|step| match &step.to {
                Target::Piece(id) => facts.pieces[id.0 as usize].path.contains("far::"),
                Target::Outside(_) => false,
            });
            assert_eq!(to_far, !name.starts_with("quiet"), "{name}: {steps:?}");
            assert!(gaps.is_empty(), "{name}: {gaps:?}");
            count += 1;
        }
        assert_eq!(count, 6);
    }

    /// Where only the trait is known, each impl of all packages can run: `quiet..` is clear, and nothing else is.
    #[test]
    fn a_call_through_a_trait_leads_to_each_impl() {
        let doors = ("doors", "", "pub fn spawn() {}");
        let needs = "[dependencies]\ndoors = { path = \"../doors\" }\n";
        let base = "pub trait Above { fn go(&self); } pub trait Blanket { fn go(&self); } impl<X> Blanket for X { fn go(&self) { doors::spawn() } }
            pub trait ByDefault { fn go(&self) { self.more() } fn more(&self); } impl ByDefault for u8 { fn more(&self) { doors::spawn() } }
            pub trait Made { fn go(&self); } macro_rules! make { ($t:ty) => { impl Made for $t { fn go(&self) { doors::spawn() } } } } make!(u8);
            pub trait Inside { fn go(&self); } pub fn other() { impl Inside for u8 { fn go(&self) { doors::spawn() } } }
            pub trait Super { fn go(&self); } pub trait Sub: Super {} impl Super for u8 { fn go(&self) { doors::spawn() } } impl Sub for u8 {}
            pub trait Own { fn make() -> u8; const SIZE: fn(); } impl Own for u8 { fn make() -> u8 { doors::spawn(); 1 } const SIZE: fn() = doors::spawn; }
            pub trait Without { fn go(&self); }
            pub trait Quiet { fn go(&self) -> u8 { 1 } fn more(&self) -> u8; } impl Quiet for u8 { fn more(&self) -> u8 { 1 } }
            impl<X: Quiet> Quiet for [X; 2] { fn go(&self) -> u8 { 2 } fn more(&self) -> u8 { self[0].more() } }
            pub fn above(x: &dyn Above) { x.go() } pub fn above_param<T: Above>(x: &T) { x.go() } pub fn above_path<T: Above>(x: &T) { Above::go(x) }
            pub fn blanket(x: &dyn Blanket) { x.go() } pub fn by_default(x: &dyn ByDefault) { x.go() } pub fn made(x: &dyn Made) { x.go() }
            pub fn inside(x: &dyn Inside) { x.go() } pub fn sub(x: &dyn Sub) { x.go() } pub fn own<T: Own>() -> u8 { T::make() }
            pub fn value<T: Own>() -> fn() { T::SIZE } pub fn without(x: &dyn Without) { x.go() }
            pub fn quiet(x: &dyn Quiet) -> u8 { x.go() } pub fn quiet_param<T: Quiet>(x: &T) -> u8 { x.more() }";
        let app = "struct L; impl base::Above for L { fn go(&self) { doors::spawn() } }";
        let packages = [doors, ("base", needs, base)];
        let found = verdicts("[tasks]\ndoors::spawn", &packages, app).expect("the facts");
        let mut count = 0;
        for (path, verdict) in &found {
            let Some(name) = path.strip_prefix("base::") else {
                continue;
            };
            if name.contains(':') || name == "other" {
                continue;
            }
            count += 1;
            let is_clear = *verdict == Verdict::Clear;
            assert_eq!(is_clear, name.starts_with("quiet"), "{name}: {verdict:?}");
        }
        assert_eq!(count, 13);
    }

    /// Each script of this file runs, also without a row, so this fails when a table or a column that it asks for is gone.
    #[test]
    fn all_tables_are_there() {
        let db = Database::init_with_schema().expect("the schema");
        let found = facts(
            &db,
            &Trees::new(CNames::of_no_build()),
            &Forbidden::default(),
        );
        let found = found.expect("each script fits the schema");
        assert!(found.pieces.is_empty());
    }
}
