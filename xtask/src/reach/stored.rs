//! Fills [`Facts`] from the database and the tree of each body.
//!
//! The database says what a name leads to, the tree what is written. What only the tree has is a gap: see `tree.rs`.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::Path;

use cozo::DataValue;
use itertools::Itertools;
use ploke_core::Answer;
use ploke_db::code_uses::{Cause, Target as Named, uses_of_all};
use ploke_db::package_links::LinkGap;
use ploke_db::{Database, to_uuid};
use ploke_transform::schema::body_uses::{GapCause, Meant, TARGET_TABLES};
use ploke_transform::transform::{Parsed, Together};
use syn_parser::ParsedWorkspace;
use syn_parser::parser::bodies::UseKind;
use syn_parser::parser::nodes::AnyNodeId;

use super::closures::{self, Number};
use super::facts::{By, Facts, Gap, Piece, PieceId, PieceKind, Reason, Step, Target};
use super::listed::{Ends, Listed};
use super::lists::Forbidden;
use super::source::{self, Around, Code, Found, Known, Names, Seen, Signature, Written};
use super::tree::{self, Tree};
use super::unread_features;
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

impl Outside {
    fn name(&self) -> &str {
        let path = self.ends.first().map(|end| &end.path);
        path.and_then(|path| path.last()).map_or("", |name| name)
    }
}

struct End {
    path: Vec<String>,
    /// Whether it is this one, and not perhaps another. That can be a guess: each imported name of a package that is not
    /// stored can be a trait. A path into such a package says it only if it is alone.
    is_sure: bool,
    /// Whether it is an item of a trait, for which any impl can run.
    is_any_impl: bool,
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

struct Graph {
    packages: HashMap<Id, Package>,
    modules: HashMap<Id, Module>,
    /// The item around each impl, trait, type, const and static.
    around: HashMap<Id, Id>,
    files: BTreeMap<Id, File>,
    impls: HashMap<Id, Impl>,
    traits: HashMap<Id, String>,
    made: HashMap<Id, Made>,
    /// Attribute macros by the item that has them.
    attributes: HashMap<Id, String>,
    tests: HashSet<Id>,
    bodies: HashMap<Id, Body>,
    owners: Vec<Owner>,
    /// All items of traits, with and without a default.
    trait_items: HashSet<Id>,
    by: By,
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

/// The fields of a struct, union or variant, by name or number: whether one may be a reference, and what is known of it.
type Fields = HashMap<String, (bool, Known)>;

struct AllNames {
    all: Names,
    /// For where a glob import can bring a type called `u8`, since something behind it was not read.
    open: Names,
    /// The modules with such an import.
    open_in: HashSet<Id>,
}

impl AllNames {
    fn at(&self, home: &Home, tree: Option<&Tree>) -> &Names {
        let is_open = home.own.is_none_or(|own| self.open_in.contains(&own))
            || !self.open_in.is_empty() && tree.is_some_and(Tree::has_glob);
        if is_open { &self.open } else { &self.all }
    }

    /// `globs`: each with its module. One can lead through a module of ours or of another package to what was not read, so if there
    /// is such an import, no other is certain.
    fn new(all: Names, globs: Vec<(Id, Vec<String>)>) -> Self {
        let is_std = |path: &[String]| STANDARD_LIBRARY.contains(&&path[0][..]);
        let is_unread = |path: &[String]| path.iter().any(|part| all.aliases.contains(part));
        let globs = globs.iter().filter(|(_, path)| !is_std(path));
        let open_in = match globs.clone().any(|(_, path)| is_unread(path)) {
            true => globs.map(|(module, _)| *module).collect(),
            false => HashSet::new(),
        };
        let mut open = all.clone();
        open.taken.extend(source::NUMBERS.map(str::to_string));
        Self { all, open, open_in }
    }
}

/// What is known of all items before their code is read.
struct Items {
    names: AllNames,
    signatures: HashMap<Id, Signature>,
    fields: HashMap<Id, Fields>,
    /// The type of an impl, as written, with its trait.
    headers: HashMap<Id, Header>,
    owners: HashMap<Id, usize>,
}

#[derive(Debug, Clone, Default)]
struct Header {
    ty: String,
    of_trait: Option<String>,
    /// Whether it is for all types that the name stands for: `impl<X> L<X>`, not `impl L<u8>`.
    is_general: bool,
    /// Whether it can be a reference: `impl Shape for &Lamp`.
    may_be_reference: bool,
    /// The struct with the fields of `self`.
    fields: Option<Id>,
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

/// The code of each owner by its ID.
pub type Trees = HashMap<Id, Tree>;

/// Reads the code of all packages again, before they are stored: then it is gone.
pub fn trees(parsed: &ParsedWorkspace) -> Result<Trees, XtaskError> {
    let mut trees = HashMap::new();
    let crates = crates_of(parsed)?;
    let together = Together::read(&crates).map_err(|e| failed("the packages", e))?;
    for (at, (one, (graph, _))) in parsed.crates.iter().zip(&crates).enumerate() {
        let name = &one.crate_context.name;
        let report = together.code_of(at).map_err(|e| failed(name, e))?;
        for (body, code) in report.bodies.iter().zip(&graph.graph.codes) {
            if !std::ptr::eq(body.code, &**code) {
                return Err(failed(
                    name,
                    "the bodies are not in the order of their code",
                ));
            }
            let tree = Tree::new(code.clone(), body).map_err(|e| failed(name, e))?;
            trees.insert(*AnyNodeId::from(body.owner).uuid().as_bytes(), tree);
        }
    }
    Ok(trees)
}

pub fn facts(
    db: &Database,
    trees: &Trees,
    forbidden: &Forbidden,
    by: By,
) -> Result<Facts, XtaskError> {
    let graph = Graph::read(&Rows(db), by)?;
    let known = graph.known(&Rows(db), trees)?;
    let list = List {
        forbidden,
        listed: listed(db, &graph, &known, forbidden)?,
    };
    let workers = std::thread::available_parallelism().map_or(1, usize::from);
    let part = graph.owners.len().div_ceil(workers).max(1);
    let drafts: Vec<Vec<Draft>> = std::thread::scope(|scope| {
        let parts = graph.owners.chunks(part).map(|owners| {
            let (graph, known, list) = (&graph, &known, &list);
            scope.spawn(move || {
                owners
                    .iter()
                    .map(|owner| graph.draft(owner, known, trees.get(&owner.id), list))
                    .collect::<Vec<_>>()
            })
        });
        let parts: Vec<_> = parts.collect();
        parts
            .into_iter()
            .flat_map(|part| part.join().expect("no panic"))
            .collect()
    });
    let mut facts = graph.pieces(&known, drafts);
    graph.unread(&Rows(db), &mut facts)?;
    unread_features::mark(db, &mut facts)?;
    facts.list_notes = list.listed.notes;
    Ok(facts)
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
        let (db, trees) = super::index(Path::new(&root), config)?;
        let graph = Graph::read(&Rows(&db), graph.by)?;
        let known = graph.known(&Rows(&db), &trees)?;
        graph.ends(&db, lines, &known)
    })
}

impl Graph {
    fn read(rows: &Rows, by: By) -> Result<Self, XtaskError> {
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
        for row in rows.of(
            "?[id, path, ns, by] := *file_mod{owner_id: id, file_path: path, namespace: ns, declared_by: by @ 'NOW'}",
        )? {
            let path = text(&row[1]);
            let content = std::fs::read_to_string(&path).map_err(|e| failed(&path, e))?;
            let starts = content.match_indices('\n').map(|(at, _)| at + 1);
            let lines = std::iter::once(0).chain(starts).collect();
            let of = id(&row[0])?;
            files.insert(of, File { path, package: id(&row[2])?, text: content, lines });
            let by = list(&row[3]).iter().map(id).collect::<Result<Vec<_>, _>>()?;
            if !by.is_empty() {
                let module = modules.get_mut(&of).ok_or_else(|| failed("a file", "it has no module"))?;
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
        let script = "?[id, above] := *struct{id, module_id: above @ 'NOW'}
            ?[id, above] := *union{id, module_id: above @ 'NOW'}
            ?[id, above] := *enum{id, module_id: above @ 'NOW'}";
        for row in rows.of(script)? {
            around.insert(id(&row[0])?, id(&row[1])?);
        }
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
        let bodies = bodies(rows, by)?;
        let mut graph = Self {
            packages,
            modules,
            around,
            files,
            impls,
            traits,
            made,
            attributes,
            tests,
            bodies,
            owners,
            trait_items,
            by,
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
        while let Some(above) = self
            .around
            .get(&now)
            .filter(|_| !self.modules.contains_key(&now))
        {
            now = *above;
            home.attribute = home
                .attribute
                .or_else(|| self.attributes.get(&now).cloned());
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

    fn known(&self, rows: &Rows, trees: &Trees) -> Result<Items, XtaskError> {
        let mut names = Names::default();
        for script in [
            "?[name, id] := *type_alias{id, name @ 'NOW'}",
            "?[name, id] := *generic_type{id, name @ 'NOW'}",
        ] {
            let own = rows.of(script)?;
            names.aliases.extend(own.iter().map(|row| text(&row[0])));
        }
        for script in [
            "?[name, id] := *type_alias{id, name @ 'NOW'}",
            "?[name, id] := *struct{id, name @ 'NOW'}",
            "?[name, id] := *enum{id, name @ 'NOW'}",
            "?[name, id] := *union{id, name @ 'NOW'}",
            "?[name, id] := *generic_type{id, name @ 'NOW'}",
        ] {
            names
                .taken
                .extend(rows.of(script)?.iter().map(|row| text(&row[0])));
        }
        for row in rows
            .of("?[name, id, path] := *import{id, visible_name: name, source_path: path @ 'NOW'}")?
        {
            // `use std::str` is a module, which leaves the type its name.
            if !matches!(&texts(&row[2])[..], [first, _] if first == "std" || first == "core") {
                names.taken.insert(text(&row[0]));
            }
        }
        // On in the build, or not known, though the package was read without it.
        let script = "?[name] := *crate_feature{owner_id, name, is_on: true @ 'NOW'}
            ?[name] := *crate_feature{owner_id, name, in_build @ 'NOW'}, in_build != false";
        for row in rows.of(script)? {
            names.features.insert(text(&row[0]));
        }
        // A renamed alias is one too, and so is what a package that was not read may have as one.
        let script = "stored[id] := *crate_context{namespace: id @ 'NOW'}
            ?[name] := *dependency{name, package_id @ 'NOW'}, not stored[package_id]";
        let unread = rows.of(script)?;
        names.aliases.extend(unread.iter().map(|row| text(&row[0])));
        let script =
            "?[id, name, path] := *import{id, visible_name: name, source_path: path @ 'NOW'}";
        // These are the names that the graph cannot settle, also those that a glob can bring.
        for script in [
            "?[name] := *open_name_at{name @ 'NOW'}",
            "?[name] := *open_code_at{name @ 'NOW'}",
        ] {
            let open = rows.of(script)?;
            names.aliases.extend(open.iter().map(|row| text(&row[0])));
        }
        let mut imports: Vec<_> = rows
            .of(script)?
            .iter()
            .map(|row| (text(&row[1]), texts(&row[2])))
            .collect();
        for tree in trees.values() {
            tree.add_names(&mut names);
            tree.add_imports(&mut imports);
        }
        // Each round takes the imports of those that the last one has found.
        let mut has_more = true;
        while has_more {
            let known = names.aliases.len();
            for (name, path) in &imports {
                if path.iter().any(|part| names.aliases.contains(part)) {
                    names.aliases.insert(name.clone());
                }
            }
            has_more = names.aliases.len() > known;
        }
        names
            .taken
            .retain(|name| source::NUMBERS.contains(&&name[..]));
        let script = "?[above, path] := *import{id, module_id: above, source_path: path, is_glob: true @ 'NOW'}";
        let globs = rows.of(script)?;
        let globs = globs.iter().map(|row| Ok((id(&row[0])?, texts(&row[1]))));
        let names = AllNames::new(names, globs.collect::<Result<_, XtaskError>>()?);
        // The struct of an impl, if it stands in the same module: then its private fields can be seen.
        let mut structs = HashMap::new();
        for row in rows.of("?[id, above, name] := *struct{id, module_id: above, name @ 'NOW'}")? {
            structs.insert((id(&row[1])?, text(&row[2])), id(&row[0])?);
        }
        let mut headers = HashMap::new();
        for (item, own) in &self.impls {
            let above = self.around[item];
            let home = self.home(above);
            let written = self
                .text_of(*item, &own.span, &home)
                .and_then(|(text, _)| source::header(text, names.at(&home, None)));
            let Some(written) = written else { continue };
            let fields = written
                .name
                .and_then(|name| structs.get(&(above, name)))
                .copied();
            headers.insert(
                *item,
                Header {
                    ty: written.ty,
                    of_trait: written.of_trait,
                    is_general: written.is_general,
                    may_be_reference: written.may_be_reference,
                    fields,
                },
            );
        }
        let mut signatures = HashMap::new();
        for owner in self.owners.iter().filter(|owner| self.is_read(owner)) {
            let home = self.home(owner.id);
            if home.attribute.is_some() {
                continue;
            }
            let code = self
                .text_of(owner.id, &owner.span, &home)
                .and_then(|(text, _)| parse(owner, text).ok());
            if let Some(code) = code {
                if let Code::Value(ty) = &code {
                    let result = Some(source::known_type(ty, names.at(&home, None)));
                    signatures.insert(
                        owner.id,
                        Signature {
                            params: Vec::new(),
                            result,
                        },
                    );
                }
                if let Some(signature) = code.signature() {
                    signatures.insert(
                        owner.id,
                        Signature::read(
                            signature,
                            names.at(&home, None),
                            self.of_self(owner, &headers),
                        ),
                    );
                }
            }
        }
        if !names.all.taken.is_empty() {
            // A built-in name that means something else somewhere: nothing that a signature says of one is certain.
            for signature in signatures.values_mut() {
                signature.result = signature.result.filter(|known| *known == Known::Plain);
            }
        }
        let mut fields = HashMap::new();
        for script in [
            "?[id, span] := *struct{id, span @ 'NOW'}",
            "?[id, span] := *union{id, span @ 'NOW'}",
        ] {
            for row in rows.of(script)? {
                let item = id(&row[0])?;
                let home = self.home(item);
                if home.attribute.is_some() {
                    continue;
                }
                if let Some((text, _)) = self.text_of(item, &range(&row[1]), &home) {
                    fields.insert(item, source::fields(text, names.at(&home, None)));
                }
            }
        }
        let mut variants: HashMap<Id, HashMap<String, Id>> = HashMap::new();
        for row in rows.of("?[id, of, name] := *variant{id, owner_id: of, name @ 'NOW'}")? {
            variants
                .entry(id(&row[1])?)
                .or_default()
                .insert(text(&row[2]), id(&row[0])?);
        }
        for row in rows.of("?[id, span] := *enum{id, span @ 'NOW'}")? {
            let item = id(&row[0])?;
            let home = self.home(item);
            if home.attribute.is_some() {
                continue;
            }
            let Some((text, _)) = self.text_of(item, &range(&row[1]), &home) else {
                continue;
            };
            for (name, own) in source::variants(text, names.at(&home, None)) {
                if let Some(variant) = variants.get(&item).and_then(|all| all.get(&name)) {
                    fields.insert(*variant, own);
                }
            }
        }
        let owners = self
            .owners
            .iter()
            .enumerate()
            .map(|(number, owner)| (owner.id, number))
            .collect();
        Ok(Items {
            names,
            signatures,
            fields,
            headers,
            owners,
        })
    }

    /// Whether its code is looked at: not that of a derive, nor of a foreign function or a method of a trait without a default.
    fn is_read(&self, owner: &Owner) -> bool {
        owner.has_code && !self.is_derived(owner)
    }

    /// Whether the `Self` of this one can be a reference. That of a trait can be anything.
    fn of_self(&self, owner: &Owner, headers: &HashMap<Id, Header>) -> bool {
        let header = headers.get(&owner.parent);
        let is_inside =
            self.traits.contains_key(&owner.parent) || self.impls.contains_key(&owner.parent);
        header.map_or(is_inside, |header| header.may_be_reference)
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
            (owner.id, self.path_of(owner, known, &home, package(&home)))
        });
        let owners: Vec<_> = owners.collect();
        Ends::of(db, lines, &owners, |module| {
            let home = self.home(module);
            path_from(&home, package(&home))
        })
    }

    /// The owner, then its closures.
    fn draft(&self, owner: &Owner, known: &Items, tree: Option<&Tree>, list: &List) -> Vec<Draft> {
        let mut draft = Draft::default();
        if let Some(line) = list.listed.line_of(&owner.id) {
            draft.steps.push((To::Outside(line.to_string()), 0, true));
        }
        if !self.is_read(owner) {
            let reason = if self.is_derived(owner) {
                Reason::Derived
            } else {
                Reason::Foreign
            };
            draft.gaps.push((reason, owner.name.clone(), 0));
            return vec![draft];
        }
        let home = self.home(owner.id);
        let made = self.made.get(&owner.id);
        if made.is_some_and(|made| made.from_script) {
            draft
                .gaps
                .push((Reason::BuildScript, owner.name.clone(), 0));
        }
        if let Some(attribute) = &home.attribute {
            draft
                .gaps
                .push((Reason::AttributeMacro, attribute.clone(), 0));
        }
        let empty = Body::default();
        let body = self.bodies.get(&owner.id).unwrap_or_else(|| {
            // Each item with code has a row.
            let gap = (Reason::Unread, owner.name.clone(), 0);
            draft.gaps.push(gap);
            &empty
        });
        let code = self
            .text_of(owner.id, &owner.span, &home)
            .map(|(text, _)| parse(owner, text));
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
                let names = known.names.at(&home, Some(tree));
                let around = Seer {
                    body,
                    known,
                    of_self: self.of_self(owner, &known.headers),
                    header: known.headers.get(&owner.parent),
                };
                let signature = code.signature();
                let signature =
                    signature.map(|own| source::Inside::read(own, names, around.of_self()));
                tree::read(tree, signature.as_ref(), names, &around)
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
            drafts: vec![draft],
        }
        .join()
    }

    fn pieces(&self, known: &Items, drafts: Vec<Vec<Draft>>) -> Facts {
        // The owners come first, in their order, so that a link finds its number.
        let mut extra = self.owners.len();
        let mut facts = Facts::default();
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
            let path = self.path_of(owner, known, &home, package);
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
        owner: &Owner,
        known: &Items,
        home: &Home,
        package: Option<&Package>,
    ) -> String {
        let module = path_from(home, package);
        let name = &owner.name;
        if let Some(of) = self.traits.get(&owner.parent) {
            return format!("{module}::{of}::{name}");
        }
        match known.headers.get(&owner.parent) {
            Some(Header {
                ty,
                of_trait: Some(of),
                ..
            }) => format!("<{module}::{ty} as {of}>::{name}"),
            Some(Header { ty, .. }) => format!("{module}::{ty}::{name}"),
            None if self.impls.contains_key(&owner.parent) => format!("{module}::?::{name}"),
            None => format!("{module}::{name}"),
        }
    }

    /// Adds what is known to exist and is not in the graph.
    fn unread(&self, rows: &Rows, facts: &mut Facts) -> Result<(), XtaskError> {
        let mut add = |package: Id, file: &File, at: usize, kind, reason, name: String, is_test| {
            let own = &self.packages[&package];
            let gap = Gap {
                reason,
                name: name.clone(),
                line: file.line(at),
            };
            facts.pieces.push(Piece {
                kind,
                package: own.name.clone(),
                path: format!("{}::{name}", own.name),
                file: short(&file.path, &own.root),
                line: file.line(at),
                is_test,
                closure: None,
                can_panic: false,
                runs: Answer::new(Vec::new(), vec![gap]),
            });
        };
        for row in rows.of(
            "?[id, above, path, span] := *macro_call{id, owner_id: above, path, span, place: 'Items', outcome: 'Gap' @ 'NOW'}",
        )? {
            let home = self.home(id(&row[1])?);
            let Some(file) = home.file.map(|file| &self.files[&file]) else { continue };
            let at = range(&row[3]).map_or(0, |span| span.start);
            add(file.package, file, at, PieceKind::ItemMacro, Reason::ItemMacro, format!("{}!", text(&row[2])), home.is_test);
        }
        for row in rows.of("?[of, index, text, cause, span] := *unread_item{owner_id: of, index, text, cause, span @ 'NOW'}")? {
            let home = self.home(id(&row[0])?);
            let Some(file) = home.file.map(|file| &self.files[&file]) else { continue };
            let at = range(&row[4]).map_or(0, |span| span.start);
            let name = format!("({}) {}", text(&row[3]), text(&row[2]).chars().take(40).collect::<String>());
            add(file.package, file, at, PieceKind::Function, Reason::Unread, name, home.is_test);
        }
        let mut stored: HashMap<Id, HashSet<usize>> = HashMap::new();
        for owner in &self.owners {
            if let (Some(span), Some(file)) = (&owner.span, self.home(owner.id).file) {
                stored.entry(file).or_default().insert(span.start);
            }
        }
        // What calls have made or passed on stands inside them, which is not looked at here.
        let mut off = 0;
        for (of, file) in &self.files {
            let known = stored.remove(of).unwrap_or_default();
            match source::functions(&file.text) {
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
}

/// The path of a module, with the name of its package.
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

fn bodies(rows: &Rows, by: By) -> Result<HashMap<Id, Body>, XtaskError> {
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
        let is_silent = |kind| match kind {
            UseKind::Type | UseKind::Impl => true,
            UseKind::Operator | UseKind::Deref | UseKind::Drop => by == By::Text,
            _ => false,
        };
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

/// What the graph can tell the reader of a text.
struct Seer<'g> {
    body: &'g Body,
    known: &'g Items,
    of_self: bool,
    header: Option<&'g Header>,
}

impl Seer<'_> {
    /// Where the path there leads.
    fn links_at(&self, start: usize) -> impl Iterator<Item = &Link> {
        let links = self.body.links.iter();
        links.filter(move |link| link.bytes.start == start && !is_by_type(link.kind))
    }
}

impl Around for Seer<'_> {
    fn of_self(&self) -> bool {
        self.of_self
    }

    fn callee(&self, start: usize) -> Option<Signature> {
        let any = |count| Signature {
            params: vec![true; count],
            result: None,
        };
        let outside = self.body.outside.iter();
        let outside = outside.filter(|one| one.bytes.start == start && !is_by_type(one.kind));
        let mut outside = outside.peekable();
        if outside.peek().is_some() {
            return outside
                .flat_map(|one| &one.ends)
                .any(|end| is_constructor(&end.path))
                .then(|| any(64));
        }
        let mut links = self.links_at(start);
        let link = links.next()?;
        if links.next().is_some() {
            return Some(any(64));
        }
        if let Some(fields) = self.known.fields.get(&link.target) {
            let count = fields.len();
            let params = (0..count).map(|number| {
                fields
                    .get(&number.to_string())
                    .is_none_or(|(may_change, _)| *may_change)
            });
            return Some(Signature {
                params: params.collect(),
                result: None,
            });
        }
        Some(
            self.known
                .signatures
                .get(&link.target)
                .cloned()
                .unwrap_or_else(|| any(64)),
        )
    }

    fn value(&self, start: usize) -> Option<source::Value> {
        let mut links = self.links_at(start);
        let link = links.next()?;
        if links.next().is_some() {
            // Of a macro call. Which name is meant is not said.
            return None;
        }
        let is_static = link.target_kind == "Static";
        let is_value = is_static || matches!(link.target_kind, "Const" | "AssocConst");
        let signature = self.known.signatures.get(&link.target);
        let known = signature
            .and_then(|signature| signature.result)
            .unwrap_or(Known::Other);
        is_value.then_some(source::Value { known, is_static })
    }

    fn field_of_self(&self, name: &str) -> Option<Known> {
        let fields = self.known.fields.get(&self.header?.fields?)?;
        fields.get(name).map(|(_, known)| *known)
    }

    fn may_change(&self, start: usize, field: &str) -> bool {
        let mut links = self.links_at(start);
        let own = links
            .next()
            .filter(|_| links.next().is_none())
            .and_then(|link| self.known.fields.get(&link.target));
        own.and_then(|fields| fields.get(field))
            .is_none_or(|(may_change, _)| *may_change)
    }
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
        let mut seen_names = HashSet::new();
        let mut names_items = false;
        for found in &self.written.found {
            let draft = found.closure.map_or(0, |number| number + 1);
            let at = found.bytes.start;
            match &found.seen {
                Seen::Gap(reason, name) if self.graph.by.is_stored(*reason) => {
                    // That it is an operator of the language is in the rows, and not that it can panic.
                    let can_panic = *reason == Reason::Operator
                        && !matches!(&name[..], "!" | "==" | "!=" | "<" | "<=" | ">" | ">=");
                    self.drafts[draft].can_panic |= can_panic && !found.is_const;
                }
                Seen::Gap(reason, name) => {
                    seen_names.insert((*reason, name.clone()));
                    if *reason == Reason::FunctionValue {
                        let missing = self.body.missing.iter().enumerate();
                        let same = missing
                            .filter(|(_, one)| one.cause == GapCause::OfValue && one.path == *name);
                        used_missing.extend(same.map(|(number, _)| number));
                    }
                    // The compiler runs it, and cannot reach anything outside. What a value of it can run later is asked
                    // where it is called.
                    use Reason::*;
                    let is_settled = found.is_const
                        && matches!(
                            reason,
                            Method
                                | Dyn
                                | Operator
                                | Deref
                                | Coercion
                                | Drop
                                | Question
                                | ForLoop
                                | FunctionValue
                        );
                    if !is_settled {
                        self.drafts[draft].gaps.push((*reason, name.clone(), at));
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
                            self.outside(one, false, draft);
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
                    if !is_known && name.starts_with("std::") {
                        // The reader itself knows what runs here.
                        is_known = true;
                        if runs {
                            self.drafts[draft]
                                .steps
                                .push((To::Outside(name.clone()), at, true));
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

        // `x.name()` in the value of a const. A macro can write one call there and also where it runs.
        let is_method =
            |found: &&Found| matches!(found.seen, Seen::Gap(Reason::Method | Reason::Dyn, _));
        let (settled, running): (Vec<_>, Vec<_>) = self
            .written
            .found
            .iter()
            .filter(is_method)
            .partition(|found| found.is_const);
        let running: HashSet<_> = running.iter().map(|found| &found.bytes).collect();
        let settled = settled.iter().map(|found| &found.bytes);
        let settled: HashSet<_> = settled.filter(|bytes| !running.contains(bytes)).collect();
        let is_settled = |kind: UseKind, bytes: &Range<usize>| match self.graph.by {
            By::Text => kind == UseKind::MethodCall && settled.contains(bytes),
            By::Types => is_by_type(kind) && self.written.consts.contains(bytes),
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
        let is_seen = |reasons: &[Reason], name: &str| {
            let mut reasons = reasons.iter();
            reasons.any(|reason| seen_names.contains(&(*reason, name.to_string())))
        };
        let of_method = [Reason::Method, Reason::Dyn];
        for (number, one) in self.body.outside.iter().enumerate() {
            if !used_outside.contains(&number) && !is_settled(one.kind, &one.bytes) {
                let is_told = one.kind == UseKind::MethodCall && is_seen(&of_method, one.name());
                for draft in self.closures_at(&one.bytes) {
                    self.outside(one, is_told, draft);
                }
            }
        }
        for (number, one) in self.body.missing.iter().enumerate() {
            let is_told = match one.kind {
                Some(UseKind::MethodCall) => is_seen(&of_method, &one.path),
                Some(UseKind::MacroCall) => is_seen(&[Reason::CodeMacro], &one.path),
                _ => used_missing.contains(&number),
            };
            let is_settled = self.graph.by == By::Types
                && one.kind.is_some_and(|kind| is_settled(kind, &one.bytes));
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
            self.drafts[draft]
                .gaps
                .push((Reason::TraitItem, name.to_string(), at));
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
        let is_looked_up = self.graph.by == By::Types && is_by_type(link.kind);
        if !is_looked_up && self.is_doubtful(target) {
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

    /// `is_told`: whether the reader of the text has said that the method is not known.
    fn outside(&mut self, one: &Outside, is_told: bool, draft: usize) {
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
            (_, kind) if self.graph.by == By::Types && is_by_type(kind) => {}
            // Every type and trait with such a method is in the list, which says nothing that the name does not.
            (_, UseKind::MethodCall) => {
                let gap = (Reason::Method, one.name().to_string(), at);
                if !is_told && !gaps.contains(&gap) {
                    gaps.push(gap);
                }
            }
            _ => {
                let mut paths = unsure.iter().map(|end| end.path.join("::")).unique();
                gaps.push((Reason::NameUnknown, paths.join(" or "), at));
            }
        }
        let is_sure = unsure.is_empty() && !has_gap;
        for end in sure {
            self.end(end, is_sure, at, draft);
        }
        if self.graph.by == By::Types && is_by_type(one.kind) && !has_gap {
            for end in unsure {
                self.end(end, false, at, draft);
            }
        }
    }

    fn end(&mut self, end: &End, is_sure: bool, at: usize, draft: usize) {
        let gaps = &mut self.drafts[draft].gaps;
        let path = &end.path;
        let full = path.join("::");
        let is_std = is_std(path);
        if is_std {
            let last = path.last().map_or("", String::as_str);
            if is_constructor(path) {
                return;
            }
            let of = path.len().checked_sub(2).map_or("", |of| &path[of][..]);
            let of_type = of.starts_with(char::is_uppercase) && STD_ITEMS.contains(&last);
            if end.is_any_impl || STD_TRAITS.contains(&of) || of_type {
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
    use super::super::spread::Verdict;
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

    /// Such a glob can also bring a type that is called as a built-in one.
    #[test]
    fn a_glob_from_a_package_that_is_not_read_can_bring_a_number() {
        let bodies = "fn open_sum(a: u8, b: u8) { let _ = a ^ b; } struct Two { a: u8, b: u8 } impl Two { fn open_field(&self) { let _ = self.a ^ self.b; } }
            fn one() -> u8 { 1 }";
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

    /// Each script of this file runs, also without a row, so this fails when a table or a column that it asks for is gone.
    #[test]
    fn all_tables_are_there() {
        let db = Database::init_with_schema().expect("the schema");
        let found = facts(&db, &Trees::new(), &Forbidden::default(), By::Text);
        let found = found.expect("each script fits the schema");
        assert!(found.pieces.is_empty());
    }
}
